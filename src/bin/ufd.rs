#[path = "../desktop/service.rs"]
mod desktop_service;

#[cfg(windows)]
#[path = "../desktop/inspector.rs"]
mod inspector;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use ufd_core::{
    CrawlOptions, DownloadRequest, Engine, MediaAction, Performance, Phase, Progress,
    ProgressHandler, ResumeAccess, SecurityLevel, Store,
};
use url::Url;

#[derive(Parser)]
#[command(
    name = "ufd",
    about = "Ultrafast Download (UFD) by TheTXSY — portable download manager and media collector",
    version
)]
struct Cli {
    #[arg(long, global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    quiet: bool,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(hide = true)]
    DesktopSession,
    /// Download files, media manifests, or authorized peer-to-peer content.
    Get(Box<Get>),
    /// Find resources behind a webpage or a supported share link.
    Resolve {
        url: Url,
        #[arg(long)]
        allow_private: bool,
        #[arg(long, conflicts_with = "allow_private")]
        media: bool,
        #[cfg(feature = "plugins")]
        #[arg(long)]
        plugin: Option<String>,
    },
    /// Find files by following HTML links within a site.
    Crawl(Crawl),
    /// Save an offline snapshot of pages and their downloadable files.
    Mirror {
        #[command(flatten)]
        crawl: Crawl,
        #[arg(long)]
        output: PathBuf,
        #[arg(long, value_name = "FILE")]
        rendered_html: Option<PathBuf>,
    },
    /// List downloadable files in a WebDAV collection.
    Dav {
        url: Url,
        #[arg(long)]
        allow_private: bool,
    },
    /// Continue an interrupted download or retry pending file inspection.
    Resume {
        id: String,
        #[arg(long)]
        source: Option<Url>,
        #[arg(long)]
        allow_private: bool,
        #[arg(long)]
        allow_peer_upload: bool,
    },
    /// Inspect locally saved tasks.
    Jobs,
    /// Show or accept the usage policy.
    Policy {
        #[command(subcommand)]
        action: Policy,
    },
    /// Inspect or change default preferences.
    Settings(Settings),
    /// Check or clear disposable cached data.
    Cache {
        #[arg(long)]
        clear: bool,
    },
    /// Report the inspection worker, resource limits and available local scanners without scanning.
    Security,
    /// Locate optional helper executables.
    Components,
    /// Show media capabilities or install the verified portable media tools.
    MediaSupport {
        #[arg(long)]
        install: bool,
        #[arg(long, value_enum, default_value = "resolver", requires = "install")]
        pack: ufd_core::MediaPack,
    },
    /// Read hardware information and manage the optional Windows power lease.
    Boost {
        #[command(subcommand)]
        action: Boost,
    },
    /// Verify a signed release manifest and its local artifact.
    VerifyUpdate {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        signature: PathBuf,
        #[arg(long)]
        artifact: PathBuf,
    },
    /// Compare proposed selectors against a local HTML fixture without network access.
    TestPack {
        pack: PathBuf,
        html: PathBuf,
        #[arg(long)]
        url: Url,
    },
    /// Manage signed discovery, website, language and filter packs.
    Packs {
        #[arg(default_value="list", value_parser=["list","refresh","install","enable","disable","rollback","remove"])]
        action: String,
        id: Option<String>,
        /// Pin installation to the catalog revision you reviewed in packs list.
        #[arg(long)]
        revision: Option<u64>,
        /// Install the local payload only if its hash matches the signed catalog.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Install a reviewed local WASM provider and its domain permissions.
    #[cfg(feature = "plugins")]
    InstallPlugin {
        name: String,
        module: PathBuf,
        #[arg(long)]
        sha256: String,
        #[arg(long = "host", required = true)]
        hosts: Vec<String>,
    },
}

#[derive(Subcommand)]
enum Policy {
    /// Read the usage policy in the saved interface language or a language you choose.
    Show {
        /// Print only the key points, including liability limits and your rights.
        #[arg(long)]
        summary: bool,
        #[arg(long, alias = "lang", value_enum, ignore_case = true)]
        language: Option<ufd_core::InterfaceLanguage>,
    },
    /// Explicitly agree to the entire policy for this data directory.
    Accept {
        #[arg(long)]
        version: String,
    },
}

#[derive(Subcommand)]
enum Boost {
    Status,
    Lease {
        #[arg(long, default_value_t = 120)]
        seconds: u32,
    },
    Restore,
}

#[derive(Args)]
struct Crawl {
    url: Url,
    #[arg(long, default_value_t = 2)]
    depth: usize,
    #[arg(long, default_value_t = 24)]
    pages: usize,
    #[arg(long, default_value_t = 4)]
    concurrency: usize,
    #[arg(long)]
    allow_private: bool,
}

impl Crawl {
    fn options(&self) -> CrawlOptions {
        CrawlOptions {
            depth: self.depth,
            pages: self.pages,
            concurrency: self.concurrency,
            allow_private: self.allow_private,
        }
    }
}

#[derive(ValueEnum, Clone, Copy)]
enum Mode {
    Lite,
    Balanced,
    UltraFast,
}

impl From<Mode> for Performance {
    fn from(value: Mode) -> Self {
        match value {
            Mode::Lite => Self::Lite,
            Mode::Balanced => Self::Balanced,
            Mode::UltraFast => Self::UltraFast,
        }
    }
}

#[derive(ValueEnum, Clone, Copy)]
enum Safety {
    Standard,
    Enhanced,
}

impl From<Safety> for SecurityLevel {
    fn from(value: Safety) -> Self {
        match value {
            Safety::Standard => Self::Standard,
            Safety::Enhanced => Self::Enhanced,
        }
    }
}

#[derive(Args)]
struct Settings {
    /// Reuse short-lived performance hints across sessions. False clears saved hints.
    #[arg(long,value_parser=clap::value_parser!(bool))]
    route_history: Option<bool>,
    #[arg(long)]
    mode: Option<Mode>,
    #[arg(long)]
    safety: Option<Safety>,
    #[arg(long)]
    output_directory: Option<PathBuf>,
    #[arg(long)]
    ipfs_gateway: Option<Url>,
    #[arg(long, value_parser = clap::value_parser!(bool), help = "Use ESET on-demand scan, subject to its cloud and sample submission settings")]
    eset_scan: Option<bool>,
    #[arg(long, value_parser = clap::value_parser!(bool), help = "Use Microsoft Defender custom file scans on Windows, under the device protection policy")]
    defender_scan: Option<bool>,
}

#[derive(Args)]
struct Get {
    #[arg(required = true, value_name = "LINK_OR_FILE")]
    input: Vec<String>,
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[arg(long = "mirror-url")]
    mirrors: Vec<Url>,
    #[arg(long)]
    sha256: Option<String>,
    #[arg(long)]
    mode: Option<Mode>,
    /// Request a minimum safety level. Saved settings and previous requirements still apply.
    #[arg(long)]
    safety: Option<Safety>,
    #[arg(long)]
    max_bytes: Option<u64>,
    #[arg(long)]
    audio: bool,
    #[arg(long, conflicts_with_all=["audio","clip","merge_audio"])]
    original_audio: bool,
    /// Export a local video using NVIDIA RTX Video Super Resolution.
    #[arg(long, conflicts_with_all = ["audio", "original_audio", "clip", "merge_audio", "manifest"])]
    nvidia_vsr: bool,
    #[arg(long, requires = "nvidia_vsr")]
    nvidia_mode: Option<ufd_core::NvidiaMode>,
    #[arg(long, requires = "nvidia_vsr")]
    nvidia_model: Option<ufd_core::NvidiaModel>,
    #[arg(long, requires = "nvidia_vsr")]
    nvidia_quality: Option<ufd_core::NvidiaQuality>,
    #[arg(long, requires = "nvidia_vsr", conflicts_with = "nvidia_resolution", value_parser = clap::value_parser!(u8).range(2..=4))]
    nvidia_scale: Option<u8>,
    #[arg(long, requires = "nvidia_vsr", value_name = "WIDTHxHEIGHT")]
    nvidia_resolution: Option<String>,
    #[arg(long, value_names = ["START_SECONDS", "END_SECONDS"], num_args = 2)]
    clip: Vec<f64>,
    /// Export the selected interval. A frame uses its first timestamp.
    #[arg(long, requires = "clip", conflicts_with = "audio")]
    export: Option<ufd_core::FocusFormat>,
    #[arg(long, conflicts_with = "audio")]
    merge_audio: Option<Url>,
    /// Re-inspect this authorized page once if its temporary link expires.
    #[arg(long)]
    source_page: Option<Url>,
    #[arg(long)]
    http3: bool,
    /// Use these local interface addresses for ordinary HTTP downloads.
    #[arg(long = "bind-address")]
    bind_addresses: Vec<std::net::IpAddr>,
    /// Read the source as an HLS/DASH manifest even if its URL has no file extension.
    #[arg(long)]
    manifest: bool,
    #[arg(long)]
    allow_private: bool,
    #[arg(long)]
    allow_peer_upload: bool,
}

fn main() {
    if let Some(result) = ufd_core::launch_inspection_worker() {
        if result.is_err() {
            std::process::exit(1);
        }
        return;
    }
    run_cli();
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn run_cli() {
    let status = match run(Cli::parse()).await {
        Ok(status) => status,
        Err(error) => {
            eprintln!("UFD: {error:#}");
            1
        }
    };
    if status != 0 {
        std::process::exit(status);
    }
}

fn inspection_worker() -> Result<PathBuf> {
    let this = std::env::current_exe()?;
    // A standalone CLI remains a full inspection worker. Never start an
    // unverified sibling, including in a partially upgraded portable folder.
    #[cfg(windows)]
    if let Some(worker) = inspector::packaged(&this) {
        return Ok(worker);
    }
    Ok(this)
}

async fn run(cli: Cli) -> Result<i32> {
    let store = match cli.data_dir {
        Some(path) => Store::open(path)?,
        None => Store::portable()?,
    };
    let print = !cli.quiet;
    match cli.command {
        Action::DesktopSession => desktop_service::serve(store).await?,
        Action::Policy {
            action: Policy::Show { summary, language },
        } => {
            let language =
                language.unwrap_or_else(|| store.settings().unwrap_or_default().interface_language);
            let text = if summary {
                language.policy_summary()
            } else {
                language.usage_policy()
            };
            println!("{}", text.trim_end());
        }
        Action::Policy {
            action: Policy::Accept { version },
        } => {
            store.accept(&version)?;
            println!("Accepted UFD policy v{version}.");
        }
        Action::Settings(options) => configure(&store, options)?,
        Action::Cache { clear } => {
            let size = if clear {
                store.clear_cache()?
            } else {
                store.cache_bytes()?
            };
            println!("{size} bytes {}", if clear { "cleared" } else { "cached" });
        }
        Action::Security => {
            let settings = store.settings()?;
            let worker = inspection_worker()?;
            json(&serde_json::json!({
                "engine": "HyperShield-EXLite v2.0 Reinforced",
                "worker": worker.file_name().and_then(|s| s.to_str()),
                "settings": ufd_core::ScanPolicy::for_level(settings.security, &settings),
                "scanner_support": ufd_core::scanner_support(),
                "limits": ufd_core::inspection_limits(),
            }))?;
        }
        Action::Components => json(&ufd_core::components(&store))?,
        Action::Jobs => json(&store.jobs()?)?,
        Action::Boost { action } => match action {
            Boost::Status => json(&ufd_core::hardware(&store))?,
            Boost::Lease { seconds } => {
                store.require_consent()?;
                ufd_core::request_power_lease(&store, seconds)?;
                println!(
                    "Requested a temporary Windows power plan for up to {seconds} seconds. Ctrl+C ends the lease."
                );
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(seconds as u64)) => (),
                    _ = tokio::signal::ctrl_c() => (),
                }
            }
            Boost::Restore => ufd_core::request_power_restore(&store)?,
        },
        Action::VerifyUpdate {
            manifest,
            signature,
            artifact,
        } => json(&ufd_core::verify_update(&store, &manifest, &signature, &artifact).await?)?,
        #[cfg(feature = "plugins")]
        Action::InstallPlugin {
            name,
            module,
            sha256,
            hosts,
        } => {
            ufd_core::install_plugin(
                &store,
                ufd_core::Plugin {
                    name,
                    hosts,
                    sha256,
                },
                &module,
            )?;
        }
        command => {
            let engine = Engine::new(store)?.with_inspection_worker(inspection_worker()?);
            match command {
                Action::TestPack { pack, html, url } => {
                    json(&engine.test_pack(&pack, &html, &url)?)?
                }
                Action::Packs {
                    action,
                    id,
                    revision,
                    file,
                } => {
                    let listing = matches!(action.as_str(), "list" | "refresh");
                    ensure!(
                        listing == id.is_none(),
                        "specify a pack ID only for a per-pack action"
                    );
                    let id = id.unwrap_or_default();
                    ensure!(
                        action == "install" || file.is_none() && revision.is_none(),
                        "--file and --revision require install"
                    );
                    ensure!(
                        action != "install" || revision.is_some(),
                        "review packs list and specify --revision"
                    );
                    let cancel = cancel_on_signal();
                    let result = if let Some(file) = file {
                        engine
                            .install_offline_pack(
                                &id,
                                revision.context("missing revision")?,
                                &file,
                                &cancel,
                            )
                            .await?
                    } else {
                        engine
                            .web_plugins(&action, &id, revision, &cancel, |_, _| {})
                            .await?
                    };
                    json(&result)?;
                }
                Action::MediaSupport { install, pack } => {
                    if install {
                        engine
                            .install_media_pack(pack, &cancel_on_signal(), &|label, done, total| {
                                if print {
                                    eprintln!("{label}  {done}/{total}");
                                }
                            })
                            .await?;
                    }
                    json(&ufd_core::media_support(engine.store()))?;
                }
                Action::Resolve {
                    url,
                    allow_private,
                    media,
                    #[cfg(feature = "plugins")]
                    plugin,
                } => {
                    if media {
                        json(&engine.discover_media(&url).await?)?;
                        return Ok(0);
                    }
                    #[cfg(feature = "plugins")]
                    if let Some(plugin) = plugin {
                        json(
                            &engine
                                .discover_with_plugin(&plugin, &url, allow_private)
                                .await?,
                        )?;
                        return Ok(0);
                    }
                    json(&engine.discover(&url, allow_private).await?)?;
                }
                Action::Crawl(crawl) => json(&engine.crawl(&crawl.url, crawl.options()).await?)?,
                Action::Mirror {
                    crawl,
                    output,
                    rendered_html,
                } => {
                    let output = std::path::absolute(output)?;
                    let result = if let Some(html) = rendered_html {
                        use std::io::Read;
                        let mut raw = Vec::new();
                        std::fs::File::open(html)?
                            .take(2 * 1024 * 1024 + 1)
                            .read_to_end(&mut raw)?;
                        engine
                            .mirror_rendered(
                                crawl.url,
                                raw,
                                &output,
                                crawl.allow_private,
                                cancel_on_signal(),
                                reporter(print),
                            )
                            .await?
                    } else {
                        engine
                            .mirror(
                                &crawl.url,
                                &output,
                                crawl.options(),
                                cancel_on_signal(),
                                reporter(print),
                            )
                            .await?
                    };
                    let status = i32::from(result.failed > 0) * 2;
                    json(&result)?;
                    return Ok(status);
                }
                Action::Dav { url, allow_private } => {
                    json(&engine.webdav(&url, allow_private).await?)?
                }
                Action::Resume {
                    id,
                    source,
                    allow_private,
                    allow_peer_upload,
                } => {
                    let job = engine
                        .resume_with_access(
                            &id,
                            source,
                            ResumeAccess {
                                allow_private,
                                allow_peer_upload,
                            },
                            cancel_on_signal(),
                            reporter(print),
                        )
                        .await?;
                    json(&job)?;
                    return Ok(if job.phase == Phase::Complete { 0 } else { 2 });
                }
                Action::Get(input) => return get(engine, *input, print).await,
                _ => unreachable!(),
            }
        }
    }
    Ok(0)
}

fn configure(store: &Store, options: Settings) -> Result<()> {
    let changed = options.route_history.is_some()
        || options.mode.is_some()
        || options.safety.is_some()
        || options.output_directory.is_some()
        || options.ipfs_gateway.is_some()
        || options.eset_scan.is_some()
        || options.defender_scan.is_some();
    if !changed {
        return json(&store.settings()?);
    }
    let settings = store.update_settings(|settings| {
        if let Some(value) = options.route_history {
            settings.route_history = value;
        }
        if let Some(mode) = options.mode {
            settings.performance = mode.into();
        }
        if let Some(safety) = options.safety {
            settings.security = safety.into();
        }
        if let Some(directory) = options.output_directory {
            settings.output_directory = Some(std::path::absolute(directory)?);
        }
        if let Some(url) = options.ipfs_gateway {
            ensure!(
                matches!(url.scheme(), "http" | "https")
                    && url.username().is_empty()
                    && url.password().is_none(),
                "use an HTTP(S) IPFS gateway without credentials"
            );
            settings.ipfs_gateway = Some(url.into());
        }
        if let Some(enable) = options.defender_scan {
            settings.defender_scan = enable;
        }
        if let Some(enable) = options.eset_scan {
            settings.eset_scan = enable;
        }
        Ok(())
    })?;
    if options.route_history == Some(false) {
        store.clear_route_history()?;
    }
    json(&settings)
}

async fn get(engine: Engine, options: Get, print: bool) -> Result<i32> {
    engine.store().require_consent()?;
    ensure!(
        options.input.len() <= 128,
        "submit at most 128 links in one batch"
    );
    if options.input.len() != 1 {
        ensure!(
            options.output.is_none()
                && options.sha256.is_none()
                && options.mirrors.is_empty()
                && options.merge_audio.is_none(),
            "output, checksum, mirrors and merge audio apply to one input at a time"
        );
    }
    let settings = engine.store().settings()?;
    let action = match (options.clip.as_slice(), &options.merge_audio, options.audio) {
        ([start, end], companion, _) if options.export.is_some() || companion.is_some() => {
            MediaAction::Focus {
                start: *start,
                end: *end,
                format: options.export.unwrap_or(ufd_core::FocusFormat::Video),
                companion: companion.clone(),
            }
        }
        ([start, end], _, audio) => MediaAction::Clip {
            start: *start,
            end: *end,
            audio,
        },
        ([], Some(url), _) => MediaAction::Merge { audio: url.clone() },
        ([], None, true) => MediaAction::Audio,
        ([], None, false) if options.original_audio => MediaAction::OriginalAudio,
        ([], None, false) if options.nvidia_vsr => {
            let size = if let Some(resolution) = &options.nvidia_resolution {
                let (width, height) = resolution.split_once('x').context("use WIDTHxHEIGHT")?;
                ufd_core::NvidiaSize::Fit {
                    width: width.parse()?,
                    height: height.parse()?,
                }
            } else if let Some(factor) = options.nvidia_scale {
                ufd_core::NvidiaSize::Scale { factor }
            } else {
                settings.nvidia_vsr.size
            };
            MediaAction::NvidiaVsr {
                size,
                mode: options.nvidia_mode.unwrap_or(settings.nvidia_vsr.mode),
                model: options.nvidia_model.unwrap_or(settings.nvidia_vsr.model),
                quality: options
                    .nvidia_quality
                    .unwrap_or(settings.nvidia_vsr.quality),
            }
        }
        ([], None, false) => MediaAction::Original,
        _ => bail!("provide a clip start and end"),
    };
    let mut destinations = std::collections::HashSet::new();
    let mut jobs = Vec::new();
    for value in &options.input {
        let url = as_url(value)?;
        let title = url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .filter(|part| !part.is_empty())
            .unwrap_or(if url.scheme() == "magnet" {
                "torrent"
            } else {
                "download"
            });
        let mut path = match &options.output {
            Some(path) => std::path::absolute(path)?,
            None => ufd_core::destination_for(engine.store(), &url, title, &action)?,
        };
        if options.manifest && options.output.is_none() && action == MediaAction::Original {
            path.set_extension("mp4");
        }
        if !destinations.insert(path.clone()) {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            let extension = path.extension().and_then(|value| value.to_str());
            let mut replacement = format!("{name}-{}", jobs.len() + 1);
            if let Some(extension) = extension {
                replacement.push('.');
                replacement.push_str(extension);
            }
            path.set_file_name(replacement);
            ensure!(
                destinations.insert(path.clone()),
                "batch has duplicate output names"
            );
        }
        let mut request = DownloadRequest::new(url, path);
        request.performance = options
            .mode
            .map(Performance::from)
            .unwrap_or(settings.performance);
        request.security = options
            .safety
            .map(SecurityLevel::from)
            .unwrap_or(settings.security);
        request.media = action.clone();
        request.referring_page = options.source_page.clone();
        request.expected_sha256 = options.sha256.clone();
        request.mirrors = options.mirrors.clone();
        request.max_bytes = options.max_bytes;
        request.allow_private = options.allow_private;
        request.allow_peer_upload = options.allow_peer_upload;
        request.http3 = options.http3;
        request.bind_addresses = options.bind_addresses.clone();
        request.manifest = options.manifest;
        jobs.push(request);
    }
    let cancel = cancel_on_signal();
    let progress = reporter(print);
    let mut workers = JoinSet::new();
    for request in jobs {
        let engine = engine.clone();
        let cancel = cancel.clone();
        let progress = progress.clone();
        workers.spawn(async move { engine.download(request, cancel, progress).await });
    }
    let mut results = Vec::new();
    let mut status = 0;
    while let Some(job) = workers.join_next().await {
        match job
            .context("download task panicked")
            .and_then(|value| value)
        {
            Ok(job) => {
                if job.phase != Phase::Complete && status == 0 {
                    status = 2;
                }
                results.push(job);
            }
            Err(error) => {
                status = 1;
                eprintln!("UFD: {error:#}");
            }
        }
    }
    json(&results)?;
    Ok(status)
}

fn as_url(value: &str) -> Result<Url> {
    let path = Path::new(value);
    if path.is_file() {
        return Url::from_file_path(std::path::absolute(path)?)
            .map_err(|_| anyhow::anyhow!("invalid local file path"));
    }
    Url::parse(value).context("enter a complete URL or choose a local media or .torrent file")
}

fn cancel_on_signal() -> CancellationToken {
    let token = CancellationToken::new();
    let target = token.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            target.cancel();
        }
    });
    token
}

fn reporter(enabled: bool) -> ProgressHandler {
    let last = Mutex::new(Instant::now());
    Arc::new(move |event: Progress| {
        if !enabled {
            return;
        }
        if event.detail.is_empty() {
            let Ok(mut last) = last.lock() else {
                return;
            };
            if last.elapsed() < Duration::from_millis(750) {
                return;
            }
            *last = Instant::now();
        }
        let key = &event.id[..8];
        if let Some(total) = event.total {
            eprintln!(
                "[{key}] {:?} {} / {} bytes {}",
                event.phase, event.received, total, event.detail
            );
        } else {
            eprintln!(
                "[{key}] {:?} {} bytes {}",
                event.phase, event.received, event.detail
            );
        }
    })
}

fn json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
