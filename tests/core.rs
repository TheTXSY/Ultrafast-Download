use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use ufd_core::{
    AssetKind, BrowserBridge, BrowserImport, CrawlOptions, DownloadRequest, Engine, LinkResolution,
    Performance, Phase, SecurityLevel, Store,
};
use url::Url;

const MIB: usize = 1024 * 1024;

struct Fixture {
    base: Url,
    bytes: Arc<Vec<u8>>,
    ranges: Arc<AtomicU64>,
    blocked_pages: Arc<AtomicU64>,
    server: JoinHandle<()>,
}

impl Fixture {
    async fn start() -> Result<Self> {
        let server = TcpListener::bind("127.0.0.1:0").await?;
        let base = Url::parse(&format!("http://{}/", server.local_addr()?))?;
        let bytes: Arc<Vec<u8>> = Arc::new(
            (0..16 * MIB + 137)
                .map(|index| (index.wrapping_mul(67).wrapping_add(index >> 15) % 251) as u8)
                .collect(),
        );
        let ranges = Arc::new(AtomicU64::new(0));
        let blocked_pages = Arc::new(AtomicU64::new(0));
        let (data, requests) = (bytes.clone(), ranges.clone());
        let blocked = blocked_pages.clone();
        let server = tokio::spawn(async move {
            while let Ok((socket, _)) = server.accept().await {
                let (data, requests) = (data.clone(), requests.clone());
                let blocked = blocked.clone();
                tokio::spawn(async move {
                    let _ = serve(socket, &data, &requests, &blocked).await;
                });
            }
        });
        Ok(Self {
            base,
            bytes,
            ranges,
            blocked_pages,
            server,
        })
    }

    fn url(&self, path: &str) -> Url {
        self.base.join(path).unwrap()
    }

    fn checksum(&self) -> String {
        hex::encode(Sha256::digest(&*self.bytes))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn serve(
    mut socket: TcpStream,
    data: &[u8],
    ranges: &AtomicU64,
    blocked_pages: &AtomicU64,
) -> Result<()> {
    let mut request = Vec::new();
    let mut buffer = [0; 4096];
    while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let count = socket.read(&mut buffer).await?;
        if count == 0 || request.len() >= 16384 {
            return Ok(());
        }
        request.extend_from_slice(&buffer[..count]);
    }
    let request = String::from_utf8(request)?;
    let mut first = request
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace();
    let method = first.next().unwrap_or_default();
    let target = first.next().unwrap_or_default();
    let route = target.split('?').next().unwrap_or_default();
    let html = "<title>Media library</title><h1>Media library</h1><p>Presentation material</p><a href='part.html'>Second page</a><a href='private.html'>Hidden</a><video src='/intro.mp4'></video>";
    let child = "<title>Second page</title><p>Audio files</p><audio src='/clip.wav'></audio>";
    let dav = "<d:multistatus xmlns:d='DAV:'><d:response><d:href>/dav/</d:href><d:resourcetype><d:collection/></d:resourcetype></d:response><d:response><d:href>/clip.wav</d:href><d:propstat><d:prop><d:displayname>clip.wav</d:displayname><d:getcontentlength>9</d:getcontentlength></d:prop></d:propstat></d:response></d:multistatus>";
    match (method, route) {
        (_, "/presentation") => {
            use std::io::Write;
            let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gzip.write_all(
                br#"<title>Class materials</title><base href='/assets/'>
                <img src='data:image/gif;base64,AA' data-src='cover.webp'>
                <video><source src='movie.m3u8'></video>
                <script type='application/ld+json'>
                    {"@graph":[{"@type":"AudioObject","contentUrl":"track.ogg"}]}
                </script>
                <a href='/plain.txt' download='notes.txt'>Notes</a>"#,
            )?;
            return response(
                &mut socket,
                "200 OK",
                "Text/HTML; charset=utf-8",
                &gzip.finish()?,
                "Content-Encoding: gzip\r\n",
            )
            .await;
        }
        (_, "/media") => {
            return response(
                &mut socket,
                "200 OK",
                "audio/mpeg",
                b"ID3 demo audio content",
                "Content-Disposition: inline; filename=theme\r\n",
            )
            .await;
        }
        (_, "/index.html") => {
            return response(&mut socket, "200 OK", "text/html", html.as_bytes(), "").await;
        }
        (_, "/part.html") => {
            return response(&mut socket, "200 OK", "text/html", child.as_bytes(), "").await;
        }
        (_, "/robots.txt") => {
            return response(
                &mut socket,
                "200 OK",
                "text/plain",
                b"User-agent: *\nDisallow: /private*\n",
                "",
            )
            .await;
        }
        ("PROPFIND", "/dav/") => {
            return response(
                &mut socket,
                "207 Multi-Status",
                "application/xml",
                dav.as_bytes(),
                "",
            )
            .await;
        }
        (_, "/redirect.html") => {
            return response(
                &mut socket,
                "302 Found",
                "text/html",
                b"",
                "Location: /private.html\r\n",
            )
            .await;
        }
        (_, "/private.html") => {
            blocked_pages.fetch_add(1, Ordering::Relaxed);
            return response(
                &mut socket,
                "200 OK",
                "text/html",
                b"<title>Private fixture</title>",
                "",
            )
            .await;
        }
        (_, "/dated" | "/dated-changed") => {
            let fields = |name: &str| {
                request
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.trim())
            };
            let stamp = "Sun, 23 Jun 2024 20:18:07 GMT";
            let (body, range, modified): (&[u8], _, _) = match fields("range") {
                Some("bytes=0-0") => (b"a", "0-0/3", stamp),
                Some("bytes=0-2") if fields("if-range") == Some(stamp) => (
                    b"abc",
                    "0-2/3",
                    if route == "/dated-changed" {
                        "Sun, 23 Jun 2024 20:19:07 GMT"
                    } else {
                        stamp
                    },
                ),
                _ => return response(&mut socket, "400 Bad Request", "text/plain", b"", "").await,
            };
            let headers = format!(
                "Content-Range: Bytes {range}\r\nContent-Encoding: IDENTITY\r\nDate: Sun, 23 Jun 2024 22:18:07 GMT\r\nLast-Modified: {modified}\r\n"
            );
            return response(
                &mut socket,
                "206 Partial Content",
                "application/octet-stream",
                body,
                &headers,
            )
            .await;
        }
        (_, "/no-validator" | "/incomplete-range") => {
            let range = request.lines().find_map(|line| {
                let (header, value) = line.split_once(':')?;
                header.eq_ignore_ascii_case("range").then(|| value.trim())
            });
            let (status, body, headers): (_, &[u8], _) = match range {
                Some("bytes=0-0") => (
                    "206 Partial Content",
                    b"a",
                    "Content-Range: bytes 0-0/3\r\n",
                ),
                Some("bytes=0-") if route == "/no-validator" => (
                    "206 Partial Content",
                    b"abc",
                    "Content-Range: bytes 0-2/3\r\n",
                ),
                Some("bytes=0-") => (
                    "206 Partial Content",
                    b"ab",
                    "Content-Range: bytes 0-1/3\r\n",
                ),
                _ => ("400 Bad Request", b"", ""),
            };
            return response(
                &mut socket,
                status,
                "application/octet-stream",
                body,
                headers,
            )
            .await;
        }
        (_, "/fake.pdf") => {
            return response(
                &mut socket,
                "200 OK",
                "application/pdf",
                b"MZ this file contains executable magic",
                "",
            )
            .await;
        }
        (_, "/clip.wav" | "/intro.mp4") => {
            return response(
                &mut socket,
                "200 OK",
                "application/octet-stream",
                b"test data",
                "",
            )
            .await;
        }
        (_, "/zero.bin") => {
            return response(&mut socket, "200 OK", "application/octet-stream", &[], "").await;
        }
        (_, "/plain.txt") => {
            return response(&mut socket, "200 OK", "text/plain", b"offline data", "").await;
        }
        (_, "/norange.bin") => {
            return response(&mut socket, "200 OK", "application/octet-stream", data, "").await;
        }
        (_, "/ranged.bin" | "/mirror.bin" | "/changed.bin") => (),
        _ => return response(&mut socket, "404 Not Found", "text/plain", b"missing", "").await,
    }
    let requested = request
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("range"))
        .map(|(_, value)| value.trim());
    if let Some((start, end)) = requested
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|value| value.split_once('-'))
    {
        let (start, end) = (start.parse::<usize>()?, end.parse::<usize>()?);
        let range = format!("Content-Range: bytes {start}-{end}/{}\r\n", data.len());
        let tag = if route == "/mirror.bin" {
            "mirror"
        } else if route == "/changed.bin" && end > 0 {
            "changed"
        } else {
            "stable"
        };
        let payload = &data[start..=end];
        if end > 0 {
            ranges.fetch_add(payload.len() as u64, Ordering::Relaxed);
        }
        let header = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n{range}ETag: \"{tag}\"\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        socket.write_all(header.as_bytes()).await?;
        for slice in payload.chunks(64 * 1024) {
            socket.write_all(slice).await?;
            if end > 0 {
                tokio::time::sleep(Duration::from_millis(3)).await;
            }
        }
        return Ok(());
    }
    response(&mut socket, "200 OK", "application/octet-stream", data, "").await
}

async fn response(
    socket: &mut TcpStream,
    status: &str,
    content: &str,
    body: &[u8],
    extra: &str,
) -> Result<()> {
    socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {content}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n", body.len()).as_bytes()).await?;
    socket.write_all(body).await?;
    Ok(())
}

fn no_progress() -> ufd_core::ProgressHandler {
    Arc::new(|_| ())
}

fn engine(path: &Path) -> Result<Engine> {
    let store = Store::open(path.join("UFD Files"))?;
    store.accept(ufd_core::POLICY_VERSION)?;
    Engine::new(store)
}

#[tokio::test]
async fn bilibili_playback_page_is_routed_before_any_transfer() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let url = Url::parse("https://www.bilibili.com/video/BV13YpH66ELf/")?;

    let target = directory.path().join("download");
    let request = DownloadRequest::new(url, target.clone());
    let error = engine
        .download(request, CancellationToken::new(), no_progress())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("指向网页"));
    assert!(engine.store().jobs()?.is_empty());
    assert!(!target.exists());

    for link in [
        "https://www.bilibili.com/video/creator-export.mp4?signature=sample",
        "https://cdn.example.net/creator-export.m3u8",
        "https://www.bilibili.com.example.net/video/anything/",
    ] {
        assert!(ufd_core::official_page_handoff(&Url::parse(link)?).is_none());
    }
    assert!(ufd_core::official_page_handoff(&Url::parse("https://b23.tv/example")?).is_some());
    Ok(())
}

#[tokio::test]
async fn cancelling_a_manifest_closes_every_pending_segment() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = Url::parse(&format!("http://{}/vod.m3u8", listener.local_addr()?))?;
    let (started, mut ready) = tokio::sync::mpsc::channel(4);
    let server = tokio::spawn(async move {
        let mut handlers = tokio::task::JoinSet::new();
        for _ in 0..5 {
            let (mut socket, _) = listener.accept().await?;
            let started = started.clone();
            handlers.spawn(async move {
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    headers.push(socket.read_u8().await?);
                }
                if headers.starts_with(b"GET /vod.m3u8 ") {
                    return response(
                        &mut socket,
                        "200 OK",
                        "application/vnd.apple.mpegurl",
                        b"#EXTM3U\na\nb\nc\nd\ne\n#EXT-X-ENDLIST\n",
                        "",
                    )
                    .await;
                }
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n",
                    )
                    .await?;
                started.send(()).await?;
                let mut byte = [0u8; 1];
                assert!(matches!(socket.read(&mut byte).await, Ok(0) | Err(_)));
                Ok(())
            });
        }
        while let Some(finished) = handlers.join_next().await {
            finished??;
        }
        Ok::<_, anyhow::Error>(())
    });
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let output = directory.path().join("cancelled.mp4");
    let mut request = DownloadRequest::new(base, output.clone());
    request.allow_private = true;
    let token = CancellationToken::new();
    let worker_token = token.clone();
    let job =
        tokio::spawn(async move { engine.download(request, worker_token, no_progress()).await });
    let timeout = Duration::from_secs(5);
    for _ in 0..4 {
        tokio::time::timeout(timeout, ready.recv())
            .await?
            .context("worker closed early")?;
    }
    token.cancel();
    assert_eq!(
        tokio::time::timeout(timeout, job).await???.phase,
        Phase::Paused
    );
    tokio::time::timeout(timeout, server).await???;
    assert!(!output.exists());
    Ok(())
}

#[tokio::test]
async fn media_ranges_validate_dates_and_require_whole_files_without_a_validator() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    for (route, complete) in [
        ("no-validator", true),
        ("incomplete-range", false),
        ("dated", true),
        ("dated-changed", false),
    ] {
        let output = directory.path().join(route);
        let mut request = DownloadRequest::new(fixture.url(route), output.clone());
        request.allow_private = true;
        let result = engine
            .download(request, CancellationToken::new(), no_progress())
            .await;
        assert_eq!(result.is_ok(), complete);
        assert_eq!(output.exists(), complete);
        if complete {
            assert_eq!(std::fs::read(output)?, b"abc");
        }
    }
    Ok(())
}

#[test]
fn distribution_notices_and_policy_version_match() {
    assert_eq!(
        include_str!("../LICENSE"),
        include_str!("../skills/ufd/LICENSE")
    );
    assert_eq!(
        ufd_core::POLICY.lines().next().unwrap(),
        format!("# UFD 使用政策 v{}", ufd_core::POLICY_VERSION)
    );
    use ufd_core::InterfaceLanguage::{Chinese, English, French};
    for language in [Chinese, English, French] {
        let text = language.usage_policy();
        let summary = language.policy_summary();
        assert!(text.starts_with(summary));
        assert!(
            summary
                .lines()
                .next()
                .unwrap()
                .ends_with(&format!(" v{}", ufd_core::POLICY_VERSION))
        );
        assert_eq!(
            summary
                .lines()
                .filter(|line| line.starts_with("**"))
                .count(),
            5
        );
        assert!(!summary.contains("### "));
        let headings: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with("### "))
            .collect();
        assert_eq!(headings.len(), 15);
        for (index, line) in headings.iter().enumerate() {
            assert!(line.starts_with(&format!("### {:02}. ", index + 1)));
        }
    }
}

#[test]
fn policy_receipt_is_bound_to_the_current_texts_in_all_languages() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(root.path())?;
    let path = root.path().join("consent.json");
    store.accept(ufd_core::POLICY_VERSION)?;
    let receipt: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(receipt["sha256"], ufd_core::policy_digest());
    assert!(receipt["accepted_at"].as_u64().unwrap() > 0);
    store.update_settings(|settings| {
        settings.interface_language = ufd_core::InterfaceLanguage::French;
        Ok(())
    })?;
    assert!(store.accepted());
    for (field, value) in [
        ("version", serde_json::json!("3")),
        ("sha256", serde_json::json!("0".repeat(64))),
        ("accepted_at", serde_json::json!(0)),
    ] {
        let mut invalid = receipt.clone();
        invalid[field] = value;
        let bytes = serde_json::to_vec(&invalid)?;
        std::fs::write(&path, &bytes)?;
        assert!(store.require_consent().is_err());
        assert!(store.accept("3").is_err());
        assert_eq!(std::fs::read(&path)?, bytes);
    }
    Ok(())
}

#[tokio::test]
async fn whole_download_policy_and_scope() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let store = Store::open(directory.path().join("portable"))?;
    let engine = Engine::new(store.clone())?;
    let output = directory.path().join("data.txt");
    let mut request = DownloadRequest::new(fixture.url("plain.txt"), output.clone());
    assert!(
        engine
            .download(request.clone(), CancellationToken::new(), no_progress())
            .await
            .is_err()
    );
    assert!(!output.exists());
    assert!(store.accept("0").is_err());
    assert!(store.accept("1").is_err());
    assert!(store.accept("2").is_err());
    assert!(store.accept("3").is_err());
    assert!(!store.accepted());
    store.accept(ufd_core::POLICY_VERSION)?;
    assert!(
        engine
            .download(request.clone(), CancellationToken::new(), no_progress())
            .await
            .is_err()
    );
    request.allow_private = true;
    let finished = engine
        .download(request, CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(finished.phase, Phase::Complete);
    assert_eq!(std::fs::read(&output)?, b"offline data");
    #[cfg(windows)]
    {
        let mut ads = output.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        assert!(std::fs::read_to_string(ads)?.contains("ZoneId=3"));
    }
    Ok(())
}

#[tokio::test]
async fn ranges_recover_after_pause_and_verify_mirrors() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let first = engine(directory.path())?;
    let file = directory.path().join("result.bin");
    let mut request = DownloadRequest::new(fixture.url("ranged.bin"), file.clone());
    request.allow_private = true;
    request.performance = Performance::Lite;
    request.mirrors = vec![fixture.url("mirror.bin")];
    request.expected_sha256 = Some(fixture.checksum());
    let id = first.id(&request)?;
    let token = CancellationToken::new();
    let to_cancel = token.clone();
    let progress = Arc::new(move |event: ufd_core::Progress| {
        if event.phase == Phase::Downloading && event.received >= 5 * MIB as u64 {
            to_cancel.cancel();
        }
    });
    let paused = first.download(request, token, progress).await?;
    assert_eq!(paused.phase, Phase::Paused);
    assert!(!paused.request.as_ref().unwrap().allow_private);
    assert!(!file.exists());
    let checkpoint = first
        .store()
        .root()
        .join("staging")
        .join(&id)
        .join("source.checkpoint.json");
    let mut state: serde_json::Value = serde_json::from_slice(&std::fs::read(&checkpoint)?)?;
    let block_size = state["block_size"].as_u64().context("block size")?;
    let mut legacy = serde_json::Map::new();
    for (start, range) in state["ranges"].as_object().context("verified ranges")? {
        let start: u64 = start.parse()?;
        if start.is_multiple_of(block_size) && range["end"] == start + block_size - 1 {
            legacy.insert((start / block_size).to_string(), range["sha256"].clone());
        }
    }
    assert!(legacy.len() >= 2);
    state["blocks"] = legacy.into();
    state.as_object_mut().unwrap().remove("ranges");
    std::fs::write(&checkpoint, serde_json::to_vec(&state)?)?;
    drop(first);
    let second = engine(directory.path())?;
    fixture.ranges.store(0, Ordering::Relaxed);
    assert!(
        second
            .resume(&id, None, CancellationToken::new(), no_progress())
            .await
            .is_err()
    );
    assert_eq!(second.store().job(&id)?.phase, Phase::Paused);
    let result = second
        .resume_with_access(
            &id,
            None,
            ufd_core::ResumeAccess {
                allow_private: true,
                allow_peer_upload: false,
            },
            CancellationToken::new(),
            no_progress(),
        )
        .await?;
    assert_eq!(result.phase, Phase::Complete);
    assert_eq!(std::fs::read(&file)?.as_slice(), fixture.bytes.as_slice());
    assert!(fixture.ranges.load(Ordering::Relaxed) < fixture.bytes.len() as u64);
    assert!(!checkpoint.exists());
    Ok(())
}

#[tokio::test]
async fn safety_holds_enhanced_and_quarantines_disguised_executable() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let file = directory.path().join("sample.txt");
    let mut request = DownloadRequest::new(fixture.url("plain.txt"), file.clone());
    request.security = SecurityLevel::Enhanced;
    request.allow_private = true;
    let held = engine
        .download(request, CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(held.phase, Phase::AwaitingScan);
    assert!(!file.exists());
    let disguise = directory.path().join("fake.pdf");
    let mut request = DownloadRequest::new(fixture.url("fake.pdf"), disguise.clone());
    request.allow_private = true;
    let stopped = engine
        .download(request, CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(stopped.phase, Phase::Quarantined);
    assert!(!disguise.exists());
    assert!(
        engine
            .store()
            .root()
            .join("quarantine")
            .join(format!("{}.blocked", stopped.id))
            .is_file()
    );
    Ok(())
}

const LECTURE: &[u8] = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";

fn lecture_request(dir: &Path) -> Result<DownloadRequest> {
    let source = dir.join("lecture.wav");
    std::fs::write(&source, LECTURE)?;
    Ok(DownloadRequest::new(
        Url::from_file_path(source).unwrap(),
        dir.join("saved.wav"),
    ))
}

#[tokio::test]
async fn failed_worker_is_retryable_and_open_rechecks_the_same_bytes() -> Result<()> {
    let d = tempfile::tempdir()?;
    let request = lecture_request(d.path())?;
    let output = request.destination.clone();
    let failed = engine(d.path())?.with_inspection_worker(d.path().join("missing-worker"));
    let held = failed
        .download(request.clone(), CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(held.phase, Phase::AwaitingScan);
    assert!(!output.exists());
    assert!(
        failed
            .verify_open(&held.id, &CancellationToken::new())
            .await
            .is_err()
    );
    let engine = engine(d.path())?.with_inspection_worker(env!("CARGO_BIN_EXE_ufd-inspect").into());
    let done = engine
        .download(request, CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(done.phase, Phase::Complete, "{}", done.detail);
    let cancel = CancellationToken::new();
    assert_eq!(
        std::fs::canonicalize(engine.verify_open(&done.id, &cancel).await?)?,
        std::fs::canonicalize(&output)?
    );
    let mut changed = LECTURE.to_vec();
    *changed.last_mut().unwrap() = 8;
    std::fs::write(&output, &changed)?;
    let err = engine.verify_open(&done.id, &cancel).await.unwrap_err();
    assert!(err.to_string().contains("文件已变化"), "{err:#}");
    assert_eq!(std::fs::read(&output)?, changed);
    assert_eq!(engine.store().job(&done.id)?.sha256, done.sha256);
    std::fs::write(&output, LECTURE)?;
    let mut settings = engine.store().settings()?;
    settings.security = SecurityLevel::Enhanced;
    engine.store().save_settings(&settings)?;
    assert!(engine.verify_open(&done.id, &cancel).await.is_err());
    Ok(())
}

#[tokio::test]
async fn raising_security_during_inspection_survives_a_restart() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut request = lecture_request(d.path())?;
    let first = engine(d.path())?;
    let store = first.store().clone();
    let held = first
        .download(
            request.clone(),
            CancellationToken::new(),
            Arc::new(move |p| {
                if p.phase == Phase::Scanning {
                    let mut settings = store.settings().unwrap();
                    settings.security = SecurityLevel::Enhanced;
                    store.save_settings(&settings).unwrap();
                }
            }),
        )
        .await?;
    assert_eq!(held.phase, Phase::AwaitingScan);
    assert_eq!(held.scan_policy.unwrap().security, SecurityLevel::Enhanced);
    assert!(!request.destination.exists());
    drop(first);
    let next = engine(d.path())?;
    let get = |r| next.download(r, CancellationToken::new(), no_progress());
    // A new request cannot relax the saved level either.
    let mut other = request.clone();
    other.destination = d.path().join("second.wav");
    assert_eq!(get(other).await?.phase, Phase::AwaitingScan);
    let mut settings = next.store().settings()?;
    settings.security = SecurityLevel::Standard;
    next.store().save_settings(&settings)?;
    request.security = SecurityLevel::Standard;
    assert_eq!(get(request.clone()).await?.phase, Phase::AwaitingScan);
    assert!(!request.destination.exists());
    Ok(())
}

#[tokio::test]
async fn trusted_checksum_outweighs_stale_staging_and_release_metadata() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut request = lecture_request(d.path())?;
    request.expected_sha256 = Some(hex::encode_upper(Sha256::digest(LECTURE)));
    let engine = engine(d.path())?;
    let failed = engine
        .clone()
        .with_inspection_worker(d.path().join("missing-worker"));
    let held = failed
        .download(request.clone(), CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(held.phase, Phase::AwaitingScan);
    let staged = engine.store().root().join("staging").join(&held.id);
    let mut changed = LECTURE.to_vec();
    *changed.last_mut().unwrap() = 4;
    let stale = hex::encode(Sha256::digest(&changed));
    let metadata = staged.join("verified.json");
    let mut cache: serde_json::Value = serde_json::from_slice(&std::fs::read(&metadata)?)?;
    cache["sha256"] = stale.clone().into();
    std::fs::write(&metadata, serde_json::to_vec(&cache)?)?;
    std::fs::write(staged.join("source.part"), &changed)?;
    let get = || engine.download(request.clone(), CancellationToken::new(), no_progress());
    let done = get().await?;
    assert_eq!(done.phase, Phase::Complete);
    assert_eq!(std::fs::read(&request.destination)?, LECTURE);
    std::fs::create_dir_all(&staged)?;
    std::fs::write(staged.join("release.json"), serde_json::to_vec(&cache)?)?;
    std::fs::write(&request.destination, &changed)?;
    assert!(get().await.is_err());
    assert_eq!(engine.store().job(&done.id)?.sha256, done.sha256);
    assert_eq!(std::fs::read(&request.destination)?, changed);
    Ok(())
}

#[tokio::test]
async fn retry_preserves_security_and_completed_receipts() -> Result<()> {
    let d = tempfile::tempdir()?;
    let engine = engine(d.path())?;
    let source = d.path().join("lecture.wav");
    let wave = LECTURE;
    std::fs::write(&source, wave)?;
    let output = d.path().join("saved.wav");
    let mut request = DownloadRequest::new(Url::from_file_path(&source).unwrap(), output.clone());
    let get = |request| engine.download(request, CancellationToken::new(), no_progress());
    let complete = get(request.clone()).await?;
    assert_eq!(complete.phase, Phase::Complete);
    request.security = SecurityLevel::Enhanced;
    assert!(get(request.clone()).await.is_err());
    let recorded = engine.store().job(&complete.id)?;
    assert_eq!(recorded.phase, Phase::Complete);
    assert_eq!(
        recorded.scan_policy.map(|p| p.security),
        Some(SecurityLevel::Standard)
    );
    assert_eq!(std::fs::read(&output)?, wave);
    let mut preferences = engine.store().settings()?;
    preferences.defender_scan = true;
    engine.store().save_settings(&preferences)?;
    request.security = SecurityLevel::Standard;
    assert!(get(request.clone()).await.is_err());
    preferences.defender_scan = false;
    engine.store().save_settings(&preferences)?;
    request.security = SecurityLevel::Enhanced;

    let held_output = d.path().join("pending.wav");
    request.destination = held_output.clone();
    let held = get(request.clone()).await?;
    assert_eq!(held.phase, Phase::AwaitingScan);
    request.security = SecurityLevel::Standard;
    std::fs::remove_file(&source)?;
    let retry = get(request).await?;
    assert_eq!(retry.phase, Phase::AwaitingScan);
    assert_eq!(
        retry.scan_policy.map(|p| p.security),
        Some(SecurityLevel::Enhanced)
    );
    assert!(!held_output.try_exists()?);
    Ok(())
}

#[tokio::test]
async fn source_mutation_and_wrong_hash_leave_no_final_file() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let mut request = DownloadRequest::new(
        fixture.url("changed.bin"),
        directory.path().join("changed.bin"),
    );
    request.allow_private = true;
    let result = engine
        .download(request, CancellationToken::new(), no_progress())
        .await;
    assert!(result.is_err());
    assert!(!directory.path().join("changed.bin").exists());
    let mut request =
        DownloadRequest::new(fixture.url("plain.txt"), directory.path().join("wrong.txt"));
    request.expected_sha256 = Some("0".repeat(64));
    request.allow_private = true;
    let quarantined = engine
        .download(request.clone(), CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(quarantined.phase, Phase::Quarantined);
    assert!(!directory.path().join("wrong.txt").exists());
    let journal = engine
        .store()
        .root()
        .join("tasks")
        .join(format!("{}.json", quarantined.id));
    let mut interrupted = quarantined;
    interrupted.phase = Phase::Scanning;
    std::fs::write(journal, serde_json::to_vec(&interrupted)?)?;
    assert!(
        engine
            .download(request, CancellationToken::new(), no_progress())
            .await
            .is_err()
    );
    assert_eq!(
        engine.store().job(&interrupted.id)?.phase,
        Phase::Quarantined
    );
    Ok(())
}

#[tokio::test]
async fn different_tasks_cannot_transfer_to_the_same_destination_concurrently() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let destination = directory.path().join("shared.bin");
    let mut request = DownloadRequest::new(fixture.url("ranged.bin"), destination.clone());
    request.allow_private = true;
    request.performance = Performance::Lite;
    let started = Arc::new(tokio::sync::Notify::new());
    let notice = started.clone();
    let first = {
        let engine = engine.clone();
        tokio::spawn(async move {
            engine
                .download(
                    request,
                    CancellationToken::new(),
                    Arc::new(move |progress| {
                        if progress.phase == Phase::Downloading {
                            notice.notify_one();
                        }
                    }),
                )
                .await
        })
    };
    tokio::time::timeout(Duration::from_secs(3), started.notified()).await?;
    let mut duplicate = DownloadRequest::new(fixture.url("plain.txt"), destination.clone());
    duplicate.allow_private = true;
    let error = engine
        .download(duplicate, CancellationToken::new(), no_progress())
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("another task is using this destination")
    );
    assert_eq!(first.await??.phase, Phase::Complete);
    assert_eq!(
        std::fs::read(destination)?.as_slice(),
        fixture.bytes.as_slice()
    );
    assert!(
        engine
            .store()
            .root()
            .join("logs/tasks.jsonl")
            .metadata()?
            .len()
            > 0
    );
    Ok(())
}

#[tokio::test]
async fn merge_caps_both_tracks_and_preserves_a_corrupt_journal_for_diagnosis() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let destination = directory.path().join("paired.mp4");
    let mut request = DownloadRequest::new(fixture.url("intro.mp4"), destination.clone());
    request.allow_private = true;
    request.media = ufd_core::MediaAction::Merge {
        audio: fixture.url("clip.wav"),
    };
    request.max_bytes = Some(12);
    let id = engine.id(&request)?;
    let error = engine
        .download(request.clone(), CancellationToken::new(), no_progress())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("download byte limit"));
    assert!(!destination.exists());
    let path = engine
        .store()
        .root()
        .join("tasks")
        .join(format!("{id}.json"));
    std::fs::write(&path, b"interrupted record")?;
    let mut healthy = DownloadRequest::new(
        fixture.url("plain.txt"),
        directory.path().join("healthy.txt"),
    );
    healthy.allow_private = true;
    assert_eq!(
        engine
            .download(healthy, CancellationToken::new(), no_progress())
            .await?
            .phase,
        Phase::Complete
    );
    let (visible, warnings) = engine.store().jobs_with_warnings()?;
    assert_eq!(visible.len(), 1);
    assert_eq!(warnings.len(), 1);
    assert!(
        engine
            .download(request, CancellationToken::new(), no_progress())
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&path)?, b"interrupted record");
    Ok(())
}

#[tokio::test]
async fn enhanced_security_holds_input_before_media_processing() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let output = directory.path().join("converted.mp3");
    let mut request = DownloadRequest::new(fixture.url("intro.mp4"), output.clone());
    request.allow_private = true;
    request.security = SecurityLevel::Enhanced;
    request.media = ufd_core::MediaAction::Audio;
    let record = engine
        .download(request, CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(record.phase, Phase::AwaitingScan);
    let reason = if cfg!(windows) {
        "尚未启用文件扫描器"
    } else {
        "此平台暂未接入文件扫描器"
    };
    assert!(record.detail.contains(reason), "{}", record.detail);
    assert!(!output.exists());
    assert!(
        !engine
            .store()
            .root()
            .join("staging")
            .join(record.id)
            .join("export.part")
            .exists()
    );
    Ok(())
}

#[tokio::test]
async fn crawl_dav_and_offline_mirror() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let found = engine.discover(&fixture.url("index.html"), true).await?;
    assert_eq!(found.assets.len(), 1);
    assert_eq!(found.assets[0].kind, ufd_core::AssetKind::Video);
    let options = CrawlOptions {
        allow_private: true,
        ..Default::default()
    };
    let result = engine.crawl(&fixture.url("index.html"), options).await?;
    assert_eq!(result.pages.len(), 2);
    assert_eq!(result.assets.len(), 2);
    assert!(
        engine
            .crawl(&fixture.url("redirect.html"), options)
            .await
            .is_err()
    );
    assert_eq!(fixture.blocked_pages.load(Ordering::Relaxed), 0);
    assert_eq!(engine.webdav(&fixture.url("dav/"), true).await?.len(), 1);
    let mirror = engine
        .mirror(
            &fixture.url("index.html"),
            &directory.path().join("mirror"),
            options,
            CancellationToken::new(),
            no_progress(),
        )
        .await?;
    assert_eq!(mirror.saved, 2);
    assert_eq!(mirror.pages, 2);
    let page_filename = |path| {
        format!(
            "page-{}.html",
            &hex::encode(Sha256::digest(fixture.url(path).as_str()))[..24]
        )
    };
    let first = std::fs::read_to_string(
        mirror
            .index
            .parent()
            .context("index has no directory")?
            .join(page_filename("index.html")),
    )?;
    assert!(first.contains("Presentation material") && first.contains(&page_filename("part.html")));
    std::fs::remove_file(&mirror.index)?;
    let recovered = engine
        .mirror(
            &fixture.url("index.html"),
            &directory.path().join("mirror"),
            options,
            CancellationToken::new(),
            no_progress(),
        )
        .await?;
    assert_eq!(recovered.saved, mirror.saved);
    assert_eq!(recovered.index, mirror.index);
    assert!(recovered.index.is_file());
    let mut settings = engine.store().settings()?;
    settings.security = SecurityLevel::Enhanced;
    engine.store().save_settings(&settings)?;
    let held = directory.path().join("held-mirror");
    let result = engine
        .mirror_rendered(
            fixture.url("index.html"),
            b"<html><body><p>lecture</p></body></html>".to_vec(),
            &held,
            true,
            CancellationToken::new(),
            no_progress(),
        )
        .await
        .unwrap_err();
    assert!(result.to_string().contains("未通过检查"), "{result:#}");
    assert!(std::fs::read_dir(held)?.next().is_none());
    assert!(
        std::fs::read_dir(engine.store().root().join("staging"))?
            .next()
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn webpage_materials_are_selectable_and_only_the_selected_file_is_saved() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let LinkResolution::Page(page) = engine
        .inspect_link(&fixture.url("presentation"), true)
        .await?
    else {
        anyhow::bail!("the page was mistaken for a direct file");
    };
    assert_eq!(page.title, "Class materials");
    assert_eq!(page.assets.len(), 4);
    for (path, kind) in [
        ("/assets/movie.m3u8", AssetKind::Playlist),
        ("/assets/track.ogg", AssetKind::Audio),
        ("/assets/cover.webp", AssetKind::Image),
        ("/plain.txt", AssetKind::File),
    ] {
        assert!(
            page.assets
                .iter()
                .any(|asset| asset.url.path() == path && asset.kind == kind)
        );
    }
    let asset = &page
        .assets
        .iter()
        .find(|asset| asset.kind == AssetKind::File)
        .unwrap();
    let destination = directory.path().join(&asset.title);
    let mut request = DownloadRequest::new(asset.url.clone(), destination.clone());
    request.allow_private = true;
    let job = engine
        .download(request, CancellationToken::new(), no_progress())
        .await?;
    assert_eq!(job.phase, Phase::Complete);
    assert_eq!(std::fs::read(destination)?, b"offline data");
    assert_eq!(engine.store().jobs()?.len(), 1);
    let LinkResolution::File(audio) = engine.inspect_link(&fixture.url("media"), true).await?
    else {
        anyhow::bail!("the direct audio response was mistaken for a page");
    };
    assert_eq!(
        (audio.kind, audio.title.as_str()),
        (AssetKind::Audio, "theme.mp3")
    );
    Ok(())
}

#[tokio::test]
async fn secure_browser_import() -> Result<()> {
    let root = tempfile::tempdir()?;
    let engine = engine(root.path())?;
    let (output, mut imported) = tokio::sync::mpsc::channel(1);
    let bridge = BrowserBridge::start(engine.store(), 0, output).await?;
    let client = reqwest::Client::builder().no_proxy().build()?;
    let endpoint = format!("http://{}/v1/import", bridge.address);
    let bad = client
        .post(&endpoint)
        .body("https://example.com/file")
        .send()
        .await?;
    assert_eq!(bad.status(), 400);
    let bad = client
        .post(&endpoint)
        .header("X-UFD-Token", &bridge.token)
        .header("Origin", "https://example.com")
        .body("https://example.com/file")
        .send()
        .await?;
    assert_eq!(bad.status(), 400);
    let allowed = client
        .post(endpoint)
        .header("X-UFD-Token", &bridge.token)
        .header("Origin", "chrome-extension://example")
        .body("https://example.com/file")
        .send()
        .await?;
    assert_eq!(allowed.status(), 202);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), imported.recv())
            .await?
            .unwrap(),
        "https://example.com/file"
    );
    Ok(())
}

#[tokio::test]
async fn quick_download_requires_pairing_and_delivers_a_distinct_action() -> Result<()> {
    let root = tempfile::tempdir()?;
    let engine = engine(root.path())?;
    let (out, mut events) = tokio::sync::mpsc::channel(2);
    let bridge = BrowserBridge::start_with_assets(engine.store(), 0, out).await?;
    let endpoint = format!("http://{}/v1/download", bridge.address);
    let client = reqwest::Client::builder().no_proxy().build()?;
    let address = "https://example.com/presentation.pdf";
    let post = |code: &str, target: &str| {
        client
            .post(&endpoint)
            .header("Origin", "chrome-extension://fixture")
            .header("X-UFD-Token", code)
            .body(target.to_owned())
            .send()
    };
    assert_eq!(post("wrong", address).await?.status(), 400);
    assert_eq!(
        post(&bridge.token, "file:///sample.txt").await?.status(),
        400
    );
    assert_eq!(post(&bridge.token, address).await?.status(), 202);
    assert!(
        matches!(events.recv().await, Some(BrowserImport::Download(url)) if url.as_str() == address)
    );
    assert!(events.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn paired_browser_assets_are_typed_filtered_and_deduplicated() -> Result<()> {
    let root = tempfile::tempdir()?;
    let engine = engine(root.path())?;
    let (output, mut imported) = tokio::sync::mpsc::channel(1);
    let bridge = BrowserBridge::start_with_assets(engine.store(), 0, output).await?;
    let client = reqwest::Client::builder().no_proxy().build()?;
    let endpoint = format!("http://{}/v1/page-assets", bridge.address);
    let page = serde_json::json!({
        "title": "Presentation", "url": "https://example.com/watch#here",
        "assets": [
            {"url": "https://cdn.example.com/track?source=page", "kind": "audio", "name": "song.mp3"},
            {"url": "https://cdn.example.com/track?source=page#again", "kind": "audio"},
            {"url": "https://cdn.example.com/movie.m3u8", "kind": "video"},
            {"url": "blob:https://example.com/test", "kind": "video"},
            {"url": "https://user:password@example.com/private", "kind": "file"}
        ]
    });
    let (_, indices) = ufd_core::discover_rendered_page_indexed(page.clone())?;
    assert_eq!(indices, [Some(0), Some(0), Some(1), None, None]);
    assert_eq!(
        client.post(&endpoint).json(&page).send().await?.status(),
        400
    );
    let response = client
        .post(&endpoint)
        .header("X-UFD-Token", &bridge.token)
        .header("Origin", "chrome-extension://example")
        .json(&page)
        .send()
        .await?;
    assert_eq!(response.status(), 202);
    let Some(BrowserImport::Page { url, discovery }) =
        tokio::time::timeout(Duration::from_secs(1), imported.recv()).await?
    else {
        anyhow::bail!("the paired page was not imported");
    };
    assert_eq!(url.as_str(), "https://example.com/watch");
    assert_eq!(discovery.title, "Presentation");
    assert_eq!(discovery.assets.len(), 2);
    assert_eq!(discovery.assets[0].title, "song.mp3");
    assert_eq!(discovery.assets[0].kind, AssetKind::Audio);
    assert_eq!(discovery.assets[1].kind, AssetKind::Playlist);
    assert!(engine.store().jobs()?.is_empty());
    Ok(())
}

#[cfg(feature = "plugins")]
#[tokio::test]
async fn plugin_has_fuel_and_no_imported_capabilities() -> Result<()> {
    let fixture = Fixture::start().await?;
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let module = directory.path().join("decoder.wasm");
    let json = r#"{"title":"Example collection","assets":[],"note":null}"#;
    let payload = json.replace('"', "\\\"");
    let program = wat::parse_str(format!(
        r#"(module
        (memory (export "memory") 1)
        (data (i32.const 1000) "{payload}")
        (func (export "alloc") (param i32) (result i32) (i32.const 2048))
        (func (export "resolve") (param i32 i32) (result i64) (i64.const {})))"#,
        (1000_u64 << 32) | json.len() as u64
    ))?;
    for (name, bytes) in [
        ("decoder", program),
        (
            "loop",
            wat::parse_str(
                r#"(module
        (memory (export "memory") 1)
        (func (export "alloc") (param i32) (result i32) (i32.const 2048))
        (func (export "resolve") (param i32 i32) (result i64) (loop $again (br $again)) (unreachable)))"#,
            )?,
        ),
    ] {
        std::fs::write(&module, &bytes)?;
        ufd_core::install_plugin(
            engine.store(),
            ufd_core::Plugin {
                name: name.into(),
                sha256: hex::encode(Sha256::digest(&bytes)),
                hosts: vec!["127.0.0.1".into()],
            },
            &module,
        )?;
    }
    let result = engine
        .discover_with_plugin("decoder", &fixture.url("index.html"), true)
        .await?;
    assert_eq!(result.title, "Example collection");
    assert!(
        engine
            .discover_with_plugin("loop", &fixture.url("index.html"), true)
            .await
            .is_err()
    );
    let imported =
        wat::parse_str(r#"(module (import "wasi_snapshot_preview1" "fd_write" (func)))"#)?;
    std::fs::write(&module, &imported)?;
    assert!(
        ufd_core::install_plugin(
            engine.store(),
            ufd_core::Plugin {
                name: "import".into(),
                sha256: hex::encode(Sha256::digest(&imported)),
                hosts: vec!["127.0.0.1".into()]
            },
            &module
        )
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn signed_update_detects_tampering_and_rollback() -> Result<()> {
    use ed25519_dalek::{Signer, SigningKey};
    let directory = tempfile::tempdir()?;
    let engine = engine(directory.path())?;
    let key = SigningKey::from_bytes(&[21; 32]);
    std::fs::write(
        engine.store().root().join("trust/update.pub"),
        hex::encode(key.verifying_key().as_bytes()),
    )?;
    let manifest = directory.path().join("manifest.json");
    let sig = directory.path().join("manifest.sig");
    let artifact = directory.path().join("artifact.zip");
    let content = b"example artifact";
    std::fs::write(&artifact, content)?;
    let write = |build| -> Result<()> {
        let release = ufd_core::UpdateManifest {
            version: format!("0.1.{build}"),
            build,
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            artifact: Url::parse("https://example.com/artifact.zip")?,
            bytes: content.len() as u64,
            sha256: hex::encode(Sha256::digest(content)),
        };
        let encoded = serde_json::to_vec(&release)?;
        std::fs::write(&manifest, &encoded)?;
        std::fs::write(&sig, hex::encode(key.sign(&encoded).to_bytes()))?;
        Ok(())
    };
    write(10)?;
    assert_eq!(
        ufd_core::verify_update(engine.store(), &manifest, &sig, &artifact)
            .await?
            .build,
        10
    );
    write(9)?;
    assert!(
        ufd_core::verify_update(engine.store(), &manifest, &sig, &artifact)
            .await
            .is_err()
    );
    write(11)?;
    std::fs::write(&artifact, b"modified data!!!")?;
    assert!(
        ufd_core::verify_update(engine.store(), &manifest, &sig, &artifact)
            .await
            .is_err()
    );
    Ok(())
}
