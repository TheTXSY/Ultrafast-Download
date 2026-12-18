//! Version-pinned, user-initiated installation of the optional portable media tools.
use crate::{
    Store,
    cancel::operation,
    components::locate,
    net::scoped_client,
    security::{self, Verdict},
    storage::{ensure_directory, ensure_regular_file, sha256},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

struct Binary {
    name: &'static str,
    size: u64,
    digest: &'static str,
}
struct Package {
    directory: &'static str,
    label: &'static str,
    source: &'static str,
    size: u64,
    digest: &'static str,
    archive_prefix: Option<&'static str>,
    files: &'static [Binary],
}

const PACKAGES: &[Package] = &[
    Package {
        directory: "yt-dlp-2026.11.23-win-x64",
        label: "视频解析器",
        source: "https://github.com/yt-dlp/yt-dlp/releases/download/2026.11.23/yt-dlp.exe",
        size: 23_627_865,
        digest: "622ed48023cac1daa52a3bf3a6ac38f03514de214b5f0fa069389fd0f6d17e5c",
        archive_prefix: None,
        files: &[Binary {
            name: "yt-dlp.exe",
            size: 23_627_865,
            digest: "622ed48023cac1daa52a3bf3a6ac38f03514de214b5f0fa069389fd0f6d17e5c",
        }],
    },
    Package {
        directory: "quickjs-0.18.0-win-x64",
        label: "解析运行时",
        source: "https://github.com/quickjs-ng/quickjs/releases/download/v0.18.0/qjs-windows-x86_64.exe",
        size: 1_873_152,
        digest: "ff03398d74ea6e6bd3a8e58058f7003225abcac229d7d57775b7aaae812a49c7",
        archive_prefix: None,
        files: &[Binary {
            name: "qjs.exe",
            size: 1_873_152,
            digest: "ff03398d74ea6e6bd3a8e58058f7003225abcac229d7d57775b7aaae812a49c7",
        }],
    },
    Package {
        directory: "ffmpeg-9.1-win-x64",
        label: "音视频处理",
        source: "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.7z",
        size: 36_671_021,
        digest: "835b9a733445ba7a56a37a26cf7bde84e2f3ce7da2a8ec984276bb2abb1b922c",
        archive_prefix: Some("ffmpeg-9.1-essentials_build/bin/"),
        files: &[
            Binary {
                name: "ffmpeg.exe",
                size: 110_590_976,
                digest: "ed8f66cb877087a96f5bbb40a2944f0e764f2ad8870d5cb647360d912e62bc07",
            },
            Binary {
                name: "ffprobe.exe",
                size: 110_374_912,
                digest: "df0199f606faa88e9ad192732a7c3987acfb647663534c297772e17730611a08",
            },
            Binary {
                name: "ffplay.exe",
                size: 112_080_896,
                digest: "b548206c6ecfef75675816c04eda3ca7414dea31ce02ddfc016fd804e0c6a897",
            },
        ],
    },
    Package {
        directory: "nvidia-vsr-9.14-win-x64",
        label: "NVIDIA RTX 超分辨率",
        source: "https://github.com/rigaya/NVEnc/releases/download/9.14/NVEncC_9.14_x64.7z",
        size: 61_751_663,
        digest: "4213401cda2510f265fc614da8a913d244f9bb13a8cf3e8aa9b5458c2cd94308",
        archive_prefix: Some(""),
        files: &[
            Binary {
                name: "avcodec-62.dll",
                size: 40_482_816,
                digest: "54a6335e2c384f67cd22c44d908d35d181078d6d93b9d0d79886c1b99a553094",
            },
            Binary {
                name: "avdevice-62.dll",
                size: 124_928,
                digest: "f56bfb79bd035f81bca4dc943b8216021d649c9382fec9acbbc552bf6358ec96",
            },
            Binary {
                name: "avfilter-11.dll",
                size: 9_843_200,
                digest: "07b5ad7ba969e40b715ef3b0b673444f002d1030d81b2c853af3b6d080ed8d81",
            },
            Binary {
                name: "avformat-62.dll",
                size: 5_916_160,
                digest: "78498d7821e47669715b8536388a287112d6d2951d0855c63d136425dba33f93",
            },
            Binary {
                name: "avutil-60.dll",
                size: 2_640_384,
                digest: "c871b0e6a7a92cf616a8cfb89469fc2bfefc9da647a57eb112a809a7137a9567",
            },
            Binary {
                name: "cudart64_110.dll",
                size: 466_488,
                digest: "edc35e7d0fa3f257bbedfa7888911080c5696acdd40b6187b6dd0173f20759ad",
            },
            Binary {
                name: "libass-9.dll",
                size: 5_876_886,
                digest: "19cac3082b383a4987c8df5bdc715d465cf2153aebcd893343cdd63eaf704664",
            },
            Binary {
                name: "libplacebo-351.dll",
                size: 15_471_104,
                digest: "f97074508814e5a4f96a533ff0f2679c4c67022b3f53086a60252b77510d5304",
            },
            Binary {
                name: "libvmaf.dll",
                size: 1_911_808,
                digest: "1ba6861039ba666328e6170e53533ea6920f57cf3dde431b10f2eef6640e6fb3",
            },
            Binary {
                name: "msvcp140.dll",
                size: 573_008,
                digest: "a030dc2dfd2eca28a9375c92989adf4daf161f988db5e16b9e10678eb0dff4c7",
            },
            Binary {
                name: "NVEncC64.exe",
                size: 48_657_408,
                digest: "52aebad405c7e521a95a62a9a04b79fb390521e9c68e68da5d7be87590775168",
            },
            Binary {
                name: "NVEncNVSDKNGX.dll",
                size: 378_880,
                digest: "82577f53690151aa832c478f639e5aa7c78bba7eb5a2c48a48eae43a0cc4c0a9",
            },
            Binary {
                name: "nvngx_vsr.dll",
                size: 19_140_144,
                digest: "c3d88eea5ff7a548edefa66414cf6e77464d0947277c904f324dd23abf58a1ed",
            },
            Binary {
                name: "nvrtc-builtins64_118.dll",
                size: 7_909_888,
                digest: "8642cd940445f0eb79ae73c04b3dfb8c8e61fc3aca191dc2239b28a9cb6964d8",
            },
            Binary {
                name: "nvrtc64_112_0.dll",
                size: 40_629_248,
                digest: "7a1d6c894d9db5f043e7cca5ea328bc4f29c45aa7af3f0dd1bde1f31f02b41bd",
            },
            Binary {
                name: "swresample-6.dll",
                size: 493_568,
                digest: "a4d4504f3c23c4a07ee3418e177df5357f3264fbd830861a9074629ba82e609a",
            },
            Binary {
                name: "vcruntime140.dll",
                size: 119_376,
                digest: "f843cd00d9aff9a902dd7c98d6137639a10bd84904d81a085c28a3b29f8223c1",
            },
            Binary {
                name: "vcruntime140_1.dll",
                size: 49_776,
                digest: "e4e85eea1106d361923995e53a0b961a28d4fb58555f40945003f35e5bf2c273",
            },
        ],
    },
];

const WINDOWS_X64: bool = cfg!(all(target_os = "windows", target_arch = "x86_64"));

/// Download bytes and unpacked bytes have different denominators. A complete
/// download is never a signal that the inspected binaries have been activated.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "phase", rename_all = "kebab-case")]
pub enum MediaInstallStep {
    Check,
    Connect,
    Download,
    Unpack {
        file: &'static str,
        bytes: u64,
        size: u64,
    },
    Scan {
        file: &'static str,
        index: usize,
        count: usize,
    },
    Activate,
    Ready,
}
pub(crate) type Notify<'a> = &'a (dyn Fn(&str, u64, u64, MediaInstallStep) + Send + Sync);

pub(crate) fn managed_executable(store: &Store, name: &str) -> Option<PathBuf> {
    if !WINDOWS_X64 {
        return None;
    }
    let filename = format!("{name}.exe");
    let group = PACKAGES
        .iter()
        .find(|p| p.files.iter().any(|f| f.name == filename))?;
    let root = store.root().join("components");
    let dir = root.join(group.directory);
    ensure_directory(&root).ok()?;
    ensure_directory(&dir).ok()?;
    let path = dir.join(filename);
    ensure_regular_file(&path).ok()?;
    Some(path)
}

/// Only first use of a managed executable reads its full contents. Keeping
/// the verified handles open prevents replacement while this Store is alive.
#[derive(Clone, Debug, Default)]
pub(crate) struct ToolPins(Arc<Mutex<HashMap<PathBuf, security::InputGuard>>>);

impl ToolPins {
    fn verify(&self, path: &Path, package: &Package) -> Result<()> {
        let dir = path.parent().context("missing component directory")?;
        ensure_directory(dir)?;
        let mut pins = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("组件校验状态异常"))?;
        check_members(dir, package)?;
        let mut new = Vec::new();
        // Independent FFmpeg programs are large. Only pin the requested
        // executable and the bundled shared libraries it could load.
        for file in package.files {
            if !file.name.ends_with(".dll") && path.file_name() != Some(file.name.as_ref()) {
                continue;
            }
            let target = dir.join(file.name);
            if let Some(pin) = pins.get(&target) {
                pin.check()?;
                continue;
            }
            let guard = security::InputGuard::open(&target)?;
            let reader = File::open(&target)?;
            ensure!(
                reader.metadata()?.len() == file.size,
                "组件大小与发布记录不符"
            );
            verified_copy(reader, std::io::sink(), file, &CancellationToken::new())?;
            guard.check()?;
            new.push((target, guard));
        }
        pins.extend(new);
        ensure!(pins.contains_key(path), "组件不在发布清单内");
        Ok(())
    }
}

fn check_members(dir: &Path, package: &Package) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        ensure!(
            package.files.iter().any(|f| name == f.name),
            "便携组件目录中存在发布清单以外的文件"
        );
        ensure_regular_file(&entry.path())?;
    }
    Ok(())
}

pub(crate) async fn verify_managed_tool(store: &Store, path: &Path) -> Result<()> {
    if !WINDOWS_X64 {
        return Ok(());
    }
    let root = store.root().join("components");
    let Some(package) = PACKAGES
        .iter()
        .find(|p| path.parent() == Some(root.join(p.directory).as_path()))
    else {
        // User-managed tools and PATH entries have no UFD digest to pin.
        return Ok(());
    };
    ensure_directory(&root)?;
    let pins = store.tool_pins.clone();
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || pins.verify(&path, package))
        .await?
        .context("便携组件完整性检查失败，已阻止运行")
}

#[derive(Clone, Copy, Debug, Default, clap::ValueEnum, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MediaPack {
    #[default]
    Resolver,
    Processing,
    NvidiaVsr,
    All,
}
impl MediaPack {
    fn packages(self) -> &'static [Package] {
        match self {
            Self::Resolver => &PACKAGES[..2],
            Self::Processing => &PACKAGES[2..3],
            Self::NvidiaVsr => &PACKAGES[3..],
            Self::All => &PACKAGES[..3],
        }
    }
    fn bytes(self) -> u64 {
        self.packages().iter().map(|p| p.size).sum()
    }
    fn ready(self, store: &Store) -> bool {
        WINDOWS_X64
            && self.packages().iter().all(|p| {
                p.files.iter().all(|f| {
                    let path = store
                        .root()
                        .join("components")
                        .join(p.directory)
                        .join(f.name);
                    ensure_regular_file(&path).is_ok()
                        && fs::metadata(path).is_ok_and(|m| m.len() == f.size)
                })
            })
    }
}
#[derive(Serialize)]
pub struct MediaSupport {
    pub installable: bool,
    pub resolver: bool,
    pub javascript: bool,
    pub processing: bool,
    pub portable: bool,
    pub download_bytes: u64,
    pub resolver_bytes: u64,
    pub processing_bytes: u64,
    pub portable_resolver: bool,
    pub portable_processing: bool,
    pub nvidia_vsr: bool,
    pub nvidia_probe: bool,
    pub nvidia_vsr_bytes: u64,
    pub portable_nvidia_vsr: bool,
}
pub fn media_support(store: &Store) -> MediaSupport {
    MediaSupport {
        installable: WINDOWS_X64,
        resolver: locate(store, "yt-dlp").is_some(),
        javascript: locate(store, "qjs")
            .or_else(|| locate(store, "deno"))
            .or_else(|| locate(store, "node"))
            .is_some(),
        processing: locate(store, "ffmpeg").is_some() && locate(store, "ffprobe").is_some(),
        portable: MediaPack::All.ready(store),
        download_bytes: MediaPack::All.bytes(),
        resolver_bytes: MediaPack::Resolver.bytes(),
        processing_bytes: MediaPack::Processing.bytes(),
        portable_resolver: MediaPack::Resolver.ready(store),
        portable_processing: MediaPack::Processing.ready(store),
        nvidia_vsr: WINDOWS_X64 && locate(store, "NVEncC64").is_some(),
        nvidia_probe: WINDOWS_X64 && locate(store, "ffprobe").is_some(),
        nvidia_vsr_bytes: MediaPack::NvidiaVsr.bytes(),
        portable_nvidia_vsr: MediaPack::NvidiaVsr.ready(store),
    }
}

fn check_cancel(cancel: &CancellationToken) -> Result<()> {
    ensure!(!cancel.is_cancelled(), "安装已取消");
    Ok(())
}

fn verified_copy(
    input: impl Read,
    output: impl Write,
    file: &Binary,
    cancel: &CancellationToken,
) -> Result<()> {
    verified_copy_with_progress(input, output, file, cancel, |_| {})
}

fn verified_copy_with_progress(
    mut input: impl Read,
    mut output: impl Write,
    file: &Binary,
    cancel: &CancellationToken,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let mut buffer = [0u8; 64 * 1024];
    let mut count = 0u64;
    let mut digest = Sha256::new();
    loop {
        check_cancel(cancel)?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        ensure!(count <= file.size, "{} 大小不符", file.name);
        digest.update(&buffer[..n]);
        output.write_all(&buffer[..n])?;
        progress(count);
    }
    ensure!(
        count == file.size && hex::encode(digest.finalize()) == file.digest,
        "{} 的 SHA-256 校验失败",
        file.name
    );
    output.flush()?;
    Ok(())
}

fn group_matches(dir: &Path, package: &Package, cancel: &CancellationToken) -> Result<bool> {
    if !dir.try_exists()? {
        return Ok(false);
    }
    ensure_directory(dir)?;
    check_members(dir, package)?;
    for file in package.files {
        let path = dir.join(file.name);
        if !path.try_exists()? {
            return Ok(false);
        }
        ensure_regular_file(&path)?;
        if verified_copy(File::open(path)?, std::io::sink(), file, cancel).is_err() {
            check_cancel(cancel)?;
            return Ok(false);
        }
    }
    Ok(true)
}

async fn fetch(
    client: &reqwest::Client,
    package: &Package,
    path: &Path,
    done: u64,
    total: u64,
    cancel: &CancellationToken,
    notify: Notify<'_>,
) -> Result<()> {
    notify("正在连接下载源", done, total, MediaInstallStep::Connect);
    let mut response = operation(cancel, client.get(package.source).send())
        .await??
        .error_for_status()?;
    ensure!(
        response.content_length().is_none_or(|n| n == package.size),
        "上游文件长度与发布清单不符"
    );
    let mut out =
        tokio::io::BufWriter::with_capacity(256 * 1024, tokio::fs::File::create_new(path).await?);
    let mut hash = Sha256::new();
    let mut count = 0u64;
    let mut last = Instant::now();
    notify(package.label, done, total, MediaInstallStep::Download);
    while let Some(chunk) = operation(cancel, response.chunk()).await?? {
        count += chunk.len() as u64;
        ensure!(count <= package.size, "上游文件超过发布大小");
        hash.update(&chunk);
        out.write_all(&chunk).await?;
        if last.elapsed().as_millis() >= 160 {
            notify(
                package.label,
                done + count,
                total,
                MediaInstallStep::Download,
            );
            last = Instant::now();
        }
    }
    out.flush().await?;
    ensure!(
        count == package.size && hex::encode(hash.finalize()) == package.digest,
        "上游文件校验不符，已停止安装"
    );
    notify(
        package.label,
        done + count,
        total,
        MediaInstallStep::Download,
    );
    Ok(())
}

fn unpack(
    package: &Package,
    payload: &Path,
    output: &Path,
    cancel: &CancellationToken,
    report: impl Fn(MediaInstallStep),
) -> Result<()> {
    if let Some(prefix) = package.archive_prefix {
        let mut archive =
            sevenz_rust2::ArchiveReader::open(payload, sevenz_rust2::Password::empty())?;
        archive.set_thread_count(1);
        let entries = &archive.archive().files;
        ensure!(
            entries.len() <= 1024
                && entries
                    .iter()
                    .try_fold(0u64, |sum, e| sum.checked_add(e.size))
                    .is_some_and(|n| n <= 512 * 1024 * 1024),
            "组件归档超过大小限制"
        );
        let mut extracted = 0;
        let size = package.files.iter().map(|f| f.size).sum();
        let mut bytes = 0;
        archive.for_each_entries(|entry, reader| {
            if cancel.is_cancelled() {
                return Err(sevenz_rust2::Error::Other("安装已取消".into()));
            }
            if let Some(file) = entry
                .name
                .strip_prefix(prefix)
                .and_then(|name| package.files.iter().find(|f| f.name == name))
            {
                if entry.is_directory || entry.is_anti_item || entry.size != file.size {
                    return Err(sevenz_rust2::Error::Other("组件与清单不符".into()));
                }
                let dst = File::create_new(output.join(file.name))?;
                let emit = |n| {
                    report(MediaInstallStep::Unpack {
                        file: file.name,
                        bytes: bytes + n,
                        size,
                    })
                };
                emit(0);
                let mut last = Instant::now();
                verified_copy_with_progress(reader, &dst, file, cancel, |n| {
                    if last.elapsed().as_millis() >= 160 {
                        emit(n);
                        last = Instant::now();
                    }
                })
                .map_err(|e| sevenz_rust2::Error::Other(e.to_string().into()))?;
                dst.sync_all()?;
                emit(file.size);
                bytes += file.size;
                extracted += 1;
            } else {
                // Solid 7z blocks share a decoder across entries.
                std::io::copy(reader, &mut std::io::sink())?;
            }
            Ok(true)
        })?;
        ensure!(extracted == package.files.len(), "归档缺少媒体组件");
    } else {
        fs::rename(payload, output.join(package.files[0].name))?;
    }
    Ok(())
}

pub(crate) async fn install(
    store: &Store,
    worker: Option<&crate::security::Inspector>,
    pack: MediaPack,
    cancel: &CancellationToken,
    notify: Notify<'_>,
) -> Result<()> {
    ensure!(WINDOWS_X64, "自动安装目前支持 Windows x64");
    store.require_consent()?;
    let _lock = store
        .task_lock(&sha256(b"ufd-managed-media-install"))
        .context("已有媒体组件安装正在进行")?;
    let root = store.root().join("components");
    ensure_directory(&root)?;
    let staging = store.root().join("staging");
    ensure_directory(&staging)?;
    let client = scoped_client(false, |u| {
        u.scheme() == "https"
            && matches!(
                u.host_str(),
                Some(
                    "github.com"
                        | "release-assets.githubusercontent.com"
                        | "objects.githubusercontent.com"
                        | "nodejs.org"
                )
            )
    })?;
    let total = pack.bytes();
    let settings = store.settings()?;
    let policy = crate::ScanPolicy::for_level(settings.security, &settings);
    let mut done = 0;
    for package in pack.packages() {
        check_cancel(cancel)?;
        let dest = root.join(package.directory);
        notify("检查已安装组件", done, total, MediaInstallStep::Check);
        let existing = dest.clone();
        let token = cancel.clone();
        if tokio::task::spawn_blocking(move || group_matches(&existing, package, &token)).await?? {
            done += package.size;
            continue;
        }
        let scratch = tempfile::tempdir_in(&staging)?;
        let payload = scratch.path().join("payload");
        let output = scratch.path().join("ready");
        fs::create_dir(&output)?;
        fetch(&client, package, &payload, done, total, cancel, notify)
            .await
            .with_context(|| format!("获取{}失败（{}）", package.label, package.source))?;
        done += package.size;
        let token = cancel.clone();
        let dir = output.clone();
        // Decode off the async worker. Do not queue one UI update per buffer.
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let unpacked = tokio::task::spawn_blocking(move || {
            unpack(package, &payload, &dir, &token, |step| {
                let _ = tx.blocking_send(step);
            })
        });
        while let Some(step) = rx.recv().await {
            notify("解压并校验组件", done, total, step);
        }
        unpacked.await??;
        let mut inspected = Vec::with_capacity(package.files.len());
        for (i, bin) in package.files.iter().enumerate() {
            check_cancel(cancel)?;
            let name = bin.name;
            notify(
                "安全检查",
                done,
                total,
                MediaInstallStep::Scan {
                    file: name,
                    index: i + 1,
                    count: package.files.len(),
                },
            );
            let path = output.join(name);
            security::mark_download(&path)?;
            let report = security::evaluate(
                store,
                security::InputGuard::open(&path)?,
                name,
                policy,
                worker,
                cancel,
                security::Purpose::File,
            )
            .await?;
            match report.verdict {
                Verdict::Release(_) => inspected.push(report.guard),
                Verdict::Awaiting(reason) | Verdict::Quarantine(reason) => {
                    bail!("{} 未通过文件检查：{reason}", bin.name)
                }
            }
        }
        check_cancel(cancel)?;
        for guard in &inspected {
            guard.check()?;
        }
        drop(inspected);
        let _release = store.release_lock(policy)?;
        check_cancel(cancel)?;
        notify("正在启用组件", done, total, MediaInstallStep::Activate);
        if dest.try_exists()? {
            ensure_directory(&dest)?;
            check_members(&dest, package)?;
            // Never attempt to replace a verified, in-use executable to repair
            // a different member of the package.
            let pinned = store
                .tool_pins
                .0
                .try_lock()
                .map_err(|_| anyhow::anyhow!("组件正在校验，请稍后重试"))?;
            for file in package.files {
                let name = file.name;
                let target = dest.join(name);
                if let Some(pin) = pinned.get(&target) {
                    pin.check()?;
                    continue;
                }
                if target.try_exists()? {
                    ensure_regular_file(&target)?;
                }
                fs::rename(output.join(name), target)
                    .context("修复组件失败，请等待使用该组件的任务结束后重试")?;
            }
        } else {
            fs::rename(&output, &dest).context("启用便携组件")?;
        }
    }
    notify("媒体支持已就绪", total, total, MediaInstallStep::Ready);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_tools_are_pinned_on_demand_and_include_adjacent_libraries() -> Result<()> {
        // Arbitrary inert bytes. No executable is started by this test.
        const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let package = Package {
            directory: "tools",
            label: "",
            source: "",
            size: 9,
            digest: "",
            archive_prefix: None,
            files: &[
                Binary {
                    name: "a.exe",
                    size: 3,
                    digest: HASH,
                },
                Binary {
                    name: "b.exe",
                    size: 3,
                    digest: HASH,
                },
                Binary {
                    name: "lib.dll",
                    size: 3,
                    digest: HASH,
                },
            ],
        };
        let dir = tempfile::tempdir()?;
        let a = dir.path().join("a.exe");
        let b = dir.path().join("b.exe");
        let dll = dir.path().join("lib.dll");
        fs::write(&a, b"abc")?;
        fs::write(&b, b"bad")?;
        fs::write(&dll, b"bad")?;
        let pins = ToolPins::default();
        assert!(pins.verify(&a, &package).is_err());
        assert!(pins.0.lock().unwrap().is_empty());
        fs::write(&dll, b"abc")?;
        pins.verify(&a, &package)?;
        pins.clone().verify(&a, &package)?;
        assert_eq!(pins.0.lock().unwrap().len(), 2);
        assert!(pins.verify(&b, &package).is_err());
        #[cfg(windows)]
        {
            assert!(fs::write(&a, b"bad").is_err());
            assert!(fs::write(&dll, b"bad").is_err());
        }
        fs::write(dir.path().join("unlisted.dll"), b"extra")?;
        assert!(pins.verify(&a, &package).is_err());
        drop(pins);
        fs::write(&a, b"bad")?;
        Ok(())
    }
    #[test]
    fn unpack_progress_only_counts_written_bytes_and_stops_on_cancel() {
        let input = vec![0u8; 3 * 64 * 1024];
        let binary = Binary {
            name: "fixture",
            size: input.len() as u64,
            digest: "",
        };
        let cancel = CancellationToken::new();
        let mut written = Vec::new();
        let mut updates = Vec::new();
        let result = verified_copy_with_progress(
            input.as_slice(),
            &mut written,
            &binary,
            &cancel,
            |bytes| {
                updates.push(bytes);
                if updates.len() == 2 {
                    cancel.cancel();
                }
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "安装已取消");
        assert_eq!(updates, vec![65536, 131072]);
        assert_eq!(written.len() as u64, updates[1]);
    }

    #[test]
    fn corrupted_truncated_oversized_and_cancelled_tools_are_never_accepted() {
        let binary = Binary {
            name: "sample",
            size: 3,
            digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        let cancel = CancellationToken::new();
        assert!(verified_copy(&b"abc"[..], Vec::new(), &binary, &cancel).is_ok());
        for bad in [b"abb".as_slice(), b"ab", b"abcd"] {
            assert!(verified_copy(bad, Vec::new(), &binary, &cancel).is_err());
        }
        cancel.cancel();
        assert!(verified_copy(&b"abc"[..], Vec::new(), &binary, &cancel).is_err());
    }
}
