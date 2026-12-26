//! User-triggered portable updates. Assemble a new directory, never run a
//! downloaded executable or overwrite a running installation or its profile.
use super::{Engine, marketplace::KEY};
use crate::{
    DownloadRequest, Performance, net,
    storage::{create_directory, ensure_directory, hash_file, read_bounded, sha256},
};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use url::Url;

const BASE: &str = "https://raw.githubusercontent.com/TheTXSY/Ultrafast-Download/main/Updates/";
const LIMIT: usize = 256 * 1024;
const DOMAIN: &[u8] = b"ufd.portable.components.v1\0";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    body: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    base: String,
    target: String,
    platform: String,
    revision: u32,
    files: Vec<Component>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Component {
    path: String,
    sha256: String,
    size: u64,
    executable: bool,
}

fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn valid_path(path: &str) -> bool {
    path.len() <= 192
        && path.split('/').all(|p| {
            !p.is_empty()
                && !p.starts_with('.')
                && !p.ends_with(['.', ' '])
                && !p.eq_ignore_ascii_case("UFD Files")
                && crate::storage::safe_filename(p) == p
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-+ ".contains(&b))
        })
}

fn verify(bytes: &[u8]) -> Result<Plan> {
    let signed: Envelope = serde_json::from_slice(bytes)?;
    let key = VerifyingKey::from_bytes(
        &hex::decode(KEY)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad update key"))?,
    )?;
    key.verify_strict(
        &[DOMAIN, signed.body.as_bytes()].concat(),
        &Signature::from_slice(&hex::decode(signed.signature)?)?,
    )?;
    let plan: Plan = serde_json::from_str(&signed.body)?;
    let target = super::marketplace::version(&plan.target).context("invalid version")?;
    ensure!(
        plan.platform == platform()
            && plan.base == env!("CARGO_PKG_VERSION")
            && plan.target.len() <= 24
            && Some(target) >= super::marketplace::version(&plan.base)
            && plan.revision > 0
            && (2..=256).contains(&plan.files.len()),
        "incompatible component update"
    );
    let mut seen = HashSet::new();
    let mut total = 0;
    for f in &plan.files {
        ensure!(
            valid_path(&f.path)
                && seen.insert(f.path.to_ascii_lowercase())
                && f.sha256.len() == 64
                && f.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && f.size <= 256 * 1024 * 1024,
            "invalid component"
        );
        total += f.size;
    }
    ensure!(
        total <= 512 * 1024 * 1024
            && seen.contains("sha256sums")
            && seen.contains("sbom.cdx.json")
            && seen.contains(if cfg!(windows) {
                "ufd.exe"
            } else if cfg!(target_os = "macos") {
                "ufd.app/contents/macos/launcher"
            } else {
                "ufd"
            })
            && seen.contains(if cfg!(windows) {
                "ufd-cli.exe"
            } else {
                "ufd-cli"
            }),
        "incomplete build"
    );
    Ok(plan)
}

fn package_root() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("missing executable path")?;
    #[cfg(target_os = "macos")]
    if dir.ends_with("UFD.app/Contents/Resources") {
        return Ok(dir.ancestors().nth(3).context("missing bundle")?.to_owned());
    }
    Ok(dir.to_owned())
}

async fn matches(path: &Path, f: &Component, cancel: &CancellationToken) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == f.size)
        && hash_file(path, cancel).await.is_ok_and(|v| v == f.sha256)
}

fn local_file(root: &Path, name: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for part in name.split('/') {
        ensure_directory(&path)?;
        path.push(part);
    }
    crate::storage::ensure_regular_file(&path)?;
    Ok(path)
}

// Reopening an already prepared folder must not trust extra DLLs or redirects.
fn verify_tree(root: &Path, plan: &Plan) -> Result<()> {
    let expected: HashSet<_> = plan.files.iter().map(|f| root.join(&f.path)).collect();
    let mut dirs = vec![root.to_path_buf()];
    let mut count = 0;
    while let Some(dir) = dirs.pop() {
        ensure_directory(&dir)?;
        for child in std::fs::read_dir(&dir)? {
            let child = child?;
            let path = child.path();
            if child.file_type()?.is_dir() {
                ensure_directory(&path)?;
                if dir == root && child.file_name() == "UFD Files" {
                    continue;
                }
                ensure!(
                    expected.iter().any(|file| file.starts_with(&path)),
                    "unexpected update directory"
                );
                dirs.push(path);
            } else {
                crate::storage::ensure_regular_file(&path)?;
                ensure!(expected.contains(&path), "unexpected update file");
                count += 1;
            }
        }
    }
    ensure!(count == expected.len(), "incomplete update");
    Ok(())
}

impl Engine {
    pub async fn components(
        &self,
        action: &str,
        file: Option<&str>,
        digest: Option<&str>,
        cancel: &CancellationToken,
        mut report: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<Value> {
        self.store.require_consent()?;
        ensure!(
            matches!(action, "check" | "prepare"),
            "unknown component action"
        );
        let local = file.map(Path::new);
        let bytes = if let Some(path) = local {
            ensure!(path.is_absolute(), "select an absolute manifest path");
            read_bounded(path, LIMIT as u64)?
        } else {
            let url = Url::parse(&format!(
                "{BASE}{}/{}.json",
                env!("CARGO_PKG_VERSION"),
                platform()
            ))?;
            let remote = async {
                let response = self.http.get(&url, false).await?;
                if response.status().as_u16() == 404 {
                    return Ok::<_, anyhow::Error>(None);
                }
                Ok(Some(
                    net::bounded_body(net::checked(response)?, LIMIT).await?,
                ))
            };
            let Some(bytes) = tokio::time::timeout(Duration::from_secs(12), remote).await?? else {
                ensure!(action == "check", "update withdrawn");
                return Ok(json!({"available":false}));
            };
            bytes
        };
        let plan = verify(&bytes)?;
        let id = sha256(&bytes);
        let preparing = action == "prepare";
        if preparing {
            ensure!(digest == Some(&id), "update changed; review it again")
        }
        let _lock = self.store.task_lock(&sha256(b"ufd-component-update"))?;
        let root = package_root()?;
        let updates = self.store.root().join("updates");
        let target = updates.join(format!(
            "UFD-{}-{}-r{}-{}",
            plan.target,
            plan.platform,
            plan.revision,
            &id[..10]
        ));
        let mut changed = Vec::new();
        let mut size = 0u64;
        for item in &plan.files {
            ensure!(!cancel.is_cancelled(), "update cancelled");
            if let Ok(path) = local_file(&root, &item.path)
                && matches(&path, item, cancel).await
            {
                continue;
            }
            changed.push(item.path.as_str());
            size += item.size;
        }
        let mut result = json!({"available":!changed.is_empty(),"version":plan.target,"revision":plan.revision,
            "changes":changed,"bytes":size,"digest":id,"count":plan.files.len()});
        if changed.is_empty() {
            return Ok(result);
        }
        if target.try_exists()? {
            ensure_directory(&updates)?;
            verify_tree(&target, &plan)?;
            for f in &plan.files {
                ensure!(
                    matches(&local_file(&target, &f.path)?, f, cancel).await,
                    "prepared build changed"
                )
            }
            result["folder"] = json!(target);
            return Ok(result);
        }
        if !preparing {
            return Ok(result);
        }
        create_directory(&updates)?;
        let temp = tempfile::tempdir_in(&updates)?;
        let mut done = 0;
        for f in &plan.files {
            ensure!(!cancel.is_cancelled(), "update cancelled");
            let dest = temp.path().join(&f.path);
            std::fs::create_dir_all(dest.parent().context("missing destination")?)?;
            let fetch = changed.contains(&f.path.as_str());
            if fetch && local.is_none() {
                let url = Url::parse(&format!("{BASE}{}/objects/{}", plan.base, f.sha256))?;
                let mut request = DownloadRequest::new(url, dest.clone());
                request.expected_sha256 = Some(f.sha256.clone());
                request.max_bytes = Some(f.size);
                request.performance = Performance::UltraFast;
                self.transfer
                    .download(&request, &dest, cancel, |n, _| report(done + n, Some(size)))
                    .await?;
            } else {
                let from = if fetch {
                    local_file(
                        local
                            .and_then(Path::parent)
                            .context("missing local files")?,
                        &format!("objects/{}", f.sha256),
                    )?
                } else {
                    local_file(&root, &f.path)?
                };
                ensure!(
                    std::fs::metadata(&from)?.len() == f.size,
                    "wrong component length"
                );
                tokio::fs::copy(from, &dest).await?;
            }
            ensure!(
                matches(&dest, f, cancel).await,
                "component verification failed"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(
                    &dest,
                    std::fs::Permissions::from_mode(if f.executable { 0o755 } else { 0o644 }),
                )?;
            }
            #[cfg(not(unix))]
            let _ = f.executable;
            if fetch {
                done += f.size;
                report(done, Some(size))
            }
        }
        ensure!(
            !cancel.is_cancelled() && !target.try_exists()?,
            "update cancelled or destination changed"
        );
        verify_tree(temp.path(), &plan)?;
        std::fs::rename(temp.path(), &target)?;
        result["folder"] = json!(target);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn component_updates_reject_foreign_paths_and_other_signatures() {
        for p in [
            "../data",
            "C:/UFD.exe",
            "UFD Files/settings.toml",
            "/tmp/test",
            "x\\..\\y",
            "bin//a",
            "a:b",
            "x/.git/config",
        ] {
            assert!(!valid_path(p), "{p}");
        }
        assert!(valid_path("UFD.app/Contents/Resources/ufd-cli"));
        let catalog = json!({"body":include_str!("../../Plugins/catalog-v2.json"),"signature":include_str!("../../Plugins/catalog-v2.sig").trim()});
        assert!(verify(catalog.to_string().as_bytes()).is_err());
    }
}
