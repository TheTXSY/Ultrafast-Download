use super::*;
use tokio::{io::AsyncReadExt, net::TcpListener, task::JoinHandle};

const PROBE: &str = "206 Partial Content\r\nContent-Range: bytes 0-0/8\r\nContent-Length: 1\r\nETag: \"one\"\r\n\r\na";
const TRUNCATED: &str = "206 Partial Content\r\nContent-Range: bytes 0-7/8\r\nContent-Length: 8\r\nETag: \"one\"\r\n\r\nabc";
const REST: &str = "206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nContent-Length: 5\r\nETag: \"one\"\r\n\r\ndefgh";
const FULL: &str = "200 OK\r\nContent-Length: 8\r\nETag: \"one\"\r\n\r\nabcdefgh";

struct Fixture {
    url: Url,
    requests: Arc<Mutex<Vec<String>>>,
    task: JoinHandle<()>,
}

impl Fixture {
    async fn new(responses: &[&str]) -> Result<Self> {
        Self::raw(responses.iter().map(|r| r.as_bytes().to_vec()).collect()).await
    }

    async fn raw(responses: Vec<Vec<u8>>) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = Url::parse(&format!(
            "http://{}/file?key=private-value",
            listener.local_addr()?
        ))?;
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let task = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut input = Vec::new();
                let mut buf = [0; 1024];
                while !input.ends_with(b"\r\n\r\n") {
                    let size = socket.read(&mut buf).await.unwrap();
                    if size == 0 {
                        break;
                    }
                    input.extend_from_slice(&buf[..size]);
                }
                let index = {
                    let mut log = log.lock().unwrap();
                    log.push(String::from_utf8(input).unwrap().to_ascii_lowercase());
                    log.len() - 1
                };
                let response = responses
                    .get(index)
                    .map(Vec::as_slice)
                    .unwrap_or(b"404 Not Found\r\nContent-Length: 0\r\n\r\n");
                let _ = socket.write_all(b"HTTP/1.1 ").await;
                let _ = socket.write_all(response).await;
                let _ = socket.shutdown().await;
            }
        });
        Ok(Self {
            url,
            requests,
            task,
        })
    }

    async fn fetch(&self, expected: bool) -> Result<Vec<u8>> {
        self.with_limit(expected, None).await
    }

    async fn with_limit(&self, expected: bool, limit: Option<u64>) -> Result<Vec<u8>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("source.part");
        let mut request = DownloadRequest::new(self.url.clone(), dir.path().join("out"));
        request.allow_private = true;
        request.max_bytes = limit;
        if expected {
            request.expected_sha256 = Some(sha256(b"abcdefgh"));
        }
        let transfer = Transfer::new(Http::new()?);
        tokio::time::timeout(
            Duration::from_secs(5),
            transfer.download(&request, &path, &CancellationToken::new(), |_, _| ()),
        )
        .await??;
        Ok(fs::read(path).await?)
    }
}

#[test]
fn ultra_fills_small_files_without_fragmenting_large_files() {
    const MIB: u64 = 1024 * 1024;
    let size = |total| initial_block_size(Performance::UltraFast, total);
    assert_eq!(size(MIB), 2 * MIB);
    assert_eq!(size(24 * MIB), 4 * MIB);
    assert_eq!(size(96 * MIB), 8 * MIB);
    assert!(DEFAULT_LIMIT.div_ceil(size(DEFAULT_LIMIT)) <= MAX_BLOCKS);
    assert_eq!(initial_block_size(Performance::Balanced, 5 * MIB), 4 * MIB);
}

#[tokio::test]
async fn a_redirect_to_inline_html_cannot_silently_replace_a_video() -> Result<()> {
    let html =
        "200 OK\r\nContent-Type: TeXT/HTML; charset=UTF-8\r\nContent-Length: 8\r\n\r\nsign in!";
    let redirect = "302 Found\r\nLocation: /login\r\nContent-Length: 0\r\n\r\n";
    let mut fixture = Fixture::new(&[redirect, html]).await?;
    fixture.url.set_path("/movie.mp4");
    assert!(
        fixture
            .fetch(false)
            .await
            .unwrap_err()
            .to_string()
            .contains("web page")
    );
    let mut file = Fixture::new(&[html]).await?;
    file.url.set_path("/notes.html");
    assert_eq!(file.fetch(false).await?, b"sign in!");
    Ok(())
}

#[tokio::test]
async fn legacy_meta_charset_preserves_titles_and_media_paths() -> Result<()> {
    let (page, _, _) = encoding_rs::GBK
        .encode("<meta charset=gb2312><title>课堂讲稿</title><audio src='/开场音乐.mp3'></audio>");
    let mut response = format!(
        "200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n",
        page.len()
    )
    .into_bytes();
    response.extend_from_slice(&page);
    let fixture = Fixture::raw(vec![response]).await?;
    let crate::LinkResolution::Page(page) =
        crate::discovery::discover(&Http::new()?, &fixture.url, true).await?
    else {
        panic!("expected a web page");
    };
    assert_eq!(page.title, "课堂讲稿");
    assert!(
        page.assets
            .iter()
            .any(|asset| asset.title == "开场音乐.mp3" && asset.kind == crate::AssetKind::Audio)
    );
    Ok(())
}

#[tokio::test]
async fn discovery_retains_stable_download_entry_and_unicode_names() -> Result<()> {
    let redirect = "302 Found\r\nLocation: /cdn?id=temporary\r\nContent-Length: 0\r\n\r\n";
    let binary = "200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"资料.zip\"\r\nContent-Length: 8\r\n\r\nabcdefgh";
    let mut fixture = Fixture::new(&[redirect, binary]).await?;
    fixture.url.set_path("/download/file.zip");
    fixture.url.set_query(None);
    let crate::LinkResolution::File(file) =
        crate::discovery::discover(&Http::new()?, &fixture.url, true).await?
    else {
        panic!("expected a download");
    };
    assert_eq!(file.url, fixture.url);
    assert_eq!(file.title, "资料.zip");
    assert_eq!(file.bytes, Some(8));
    Ok(())
}

fn encoded_response(coding: &str, bytes: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "200 OK\r\nContent-Encoding: {coding}\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    )
    .into_bytes();
    response.extend_from_slice(bytes);
    response
}

#[tokio::test]
async fn compressed_files_are_decoded_only_as_bounded_whole_responses() -> Result<()> {
    use flate2::{
        Compression,
        write::{GzEncoder, ZlibEncoder},
    };
    use std::io::Write;
    let data = b"abcdefgh";
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    let mut zlib = ZlibEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(data)?;
    zlib.write_all(data)?;
    let gzip = gzip.finish()?;
    let zlib = zlib.finish()?;
    let br = [139, 3, 128, 97, 98, 99, 100, 101, 102, 103, 104, 3];
    for (coding, body) in [("gzip", gzip.as_slice()), ("deflate", &zlib), ("br", &br)] {
        let response = encoded_response(coding, body);
        let fixture = Fixture::raw(vec![response.clone()]).await?;
        assert_eq!(fixture.with_limit(false, Some(8)).await?, data);
        let fixture = Fixture::raw(vec![response]).await?;
        assert!(fixture.with_limit(false, Some(7)).await.is_err());
    }
    let partial = PROBE.replace("ETag:", "Content-Encoding: gzip\r\nETag:");
    let fixture = Fixture::raw(vec![partial.into_bytes(), encoded_response("gzip", &gzip)]).await?;
    assert_eq!(fixture.fetch(false).await?, data);
    assert!(!fixture.requests.lock().unwrap()[1].contains("range:"));
    for invalid in [
        encoded_response("gzip", &gzip[..gzip.len() - 2]),
        encoded_response("deflate", &[zlib.as_slice(), b"trailing"].concat()),
        encoded_response("gzip\r\nContent-Encoding: deflate", &gzip),
        encoded_response("br, gzip", &gzip),
    ] {
        let fixture = Fixture::raw(vec![invalid; MAX_ATTEMPTS]).await?;
        assert!(fixture.fetch(false).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn preview_accepts_unknown_totals_and_falls_back_without_reading_extra_files() -> Result<()> {
    let partial =
        "206 Partial Content\r\nContent-Range: bytes 0-2/*\r\nContent-Length: 3\r\n\r\nabc";
    let unsupported = "416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n";
    for plan in [vec![partial], vec![unsupported, FULL]] {
        let fixture = Fixture::new(&plan).await?;
        let root = tempfile::tempdir()?;
        let path = root.path().join("prefix.part");
        let partial = Transfer::new(Http::new()?)
            .preview_prefix(&fixture.url, true, &path, 3, &CancellationToken::new())
            .await?;
        assert!(partial);
        assert_eq!(fs::read(&path).await?, b"abc");
        assert_eq!(root.path().read_dir()?.count(), 1);
    }
    Ok(())
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn resumes_from_last_received_byte_for_short_and_broken_responses() -> Result<()> {
    let capped = "206 Partial Content\r\nContent-Range: bytes 0-2/8\r\nContent-Length: 3\r\nETag: \"one\"\r\n\r\nabc";
    for first in [TRUNCATED, capped] {
        let fixture = Fixture::new(&[PROBE, first, REST]).await?;
        assert_eq!(fixture.fetch(false).await?, b"abcdefgh");
        let requests = fixture.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[2].contains("range: bytes=3-7\r\n"));
        assert!(requests[2].contains("if-range: \"one\"\r\n"));
    }
    Ok(())
}

#[tokio::test]
async fn rejects_mutation_and_misaligned_or_oversized_continuations() -> Result<()> {
    for invalid in [
        REST.replace("\"one\"", "\"two\""),
        REST.replace("3-7/8", "2-6/8"),
        REST.replace("3-7/8", "3-7/9"),
        REST.replace("Length: 5", "Length: 6"),
        FULL.replace("\"one\"", "\"two\""),
        FULL.replace("Length: 8", "Length: 7"),
    ] {
        let fixture = Fixture::new(&[PROBE, TRUNCATED, &invalid]).await?;
        assert!(fixture.fetch(false).await.is_err());
        assert_eq!(fixture.requests.lock().unwrap().len(), 3);
    }
    Ok(())
}

#[tokio::test]
async fn retry_without_validator_replaces_the_whole_file() -> Result<()> {
    let short = "200 OK\r\nContent-Length: 8\r\n\r\nXYZ";
    let fixture = Fixture::new(&[short, FULL]).await?;
    assert_eq!(fixture.fetch(false).await?, b"abcdefgh");
    assert!(!fixture.requests.lock().unwrap()[1].contains("range:"));
    let ignored = Fixture::new(&[PROBE, FULL]).await?;
    assert_eq!(ignored.fetch(false).await?, b"abcdefgh");
    assert_eq!(ignored.requests.lock().unwrap().len(), 2);
    Ok(())
}

#[tokio::test]
async fn known_length_survives_full_get_and_retry_even_without_content_length() -> Result<()> {
    let probe = PROBE.replace("ETag: \"one\"\r\n", "");
    let short = "200 OK\r\nContent-Length: 3\r\n\r\nabc";
    let cut = "200 OK\r\nContent-Length: 8\r\n\r\nabc";
    let no_length = "200 OK\r\nConnection: close\r\n\r\nabc";
    let fixture = Fixture::new(&[&probe, short]).await?;
    assert!(fixture.fetch(false).await.is_err());
    let fixture = Fixture::new(&[cut, short]).await?;
    assert!(fixture.fetch(false).await.is_err());
    let fixture = Fixture::new(&[&probe, no_length, no_length, no_length]).await?;
    assert!(fixture.fetch(false).await.is_err());
    let fixture = Fixture::new(&[&probe, no_length, FULL]).await?;
    assert_eq!(fixture.fetch(false).await?, b"abcdefgh");
    Ok(())
}

#[tokio::test]
async fn unvalidated_ranges_require_a_trusted_final_digest() -> Result<()> {
    let probe = PROBE.replace("ETag: \"one\"\r\n", "");
    let partial =
        "206 Partial Content\r\nContent-Range: bytes 0-7/8\r\nContent-Length: 8\r\n\r\nabcdefgh";
    for trusted in [true, false] {
        let fixture = Fixture::new(&[&probe, partial]).await?;
        assert_eq!(fixture.fetch(trusted).await?, b"abcdefgh");
        let requests = fixture.requests.lock().unwrap();
        assert!(requests[1].contains(if trusted {
            "range: bytes=0-7\r\n"
        } else {
            "range: bytes=0-\r\n"
        }));
        assert!(!requests[1].contains("if-range:"));
    }
    Ok(())
}

#[tokio::test]
async fn transient_status_retries_are_bounded_and_do_not_disclose_signed_urls() -> Result<()> {
    let busy = "503 Service Unavailable\r\nContent-Length: 0\r\n\r\n";
    let fixture = Fixture::new(&[busy, FULL]).await?;
    assert_eq!(fixture.fetch(false).await?, b"abcdefgh");
    let fixture = Fixture::new(&[busy; MAX_ATTEMPTS]).await?;
    let error = fixture.fetch(false).await.unwrap_err();
    assert!(error.to_string().contains("503"));
    assert!(!format!("{error:#}").contains("private-value"));
    assert_eq!(fixture.requests.lock().unwrap().len(), MAX_ATTEMPTS);
    for status in [401, 403, 404, 410] {
        let fixture =
            Fixture::new(&[&format!("{status} Refused\r\nContent-Length: 0\r\n\r\n")]).await?;
        assert!(fixture.fetch(false).await.is_err());
        assert_eq!(fixture.requests.lock().unwrap().len(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn respects_retry_after_and_cancels_backoff() -> Result<()> {
    let limited = "429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\n\r\n";
    let fixture = Fixture::new(&[PROBE, limited, FULL]).await?;
    let now = Instant::now();
    assert_eq!(fixture.fetch(false).await?, b"abcdefgh");
    assert!(now.elapsed() >= Duration::from_secs(1));
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(backoff(&cancel, 2).await.is_err());
    let fixture = Fixture::new(&[&limited.replace("After: 1", "After: 120"), FULL]).await?;
    assert!(
        fixture
            .fetch(false)
            .await
            .unwrap_err()
            .to_string()
            .contains("wait")
    );
    assert_eq!(fixture.requests.lock().unwrap().len(), 1);
    Ok(())
}
