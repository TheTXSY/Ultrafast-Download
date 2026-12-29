//! Private stdio interface for the C# desktop client. One engine and one access grant per session.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinSet};
use tokio_util::sync::CancellationToken;
use ufd_core::*;
use url::Url;

#[path = "focus.rs"]
mod focus;

struct Entry {
    path: PathBuf,
    request: Option<DownloadRequest>,
    token: Option<CancellationToken>,
    completed: bool,
}
struct Session {
    engine: Engine,
    jobs: Mutex<HashMap<String, Entry>>,
    shutdown: CancellationToken,
    bridge: tokio::sync::Mutex<Option<BrowserBridge>>,
    focus: Mutex<focus::FocusSession>,
    thumbnail: tokio::sync::Mutex<()>,
    preview: tokio::sync::Mutex<Option<(String, Arc<MediaPreview>)>>,
    job_preview: tokio::sync::Mutex<Option<(String, MediaPreview, Option<MediaPreview>)>>,
    audition: Mutex<Option<CancellationToken>>,
    media_install: Mutex<Option<(Option<u64>, CancellationToken)>>,
}

// Annotate only the private GUI response. Do not change the public CLI export,
// cached discovery data, download requests or persisted job identities.
fn material_page(page: Discovery) -> Result<Value> {
    let mut result = serde_json::to_value(&page)?;
    for (index, asset) in page.assets.iter().enumerate() {
        if let Some(key) = asset.refresh_key() {
            result["assets"][index]["refresh_key"] = Value::String(key);
        }
    }
    Ok(result)
}

fn send(packet: Value) {
    let mut output = std::io::stdout().lock();
    let _ = writeln!(output, "{packet}");
    let _ = output.flush();
}
fn arg<T: DeserializeOwned>(packet: &Value, name: &str) -> Result<T> {
    Ok(serde_json::from_value(
        packet.get(name).context("缺少操作参数")?.clone(),
    )?)
}
fn flag(packet: &Value, name: &str) -> bool {
    packet[name].as_bool().unwrap_or(false)
}
fn referring_page(p: &Value) -> Result<Option<Url>> {
    let Some(origin) = p["page"].as_str().filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let page = Url::parse(origin)?;
    Ok(matches!(page.scheme(), "http" | "https").then_some(page))
}
fn progress() -> ProgressHandler {
    let last = Mutex::new(None::<(Phase, Instant)>);
    Arc::new(move |p| {
        let now = Instant::now();
        let mut last = last.lock().unwrap();
        if last.is_some_and(|(phase, time)| {
            phase == p.phase && now.duration_since(time) < Duration::from_millis(80)
        }) {
            return;
        }
        *last = Some((p.phase, now));
        send(json!({"event":"progress","value":p}));
    })
}
fn is_active(phase: Phase) -> bool {
    matches!(
        phase,
        Phase::Queued | Phase::Downloading | Phase::Processing | Phase::Verifying | Phase::Scanning
    )
}
fn job_view(store: &Store, job: &JobRecord, restored: bool) -> Value {
    let phase = if restored && is_active(job.phase) {
        Phase::Paused
    } else {
        job.phase
    };
    let page = (job.received == 0 && matches!(phase, Phase::Failed | Phase::Paused))
        .then(|| {
            job.request
                .as_ref()
                .map(|r| r.source.clone())
                .or_else(|| Url::parse(&job.source_label).ok())
        })
        .flatten()
        .filter(|url| official_page_handoff(url).is_some());
    json!({"id":job.id,"path":store.expand_path(&job.destination), "phase":phase,
        "received":job.received,"total":job.total,"detail":job.detail,"webpage":page,
        "insights":job.insights, "elapsed_ms":job.elapsed_ms, "archive_inspection":job.archive_inspection})
}

pub async fn serve(store: Store) -> Result<()> {
    let (records, mut warnings) = store.jobs_with_warnings()?;
    let mut visible_jobs = Vec::new();
    for record in &records {
        match store.desktop_job_hidden(&record.id) {
            Ok(true) => continue,
            Ok(false) => (),
            Err(error) => warnings.push(format!("无法读取任务可见状态 {}: {error:#}", record.id)),
        }
        visible_jobs.push(job_view(&store, record, true));
    }
    let jobs = records
        .iter()
        .map(|r| {
            (
                r.id.clone(),
                Entry {
                    path: store.expand_path(&r.destination),
                    request: None,
                    token: None,
                    completed: r.phase == Phase::Complete,
                },
            )
        })
        .collect();
    let session = Arc::new(Session {
        engine: Engine::new(store.clone())?.with_inspection_worker(crate::inspection_worker()?),
        jobs: Mutex::new(jobs),
        shutdown: CancellationToken::new(),
        bridge: Default::default(),
        focus: Default::default(),
        thumbnail: Default::default(),
        preview: Default::default(),
        job_preview: Default::default(),
        audition: Default::default(),
        media_install: Default::default(),
    });
    // The client requests its snapshot first. A bounded reader keeps pipe I/O off Tokio workers.
    let (tx, mut rx) = mpsc::channel(16);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            let mut line = Vec::new();
            if !matches!((&mut input).take(1024*1024+1).read_until(b'\n', &mut line), Ok(n) if n > 0 && n <= 1024*1024)
                || tx.blocking_send(line).is_err()
            {
                break;
            }
        }
    });
    let mut running = JoinSet::new();
    while let Some(line) = rx.recv().await {
        while running.try_join_next().is_some() {}
        let Ok(p) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let id = p["id"].as_u64();
        if p["op"] == "init" {
            let settings = store.settings()?;
            let accepted = store.accepted();
            send(
                json!({"id":id,"value":{"accepted":accepted,"policy":settings.interface_language.usage_policy(),"version":POLICY_VERSION,
                "policyHash":policy_digest(), "policyChanged":!accepted && store.root().join("consent.json").is_file(),
                "settings":settings, "scannerSupport":scanner_support(), "mediaSupport":media_support(&store), "folder":store.output_directory()?, "root":store.root(), "warnings":warnings,
                "jobs":visible_jobs}}),
            );
            continue;
        }
        if running.len() >= 128 && p["op"] != "pause" && p["op"] != "cancel-media-install" {
            send(json!({"id":id, "error":"当前操作较多，请稍后再试。"}));
            continue;
        }
        let session = session.clone();
        running.spawn(async move {
            let mut reply = id;
            let result = session.handle(&p, &mut reply).await;
            if let Some(id) = reply {
                match result {
                    Ok(v) => send(json!({"id":id,"value":v})),
                    Err(e) => send(json!({"id":id,"error":format!("{e:#}")})),
                }
            }
        });
    }
    session.shutdown.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(4), async {
        while running.join_next().await.is_some() {}
    })
    .await;
    running.shutdown().await;
    Ok(())
}

impl Session {
    async fn handle(&self, p: &Value, reply: &mut Option<u64>) -> Result<Value> {
        let op = p["op"].as_str().context("missing operation")?;
        let store = self.engine.store();
        if op == "accept" {
            ensure!(
                p["policyHash"].as_str() == Some(policy_digest()),
                "使用政策已更新，请重新打开 UFD 后确认。"
            );
            store.accept(&arg::<String>(p, "version")?)?;
            return Ok(Value::Null);
        }
        if op == "language" && !store.accepted() {
            let settings = store.update_settings(|settings| {
                settings.patch_language = None;
                settings.interface_language = arg(p, "interface_language")?;
                Ok(())
            })?;
            return Ok(json!({"policy":settings.interface_language.usage_policy()}));
        }
        store.require_consent()?;
        let private = flag(p, "local");
        let access = ResumeAccess {
            allow_private: private,
            allow_peer_upload: flag(p, "peers"),
        };
        let get_url = || arg::<Url>(p, "url");
        match op {
            "program-update" => self
                .engine
                .components(
                    p["action"].as_str().unwrap_or("check"),
                    p["file"].as_str(),
                    p["digest"].as_str(),
                    &self.shutdown,
                    |done, total| {
                        send(json!({"event":"plugin-progress","value":{"done":done,"total":total}}))
                    },
                )
                .await,
            "web-plugins" => self
                .engine
                .web_plugins(
                    p["action"].as_str().unwrap_or("list"),
                    p["plugin"].as_str().unwrap_or(""),
                    p["revision"].as_u64(),
                    &self.shutdown,
                    |done, total| {
                        send(json!({"event":"plugin-progress","value":{"done":done,"total":total}}))
                    },
                )
                .await,
            "rendered-assets" => {
                let (page, indices) = discover_rendered_page_indexed(arg(p, "page")?)?;
                Ok(json!({"page":page,"indices":indices}))
            }
            "collection-check" => material_page(self.engine.check_collection(&get_url()?).await?),
            "inspect" => {
                let url = get_url()?;
                let found = self
                    .engine
                    .inspect_page(
                        &url,
                        private,
                        flag(p, "media"),
                        flag(p, "fresh") || flag(p, "media"),
                    )
                    .await?;
                Ok(
                    json!({"file":matches!(found, LinkResolution::File(_)), "page":material_page(found.into_discovery())?}),
                )
            }
            "crawl" | "dav" | "mirror" => {
                let url = get_url()?;
                let options = CrawlOptions {
                    depth: arg(p, "depth")?,
                    pages: arg(p, "pages")?,
                    allow_private: private,
                    ..Default::default()
                };
                if op == "mirror" {
                    return Ok(json!(
                        self.engine
                            .mirror(
                                &url,
                                &arg::<PathBuf>(p, "folder")?,
                                options,
                                self.shutdown.child_token(),
                                Arc::new(|_| {})
                            )
                            .await?
                    ));
                }
                if op == "dav" {
                    Ok(json!(Discovery {
                        title: "WebDAV".into(),
                        assets: self.engine.webdav(&url, private).await?,
                        note: None,
                    }))
                } else {
                    let found = self.engine.crawl(&url, options).await?;
                    Ok(json!({
                        "assets": found.assets,
                        "pages_searched": found.pages.len()
                    }))
                }
            }
            "settings" => {
                let custom = if let Some(code) = p["patch_language"].as_str() {
                    let packs = self
                        .engine
                        .web_plugins("rules", "", None, &self.shutdown, |_, _| {})
                        .await?;
                    let lang = packs["languages"]
                        .as_array()
                        .and_then(|values| values.iter().find(|l| l["locale"] == code))
                        .context("language pack missing or disabled")?;
                    Some((code.to_owned(), arg::<InterfaceLanguage>(lang, "fallback")?))
                } else {
                    None
                };
                let s = store.update_settings(|s| {
                    if let Some((locale, fallback)) = custom {
                        s.patch_language = Some(locale);
                        s.interface_language = fallback;
                    } else if p.get("interface_language").is_some() {
                        s.patch_language = None;
                        s.interface_language = arg(p, "interface_language")?;
                    }
                    if let Some(v) = p.get("performance") {
                        s.performance = serde_json::from_value(v.clone())?;
                    }
                    if let Some(v) = p.get("security") {
                        s.security = serde_json::from_value(v.clone())?;
                    }
                    if let Some(v) = p.get("route_history") {
                        s.route_history = serde_json::from_value(v.clone())?;
                    }
                    if p.get("dark_theme").is_some() {
                        s.dark_theme = flag(p, "dark_theme");
                    }
                    if p.get("reduced_motion").is_some() {
                        s.reduced_motion = flag(p, "reduced_motion");
                    }
                    if p.get("auto_site_support").is_some() {
                        s.auto_site_support = flag(p, "auto_site_support");
                    }
                    if let Some(options) = p.get("nvidia_vsr") {
                        let options: ufd_core::NvidiaSettings =
                            serde_json::from_value(options.clone())?;
                        let valid_size = match options.size {
                            ufd_core::NvidiaSize::Scale { factor } => (2..=4).contains(&factor),
                            ufd_core::NvidiaSize::Fit { width, height } => {
                                (2..=3840).contains(&width) && (2..=3840).contains(&height)
                            }
                        };
                        ensure!(valid_size, "RTX 目标尺寸不在支持的范围内");
                        s.nvidia_vsr = options;
                    }
                    if p.get("defender").is_some() {
                        s.defender_scan = flag(p, "defender");
                    }
                    if p.get("eset").is_some() {
                        s.eset_scan = flag(p, "eset");
                    }
                    if let Some(v) = p["folder"].as_str() {
                        let f = Path::new(v);
                        ensure!(f.is_absolute() && f.is_dir(), "请选择现有目录");
                        s.output_directory = Some(f.into());
                    }
                    Ok(())
                })?;
                if p.get("route_history").is_some() && !s.route_history {
                    store.clear_route_history()?;
                }
                Ok(
                    json!({"settings":s,"scannerSupport":scanner_support(),"folder":store.output_directory()?}),
                )
            }
            "components" => Ok(json!(components(store))),
            "media-support" => Ok(json!(media_support(store))),
            "install-media" => {
                let pack = match p.get("pack") {
                    Some(v) => serde_json::from_value(v.clone())?,
                    None => ufd_core::MediaPack::Resolver,
                };
                let run = p["run"].as_u64();
                let token = self.shutdown.child_token();
                {
                    let mut slot = self.media_install.lock().unwrap();
                    ensure!(slot.is_none(), "媒体支持正在安装");
                    *slot = Some((run, token.clone()));
                }
                let result = self
                    .engine
                    .install_media_pack_with_progress(pack, &token, &|label, done, total, step| {
                        send(json!({"event":"media-install","value":{
                            "run":run,"label":label,"done":done,"total":total,"step":step
                        }}))
                    })
                    .await;
                self.media_install.lock().unwrap().take();
                if result.is_err() && token.is_cancelled() {
                    anyhow::bail!("安装已取消");
                }
                result?;
                Ok(json!(media_support(store)))
            }
            "cancel-media-install" => {
                if let Some((run, token)) = self.media_install.lock().unwrap().as_ref()
                    && *run == p["run"].as_u64()
                {
                    token.cancel();
                }
                Ok(Value::Null)
            }
            "cache" => Ok(json!(if flag(p, "clear") {
                store.clear_cache()?
            } else {
                store.cache_bytes()?
            })),
            "power" => {
                if flag(p, "restore") {
                    request_power_restore(store)?
                } else {
                    request_power_lease(store, 120)?
                };
                Ok(Value::Null)
            }
            "pair" => {
                let mut bridge = self.bridge.lock().await;
                if flag(p, "stop") {
                    *bridge = None;
                    return Ok(Value::Null);
                }
                if bridge.is_none() {
                    let (tx, mut rx) = mpsc::channel(16);
                    *bridge =
                        Some(BrowserBridge::start_with_assets(store, BROWSER_PORT, tx).await?);
                    let engine = self.engine.clone();
                    let shutdown = self.shutdown.child_token();
                    tokio::spawn(async move {
                        while let Some(item) = rx.recv().await {
                            match item {
                                BrowserImport::Download(url) => {
                                    send(json!({"event":"quick-download","value":url}))
                                }
                                BrowserImport::Link(url) => {
                                    send(json!({"event":"link","value":url}))
                                }
                                BrowserImport::Page { url, discovery } => send(
                                    json!({"event":"discovery","value":{"url":url,"page":discovery}}),
                                ),
                                BrowserImport::VisualPage {
                                    url,
                                    discovery,
                                    visual,
                                } => send(
                                    json!({"event":"visual-page","value":{"url":url,"page":discovery,"visual":visual}}),
                                ),
                                BrowserImport::Snapshot { url, html } => {
                                    send(json!({"event":"snapshot-started","value":true}));
                                    let result = async {
                                        let folder = engine
                                            .store()
                                            .output_directory()?
                                            .join("网页快照")
                                            .join(format!(
                                                "{}-{}",
                                                safe_filename(url.host_str().unwrap_or("网页")),
                                                &uuid::Uuid::new_v4().simple().to_string()[..12]
                                            ));
                                        engine
                                            .mirror_rendered(
                                                url,
                                                html.into_bytes(),
                                                &folder,
                                                private,
                                                shutdown.child_token(),
                                                Arc::new(|_| {}),
                                            )
                                            .await
                                    }
                                    .await;
                                    match result {
                                        Ok(value) => {
                                            send(json!({"event":"snapshot-complete","value":value}))
                                        }
                                        Err(error) => send(
                                            json!({"event":"snapshot-error","value":format!("{error:#}")}),
                                        ),
                                    }
                                }
                            }
                        }
                    });
                }
                Ok(json!(bridge.as_ref().map(|b| &b.token)))
            }
            "zip-list" => {
                let asset: Asset = arg(p, "asset")?;
                tokio::time::timeout(
                    Duration::from_secs(25),
                    self.engine.zip_list(&asset, private, &self.shutdown),
                )
                .await?
            }
            "download" => {
                let asset: Asset = arg(p, "asset")?;
                ensure!(
                    official_page_handoff(&asset.url).is_none(),
                    "请先识别网页并选择素材"
                );
                let action: MediaAction = arg(p, "action")?;
                let mut engine = self.engine.clone();
                if matches!(action, MediaAction::Excerpt { .. }) {
                    ensure!(
                        asset.sha256.is_some()
                            && matches!(asset.kind, AssetKind::Image | AssetKind::File),
                        "请重新载入素材后选择内容"
                    );
                    engine =
                        engine.with_focus_document(self.focus.lock().unwrap().document.clone());
                }
                ensure!(
                    asset.url.scheme() == "file"
                        || !asset
                            .companion_audio
                            .as_ref()
                            .is_some_and(|u| u.scheme() == "file"),
                    "远程素材不能引用本地文件"
                );
                let mut manifest = asset.kind == AssetKind::Playlist;
                let (source, action, digest) = match (asset.companion_audio, action) {
                    (Some(audio), MediaAction::Original) => {
                        (asset.url, MediaAction::Merge { audio }, asset.sha256)
                    }
                    (
                        Some(audio),
                        MediaAction::Focus {
                            start,
                            end,
                            format: FocusFormat::Video,
                            ..
                        },
                    ) => (
                        asset.url,
                        MediaAction::Focus {
                            start,
                            end,
                            format: FocusFormat::Video,
                            companion: Some(audio),
                        },
                        asset.sha256,
                    ),
                    (
                        Some(audio),
                        action @ (MediaAction::Audio
                        | MediaAction::OriginalAudio
                        | MediaAction::Focus {
                            format: FocusFormat::Audio,
                            ..
                        }),
                    ) => {
                        manifest = false; // Infer the companion format from its own URL.
                        (audio, action, None)
                    }
                    (_, action) => (asset.url, action, asset.sha256),
                };
                let member = p["zipMember"].as_str();
                let mut dest = if member.is_some() {
                    ensure!(
                        asset.title == safe_filename(&asset.title) && !asset.title.is_empty(),
                        "文件名含有无效字符或过长"
                    );
                    store.output_directory()?.join(&asset.title)
                } else {
                    destination_for(store, &source, &asset.title, &action)?
                };
                if manifest && action == MediaAction::Original {
                    dest.set_extension("mp4");
                }
                if let Some(name) = p["basename"].as_str().filter(|s| !s.is_empty()) {
                    ensure!(
                        name == safe_filename(name) && name.chars().count() <= 110,
                        "文件名含有无效字符或过长"
                    );
                    let ext = dest.extension().and_then(|s| s.to_str()).unwrap_or("");
                    let label = if ext.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{name}.{ext}")
                    };
                    ensure!(safe_filename(&label) == label, "文件名含有无效字符或过长");
                    dest.set_file_name(label);
                }
                let smart = flag(p, "smart");
                if smart {
                    let folder = p["collection"]
                        .as_str()
                        .context("missing collection name")?;
                    if let Some(n) = p["ordinal"].as_u64() {
                        ensure!((1..=99999).contains(&n), "invalid collection number");
                        let name = format!(
                            "{n:03} - {}",
                            dest.file_name().unwrap_or_default().to_string_lossy()
                        );
                        ensure!(safe_filename(&name) == name, "文件名含有无效字符或过长");
                        dest.set_file_name(name);
                    }
                    dest = engine.collection_target(&dest, folder, &source)?;
                } else if let Some(folder) = p["collection"].as_str().filter(|s| !s.is_empty()) {
                    dest = store.collection_destination(&dest, folder)?;
                }
                let settings = store.settings()?;
                let mut req = DownloadRequest::new(source, dest.clone());
                if matches!(req.source.scheme(), "http" | "https") {
                    req.referring_page = referring_page(p)?.filter(|page| *page != req.source);
                }
                req.zip_member = member.map(str::to_owned);
                req.manifest = manifest;
                req.media = action;
                req.performance = settings.performance;
                req.security = settings.security;
                req.expected_sha256 = digest;
                req.allow_private = private;
                req.allow_peer_upload = access.allow_peer_upload;
                let token = self.shutdown.child_token();
                if smart && engine.collection_present(&req, &token).await? {
                    return Ok(json!({"skipped":true}));
                }
                let id = {
                    let mut jobs = self.jobs.lock().unwrap();
                    let mut next = None;
                    for n in 1..=999 {
                        if n > 1 {
                            ensure!(!smart, "合集存在同名项目，请检查目录或启用编号。");
                            let stem = dest.file_stem().unwrap_or_default().to_string_lossy();
                            let ext = dest
                                .extension()
                                .map(|s| format!(".{}", s.to_string_lossy()))
                                .unwrap_or_default();
                            req.destination = dest.with_file_name(format!(
                                "{} ({n}){ext}",
                                stem.chars()
                                    .take(150usize.saturating_sub(ext.chars().count() + 8))
                                    .collect::<String>()
                            ));
                        }
                        let id = self.engine.id(&req)?;
                        let hidden = store.desktop_job_hidden(&id)?;
                        if let Some(e) = jobs.get(&id) {
                            ensure!(
                                e.token.is_none() && (!e.completed || hidden),
                                "这个任务已在列表里"
                            );
                        } else if jobs
                            .values()
                            .any(|e| same_output(&e.path, &req.destination))
                        {
                            continue;
                        }
                        if hidden {
                            store.set_desktop_job_hidden(&id, false)?;
                        }
                        jobs.insert(
                            id.clone(),
                            Entry {
                                path: req.destination.clone(),
                                request: Some(req.clone()),
                                token: Some(token.clone()),
                                completed: false,
                            },
                        );
                        next = Some(id);
                        break;
                    }
                    next.context("此目录内同名任务过多")?
                };
                send(
                    json!({"event":"job","value":{"id":id,"path":req.destination,"phase":"queued","received":0,"total":asset.bytes}}),
                );
                send(json!({"id":reply.take(), "value":{"queued":id}}));
                let result = engine.download(req, token, progress()).await;
                self.finish(&id, result)
            }
            "resume" => {
                let id: String = arg(p, "task")?;
                let token = self.shutdown.child_token();
                let req = {
                    let mut jobs = self.jobs.lock().unwrap();
                    let e = jobs.get_mut(&id).context("找不到任务")?;
                    ensure!(e.token.is_none() && !e.completed, "任务已完成或正在运行");
                    ensure!(!store.desktop_job_hidden(&id)?, "请重新添加已移除的任务");
                    e.token = Some(token.clone());
                    e.request.clone()
                };
                send(json!({"id":reply.take(), "value":{"queued":id}}));
                let result = if let Some(mut req) = req {
                    req.allow_private = private;
                    req.allow_peer_upload = access.allow_peer_upload;
                    match store.settings() {
                        Ok(s) => {
                            req.security = req.security.max(s.security);
                            self.engine.download(req, token, progress()).await
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    self.engine
                        .resume_with_access(&id, None, access, token, progress())
                        .await
                };
                self.finish(&id, result)
            }
            "remove-job" => {
                let id: String = arg(p, "task")?;
                let jobs = self.jobs.lock().unwrap();
                let job = jobs.get(&id).context("找不到任务")?;
                ensure!(job.token.is_none(), "请等任务暂停后再从列表移除");
                store.set_desktop_job_hidden(&id, true)?;
                send(json!({"event":"job-removed","value":id}));
                Ok(Value::Null)
            }
            "pause" => {
                let id: String = arg(p, "task")?;
                if let Some(t) = self
                    .jobs
                    .lock()
                    .unwrap()
                    .get(&id)
                    .and_then(|e| e.token.as_ref())
                {
                    t.cancel();
                }
                Ok(Value::Null)
            }
            "verify-open" => {
                let id: String = arg(p, "task")?;
                ensure!(!store.desktop_job_hidden(&id)?, "任务已从列表移除");
                Ok(json!(self.engine.verify_open(&id, &self.shutdown).await?))
            }
            op if op.starts_with("focus-") => self.focus_request(p, op, private).await,
            "thumbnail" => {
                // Never replace an active editor or let decorative work fill the job queue.
                let _slot = self.thumbnail.try_lock().context("preview busy")?;
                let asset: Asset = arg(p, "asset")?;
                ensure!(asset.kind == AssetKind::Image, "image required");
                let page = referring_page(p)?;
                let token = self.shutdown.child_token();
                let _guard = token.clone().drop_guard();
                let result = tokio::time::timeout(
                    Duration::from_secs(10),
                    self.engine
                        .asset_sample(&asset, page.as_ref(), private, &token),
                )
                .await??;
                match result {
                    AssetSample::Picture(data) => Ok(json!({"image":STANDARD.encode(data)})),
                    AssetSample::Text(..) => bail!("image required"),
                }
            }
            "live-source" => {
                let id: String = arg(p, "task")?;
                let request = {
                    let jobs = self.jobs.lock().unwrap();
                    let entry = jobs.get(&id).context("找不到任务")?;
                    ensure!(
                        entry.token.is_some(),
                        "实时预览已结束，请在任务列表重新打开。"
                    );
                    entry.request.clone()
                };
                // Tasks restored after a restart resume from the persisted request.
                let req = match request {
                    Some(req) => req,
                    None => store.job(&id)?.request.context("找不到任务")?,
                };
                ensure!(
                    req.media == MediaAction::Original
                        && req.zip_member.is_none()
                        && req.expected_sha256.is_none()
                        && matches!(req.source.scheme(), "http" | "https"),
                    "实时预览已结束，请在任务列表重新打开。"
                );
                Ok(json!({"url":req.source, "page":req.referring_page}))
            }
            "preview-job" => {
                let id: String = arg(p, "task")?;
                let start: f64 = arg(p, "start")?;
                ensure!(start.is_finite() && start >= 0.0, "预览时间无效");
                let settings = store.settings()?;
                let policy = ScanPolicy::for_level(settings.security, &settings);
                let mut slot = self.job_preview.lock().await;
                if slot
                    .as_ref()
                    .is_none_or(|(key, preview, _)| *key != id || preview.scan_policy != policy)
                {
                    *slot = None;
                    let (preview, original) =
                        self.engine.preview_download(&id, &self.shutdown).await?;
                    *slot = Some((id, preview, original));
                }
                let (_, preview, original) = slot.as_ref().unwrap();
                let duration = original.as_ref().map_or(preview.duration, |source| {
                    source.duration.min(preview.duration)
                });
                let position = start.min((duration - 0.05).max(0.0));
                let (frame, original) = tokio::try_join!(preview.frame(position), async {
                    match original {
                        Some(source) => Ok(Some(STANDARD.encode(source.frame(position).await?))),
                        None => Ok(None),
                    }
                })?;
                Ok(
                    json!({"duration":duration, "position":position, "frame":STANDARD.encode(frame), "original":original}),
                )
            }
            "release-job-preview" => {
                *self.job_preview.lock().await = None;
                Ok(Value::Null)
            }
            "preview" | "audition" => {
                if op == "audition" && flag(p, "stop") {
                    if let Some(t) = self.audition.lock().unwrap().take() {
                        t.cancel()
                    }
                    return Ok(Value::Null);
                }
                let asset: Asset = arg(p, "asset")?;
                let start: f64 = arg(p, "start")?;
                let opening = op == "preview" && flag(p, "opening");
                ensure!(start.is_finite() && start >= 0.0, "预览时间无效");
                let mut slot = self.preview.lock().await;
                let settings = store.settings()?;
                let policy = ScanPolicy::for_level(settings.security, &settings);
                let key = serde_json::to_string(&(&asset, private, opening))?;
                if slot
                    .as_ref()
                    .is_none_or(|(k, p)| k != &key || p.scan_policy != policy)
                {
                    *slot = None;
                    let cancel = self.shutdown.child_token();
                    let preview = if opening {
                        self.engine.preview_opening(&asset, private, cancel).await?
                    } else {
                        self.engine.preview(&asset, private, cancel).await?
                    };
                    *slot = Some((key, Arc::new(preview)));
                }
                let preview = slot.as_ref().unwrap().1.clone();
                drop(slot);
                if op == "audition" {
                    let t = self.shutdown.child_token();
                    if let Some(old) = self.audition.lock().unwrap().replace(t.clone()) {
                        old.cancel();
                    }
                    preview.audition(start, arg(p, "end")?, &t).await?;
                    return Ok(Value::Null);
                }
                let frame = if asset.kind == AssetKind::Audio {
                    None
                } else {
                    let time = start.min((preview.duration - 0.05).max(0.0));
                    Some(STANDARD.encode(preview.frame(time).await?))
                };
                Ok(json!({"duration":preview.duration,"frame":frame,"partial":preview.partial}))
            }
            "release_preview" => {
                if let Some(t) = self.audition.lock().unwrap().take() {
                    t.cancel();
                }
                *self.preview.lock().await = None;
                Ok(Value::Null)
            }
            _ => bail!("未知桌面操作"),
        }
    }
    fn finish(&self, id: &str, result: Result<JobRecord>) -> Result<Value> {
        // Deliver the terminal event before a concurrent remove can hide the row.
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(job) = jobs.get_mut(id) {
            job.token = None;
            job.completed = result.as_ref().is_ok_and(|r| r.phase == Phase::Complete);
        }
        match result {
            Ok(record) => {
                send(json!({"event":"job","value":job_view(self.engine.store(),&record,false)}))
            }
            Err(e) => {
                send(json!({"event":"failed","value":{"id":id,"detail":format!("{e:#}")}}));
                return Err(e);
            }
        }
        Ok(Value::Null)
    }
}
fn same_output(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}
