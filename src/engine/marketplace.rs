//! Signed declarative filters, page selectors and language dictionaries. No plugin code runs in either process.
use super::Engine;
use crate::{
    DownloadRequest, Performance, net,
    storage::{create_directory, read_bounded, sha256, write_json},
};
use anyhow::{Context, Result, bail, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path, time::Duration};
use tokio_util::sync::CancellationToken;
use url::Url;

const BASE: &str = "https://raw.githubusercontent.com/TheTXSY/Ultrafast-Download/main/Plugins/";
pub(super) const KEY: &str = "dc7f0562df152502d6ab53996c264f0142222a81402d6ef4347962e2cfb518d1";
const CATALOG_LIMIT: usize = 32768;
const PACK_LIMIT: u64 = 131072;
const STATE_LIMIT: u64 = 512 * 1024;

#[derive(Clone, Serialize, Deserialize)]
struct Signed {
    body: String,
    signature: String,
}
#[derive(Deserialize)]
struct Catalog {
    revision: u64,
    plugins: Vec<Manifest>,
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    id: String,
    name: String,
    version: String,
    api: u32,
    os: String,
    arch: String,
    minimum: String,
    before: String,
    permission: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ui: Option<PackUi>,
    size: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
struct Release {
    catalog: Signed,
    payload: String,
}
#[derive(Serialize, Deserialize)]
struct Installed {
    enabled: bool,
    current: Release,
    previous: Option<Release>,
}
#[derive(Serialize, Deserialize)]
struct PackUi {
    description: [String; 3],
    #[serde(default)]
    examples: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LanguagePack {
    locale: String,
    name: String,
    fallback: String,
    width: u16,
    strings: std::collections::BTreeMap<String, String>,
}

type Rules = Vec<(String, u8)>;
enum Content {
    Web(Rules),
    Site(Vec<crate::discovery::SiteRule>),
    Language(LanguagePack),
}

fn valid_attribute(value: &str) -> bool {
    value.starts_with("data-")
        && (6..=48).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn valid_host(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

pub(super) fn version(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.split('.');
    let mut number = [0; 3];
    for part in &mut number {
        let field = parts.next()?;
        if !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *part = field.parse().ok()?;
    }
    parts.next().is_none().then_some(number)
}

fn parse_selectors(payload: &str, extended: bool) -> Result<Vec<crate::discovery::SiteRule>> {
    let rules: Vec<crate::discovery::SiteRule> = serde_json::from_str(payload)?;
    ensure!(
        (1..=16).contains(&rules.len())
            && rules.iter().all(|r| (r.host == "*" || valid_host(&r.host))
                && (valid_attribute(&r.attribute) || (extended && r.valid_extension()))),
        "invalid asset selector"
    );
    Ok(rules)
}

impl Engine {
    /// Exercise unsigned selectors exclusively on local data. Never fetch
    /// URLs, invoke adapters, cache the document or modify the installed set.
    pub fn test_pack(&self, pack: &Path, html: &Path, url: &Url) -> Result<crate::Discovery> {
        self.store.require_consent()?;
        net::validate_url(url, true)?;
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "a HTTP(S) page URL is required"
        );
        for path in [pack, html] {
            crate::storage::ensure_regular_file(path)?;
        }
        let payload = String::from_utf8(read_bounded(pack, PACK_LIMIT)?)?;
        let rules = parse_selectors(&payload, true)?;
        let bytes = read_bounded(html, 2 * 1024 * 1024)?;
        Ok(crate::discovery::preview_rules(url, &bytes, &rules))
    }
}

impl Manifest {
    fn compatible(&self) -> bool {
        let current = version(env!("CARGO_PKG_VERSION"));
        self.api == 1
            && match self.permission.as_str() {
                "web.filter-host" => self.os == "windows" && cfg!(windows),
                "site.assets" | "ui.language" | "discovery.extract" => {
                    self.os == "any" || self.os == std::env::consts::OS
                }
                _ => false,
            }
            && (self.arch == "any" || self.arch == std::env::consts::ARCH)
            && version(&self.minimum).is_some_and(|min| Some(min) <= current)
            && version(&self.before).is_some_and(|max| current < Some(max))
    }

    fn rules(&self, payload: &str) -> Result<Content> {
        ensure!(
            payload.len() as u64 == self.size && sha256(payload.as_bytes()) == self.sha256,
            "invalid plugin digest or size"
        );
        if matches!(
            self.permission.as_str(),
            "site.assets" | "discovery.extract"
        ) {
            let rules = parse_selectors(payload, self.permission == "discovery.extract")?;
            return Ok(Content::Site(rules));
        }
        if self.permission == "ui.language" {
            let lang: LanguagePack = serde_json::from_str(payload)?;
            ensure!(
                matches!(lang.fallback.as_str(), "zh-CN" | "en" | "fr")
                    && self.id == format!("lang-{}", lang.locale.to_ascii_lowercase())
                    && !matches!(lang.locale.as_str(), "zh-CN" | "fr" | "en")
                    && (2..=16).contains(&lang.locale.len())
                    && (95..=160).contains(&lang.width)
                    && (1..=64).contains(&lang.name.len())
                    && !lang.name.chars().any(char::is_control)
                    && (1..=2000).contains(&lang.strings.len())
                    && lang
                        .strings
                        .iter()
                        .all(|(k, v)| !k.is_empty() && !v.trim().is_empty() && v.len() <= 4096),
                "invalid language pack"
            );
            return Ok(Content::Language(lang));
        }
        ensure!(self.permission == "web.filter-host", "unknown permission");
        let rules: Rules = serde_json::from_str(payload)?;
        ensure!(
            !rules.is_empty() && rules.len() <= 512,
            "invalid rule count"
        );
        for (host, level) in &rules {
            ensure!(
                (1..=3).contains(level) && valid_host(host),
                "invalid host rule"
            );
        }
        Ok(Content::Web(rules))
    }
}

impl Signed {
    fn bundled() -> Self {
        Self {
            body: include_str!("../../Plugins/catalog-v3.json").replace("\r\n", "\n"),
            signature: include_str!("../../Plugins/catalog-v3.sig")
                .trim()
                .to_owned(),
        }
    }

    fn verify(&self) -> Result<Catalog> {
        ensure!(
            self.body.len() <= CATALOG_LIMIT && self.signature.len() <= 256,
            "catalog too large"
        );
        let key = VerifyingKey::from_bytes(
            &hex::decode(KEY)?
                .try_into()
                .map_err(|_| anyhow::anyhow!("bad public key"))?,
        )?;
        key.verify_strict(
            self.body.as_bytes(),
            &Signature::from_slice(&hex::decode(self.signature.trim())?)?,
        )?;
        let catalog: Catalog = serde_json::from_str(&self.body)?;
        let mut ids = HashSet::new();
        ensure!(catalog.plugins.len() <= 24, "too many plugins");
        for item in &catalog.plugins {
            ensure!(
                (1..=48).contains(&item.id.len())
                    && ids.insert(&item.id)
                    && item
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && version(&item.version).is_some()
                    && (1..=PACK_LIMIT).contains(&item.size),
                "invalid plugin manifest"
            );
        }
        Ok(catalog)
    }
}

impl Release {
    fn verify(&self, id: &str) -> Result<(Manifest, Content)> {
        let entry = self
            .catalog
            .verify()?
            .plugins
            .into_iter()
            .find(|e| e.id == id)
            .context("plugin missing from its signed catalog")?;
        let rules = entry.rules(&self.payload)?;
        Ok((entry, rules))
    }
}

fn load(path: &Path) -> Result<Installed> {
    Ok(serde_json::from_slice(&read_bounded(path, STATE_LIMIT)?)?)
}

// A signed catalog can withdraw a pack. Never run its rules again, but leave
// the verified, locally stored record accessible for an explicit uninstall.
fn retired(dir: &Path, catalog: &Catalog) -> Result<Vec<Manifest>> {
    let mut missing = Vec::new();
    for file in std::fs::read_dir(dir)?.take(128) {
        let file = file?;
        let name = file.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_prefix("pack-"))
            .and_then(|s| s.strip_suffix(".json"))
            && !catalog.plugins.iter().any(|e| e.id == id)
            && let Ok(record) = load(&file.path())
            && let Ok((manifest, _)) = record.current.verify(id)
        {
            missing.push(manifest);
        }
    }
    Ok(missing)
}

fn catalog_at(dir: &Path) -> Result<(Signed, Catalog, &'static str)> {
    let bundled = Signed::bundled();
    let baseline = bundled.verify()?;
    if let Ok(bytes) = read_bounded(&dir.join("catalog-v3.json"), 2 * CATALOG_LIMIT as u64)
        && let Ok(saved) = serde_json::from_slice::<Signed>(&bytes)
        && let Ok(catalog) = saved.verify()
        && catalog.revision >= baseline.revision
    {
        return Ok((saved, catalog, "cache"));
    }
    Ok((bundled, baseline, "bundled"))
}

/// Ship small, version-pinned starting packs for installations without GitHub access.
fn seed(manifest: &Manifest) -> Option<String> {
    let text = match manifest.id.as_str() {
        "media-plus" => include_str!("../../Plugins/media-plus/1.0.0.json"),
        "developer-plus" => include_str!("../../Plugins/developer-plus/1.0.0.json"),
        "gallery-plus" => include_str!("../../Plugins/gallery-plus/1.0.0.json"),
        "academic-plus" => include_str!("../../Plugins/academic-plus/1.0.0.json"),
        "cloud-plus" => include_str!("../../Plugins/cloud-plus/1.0.0.json"),
        "archive-plus" => include_str!("../../Plugins/archive-plus/1.0.0.json"),
        "gallery" => include_str!("../../Plugins/gallery/1.0.0.json"),
        "players" => include_str!("../../Plugins/players/1.0.0.json"),
        "documents" => include_str!("../../Plugins/documents/1.0.0.json"),
        "lang-zh-tw" => include_str!("../../Plugins/lang-zh-tw/1.0.0.json"),
        "lang-ja" => include_str!("../../Plugins/lang-ja/1.0.0.json"),
        "lang-de" => include_str!("../../Plugins/lang-de/1.0.0.json"),
        "lang-es" => include_str!("../../Plugins/lang-es/1.0.0.json"),
        _ => return None,
    }
    .replace("\r\n", "\n");
    (sha256(text.as_bytes()) == manifest.sha256).then_some(text)
}

pub(super) fn site_rules(store: &crate::Store) -> Vec<crate::discovery::SiteRule> {
    let dir = store.root().join("web-plugins");
    if !dir.is_dir() {
        return vec![];
    }
    let Ok((_, catalog, _)) = catalog_at(&dir) else {
        return vec![];
    };
    let mut sites = Vec::new();
    for m in catalog.plugins.into_iter().filter(|m| {
        matches!(m.permission.as_str(), "site.assets" | "discovery.extract") && m.compatible()
    }) {
        if let Ok(record) = load(&dir.join(format!("pack-{}.json", m.id)))
            && record.enabled
            && let Ok((manifest, Content::Site(values))) = record.current.verify(&m.id)
            && manifest.compatible()
            && manifest.permission == m.permission
        {
            sites.extend(values)
        }
    }
    sites
}

impl Engine {
    async fn remote_catalog(&self) -> Result<Signed> {
        let fetch = async |file: &str, limit| -> Result<String> {
            let response = self
                .http
                .get(&Url::parse(&format!("{BASE}{file}"))?, false)
                .await?;
            Ok(String::from_utf8(
                net::bounded_body(net::checked(response)?, limit).await?,
            )?)
        };
        let (body, signature) = tokio::try_join!(
            fetch("catalog-v3.json", CATALOG_LIMIT),
            fetch("catalog-v3.sig", 256)
        )?;
        Ok(Signed { body, signature })
    }

    /// Internal desktop commands. Only an explicit refresh or install uses the network.
    pub async fn web_plugins(
        &self,
        action: &str,
        id: &str,
        expected_revision: Option<u64>,
        cancel: &CancellationToken,
        report: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<Value> {
        self.pack_action(action, id, expected_revision, cancel, report, None)
            .await
    }

    /// Import only the reviewed payload pinned by the currently verified catalog.
    pub async fn install_offline_pack(
        &self,
        id: &str,
        revision: u64,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        self.pack_action("install", id, Some(revision), cancel, |_, _| {}, Some(path))
            .await
    }

    async fn pack_action(
        &self,
        action: &str,
        id: &str,
        expected_revision: Option<u64>,
        cancel: &CancellationToken,
        report: impl FnMut(u64, Option<u64>) + Send,
        import: Option<&Path>,
    ) -> Result<Value> {
        self.store.require_consent()?;
        let dir = self.store.root().join("web-plugins");
        create_directory(&dir)?;
        // A slow catalog request must not prevent an offline disable or uninstall.
        // Re-read the revision under the writer lock after the network wait.
        let update = if action == "refresh" {
            tokio::select! {
                _ = cancel.cancelled() => bail!("refresh cancelled"),
                result = tokio::time::timeout(Duration::from_secs(8), self.remote_catalog()) => result.ok().and_then(Result::ok),
            }
        } else {
            None
        };
        let _lock = if matches!(action, "list" | "rules") {
            None
        } else if action == "refresh" {
            self.store.task_lock(&sha256(b"ufd-web-plugins")).ok()
        } else {
            Some(self.store.task_lock(&sha256(b"ufd-web-plugins"))?)
        };
        let (signed, mut catalog, mut source) = catalog_at(&dir)?;
        let mut offline = false;
        if action == "refresh" {
            if let Some(next) = update
                && _lock.is_some()
                && let Ok(parsed) = next.verify()
                && (parsed.revision > catalog.revision
                    || (parsed.revision == catalog.revision && next.body == signed.body))
            {
                write_json(&dir.join("catalog-v3.json"), &next)?;
                source = "github";
                catalog = parsed;
            } else {
                offline = true;
            }
        } else if !matches!(action, "list" | "rules") {
            let withdrawn = if action == "remove" {
                retired(&dir, &catalog)?
            } else {
                Vec::new()
            };
            let manifest = catalog
                .plugins
                .iter()
                .chain(&withdrawn)
                .find(|entry| entry.id == id)
                .context("unknown plugin")?;
            let path = dir.join(format!("pack-{id}.json"));
            match action {
                "remove" => {
                    if path.try_exists()? {
                        crate::storage::ensure_regular_file(&path)?;
                        std::fs::remove_file(&path)?;
                    }
                }
                "install" => {
                    ensure!(
                        expected_revision == Some(catalog.revision),
                        "plugin catalog changed; refresh and review the selected version"
                    );
                    ensure!(manifest.compatible(), "incompatible plugin");
                    let old = load(&path).ok().filter(|p| p.current.verify(id).is_ok());
                    if let Some(prior) = &old {
                        let (previous, _) = prior.current.verify(id)?;
                        ensure!(
                            version(&previous.version) <= version(&manifest.version),
                            "plugin downgrade rejected"
                        );
                        if previous.sha256 == manifest.sha256
                            && previous.version == manifest.version
                        {
                            bail!("already installed");
                        }
                        ensure!(
                            version(&previous.version) < version(&manifest.version),
                            "plugin version must advance"
                        );
                    }
                    let payload = if let Some(file) = import {
                        crate::storage::ensure_regular_file(file)?;
                        String::from_utf8(read_bounded(file, manifest.size)?)?
                    } else if let Some(local) = seed(manifest) {
                        local
                    } else {
                        let scratch = tempfile::tempdir_in(&dir)?;
                        let file = scratch.path().join("payload.part");
                        let url = Url::parse(&format!("{BASE}{id}/{}.json", manifest.version))?;
                        let mut req = DownloadRequest::new(url, file.clone());
                        req.performance = Performance::UltraFast;
                        req.expected_sha256 = Some(manifest.sha256.clone());
                        req.max_bytes = Some(manifest.size);
                        tokio::time::timeout(
                            Duration::from_secs(45),
                            self.transfer.download(&req, &file, cancel, report),
                        )
                        .await??;
                        String::from_utf8(read_bounded(&file, PACK_LIMIT)?)?
                    };
                    let release = Release {
                        catalog: signed,
                        payload,
                    };
                    release.verify(id)?;
                    ensure!(!cancel.is_cancelled(), "install cancelled");
                    write_json(
                        &path,
                        &Installed {
                            enabled: old.as_ref().is_none_or(|p| p.enabled),
                            previous: old.map(|p| p.current),
                            current: release,
                        },
                    )?;
                }
                "rollback" | "enable" | "disable" => {
                    let mut installed = load(&path)?;
                    if action == "rollback" {
                        installed.current =
                            installed.previous.take().context("no previous release")?;
                    } else {
                        installed.enabled = action == "enable";
                    }
                    if installed.enabled || action == "rollback" {
                        ensure!(
                            installed.current.verify(id)?.0.compatible(),
                            "incompatible plugin"
                        );
                    }
                    write_json(&path, &installed)?;
                }
                _ => bail!("unknown plugin action"),
            }
        }
        let mut entries = Vec::new();
        let mut filters = Vec::new();
        let mut sites = Vec::new();
        let mut languages = Vec::new();
        if action != "rules" {
            for entry in retired(&dir, &catalog)? {
                entries.push(json!({"manifest":entry, "installed":entry.version,
                    "compatible":false, "damaged":false, "enabled":false, "withdrawn":true}));
            }
        }
        for entry in catalog.plugins {
            let path = dir.join(format!("pack-{}.json", entry.id));
            let saved = load(&path).ok();
            let active = saved
                .as_ref()
                .and_then(|p| p.current.verify(&entry.id).ok());
            let enabled = entry.compatible()
                && saved.as_ref().is_some_and(|p| p.enabled)
                && active.as_ref().is_some_and(|(manifest, _)| {
                    manifest.compatible() && manifest.permission == entry.permission
                });
            if action == "rules" {
                if enabled && let Some((_, rules)) = active {
                    match rules {
                        Content::Web(values) => {
                            filters.push(json!({"id":entry.id, "rules":values}))
                        }
                        Content::Site(values) => sites.extend(values),
                        Content::Language(lang) => languages.push(lang),
                    }
                }
                continue;
            }
            let previous = saved
                .and_then(|p| p.previous)
                .and_then(|p| p.verify(&entry.id).ok())
                .filter(|(m, _)| m.compatible());
            entries.push(json!({
                "manifest":entry, "compatible":entry.compatible(),
                "installed":active.as_ref().map(|(m,_)|&m.version),
                "enabled":enabled, "damaged":path.exists() && active.is_none(),
                "update":active.is_some_and(|(m,_)| version(&m.version) < version(&entry.version)),
                "previous":previous.map(|(m,_)|m.version)
            }));
        }
        Ok(
            json!({"source":source, "offline":offline, "revision":catalog.revision,
            "entries":entries,"filters":filters,"sites":sites,"languages":languages}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authentic_catalog_and_immutable_payloads() -> Result<()> {
        let mut signed = Signed::bundled();
        let catalog = signed.verify()?;
        for entry in catalog.plugins {
            let bytes = std::fs::read_to_string(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("Plugins")
                    .join(&entry.id)
                    .join(format!("{}.json", entry.version)),
            )?
            .replace("\r\n", "\n");
            entry.rules(&bytes)?;
            assert!(entry.rules(&(bytes + " ")).is_err());
            assert_eq!(entry.compatible(), entry.os == "any" || cfg!(windows));
        }
        signed.body.push(' ');
        assert!(signed.verify().is_err());
        assert!(version("../0.1.0").is_none());
        Ok(())
    }
    #[test]
    fn corrupted_cache_does_not_override_trust() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut signed = Signed::bundled();
        signed.body = signed.body.replace("adblock", "../test");
        write_json(&temp.path().join("catalog-v3.json"), &signed)?;
        assert_eq!(catalog_at(temp.path())?.2, "bundled");
        Ok(())
    }

    #[tokio::test]
    async fn seeded_packs_have_separate_permissions_and_disable_offline() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = crate::Store::open(dir.path())?;
        store.accept(crate::storage::POLICY_VERSION)?;
        let engine = Engine::new(store.clone())?;
        let cancel = CancellationToken::new();
        let revision = Signed::bundled().verify()?.revision;
        for id in [
            "players",
            "gallery",
            "documents",
            "lang-zh-tw",
            "lang-de",
            "lang-es",
            "lang-ja",
        ] {
            engine
                .web_plugins("install", id, Some(revision), &cancel, |_, _| {})
                .await?;
        }
        let active = engine
            .web_plugins("rules", "", None, &cancel, |_, _| {})
            .await?;
        assert_eq!(active["filters"], json!([]));
        assert_eq!(active["languages"].as_array().unwrap().len(), 4);
        assert!(site_rules(&store).iter().any(|s| s.attribute == "data-mp3"));
        engine
            .web_plugins("disable", "players", None, &cancel, |_, _| {})
            .await?;
        assert!(!site_rules(&store).iter().any(|s| s.attribute == "data-mp3"));
        engine
            .web_plugins("remove", "lang-de", None, &cancel, |_, _| {})
            .await?;
        let active = engine
            .web_plugins("rules", "", None, &cancel, |_, _| {})
            .await?;
        assert_eq!(active["languages"].as_array().unwrap().len(), 3);
        Ok(())
    }
    #[tokio::test]
    async fn installed_state_cannot_supply_rules_without_a_valid_release() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = crate::Store::open(temp.path())?;
        let engine = Engine::new(store.clone())?;
        let cancel = CancellationToken::new();
        let invoke = |action| engine.web_plugins(action, "adblock", None, &cancel, |_, _| {});
        assert!(invoke("list").await.is_err());
        store.accept(crate::storage::POLICY_VERSION)?;
        assert!(
            invoke("install")
                .await
                .unwrap_err()
                .to_string()
                .contains("catalog changed")
        );
        let dir = temp.path().join("web-plugins");
        create_directory(&dir)?;
        let path = dir.join("pack-adblock.json");
        let release = || Release {
            catalog: Signed::bundled(),
            payload: include_str!("../../Plugins/adblock/1.0.0.json").replace("\r\n", "\n"),
        };
        let mut record = Installed {
            enabled: true,
            current: release(),
            previous: Some(release()),
        };
        write_json(&path, &record)?;
        let empty = Catalog {
            revision: 2,
            plugins: vec![],
        };
        assert_eq!(retired(&dir, &empty)?[0].id, "adblock");
        assert_eq!(
            invoke("rules").await?["filters"].as_array().unwrap().len(),
            usize::from(cfg!(windows))
        );
        record.current.payload.push(' ');
        write_json(&path, &record)?;
        assert_eq!(invoke("rules").await?["filters"], json!([]));
        assert!(invoke("enable").await.is_err());
        if cfg!(windows) {
            invoke("rollback").await?;
            assert!(invoke("rollback").await.is_err());
            assert!(load(&path)?.current.verify("adblock").is_ok());
        }
        invoke("remove").await?;
        assert!(!path.exists());
        Ok(())
    }
}
