use crate::{
    DownloadRequest, Performance,
    cancel::operation,
    net::{
        ContentRange, Http, Permit, TRANSFER_CHUNK, Traffic, ULTRA_RANGE_LIMIT, checked,
        identity_encoded, next_chunk, send, strong_etag,
    },
    storage::{ensure_regular_file, sha256},
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, RequestBuilder, Response, StatusCode, header};
use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    fs::{self, File},
    io::AsyncWriteExt,
    sync::Semaphore,
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;
use url::Url;

mod origin;
mod ranges;
mod tuning;

const DEFAULT_LIMIT: u64 = 4 * 1024 * 1024 * 1024 * 1024;
const MAX_BLOCKS: u64 = 8192;
const SMALL_FILE: u64 = 512 * 1024;

#[derive(Clone)]
struct Source {
    url: Url,
    validator: String,
    local: Option<IpAddr>,
    peer: Option<IpAddr>,
    stats: Arc<RouteStats>,
}

#[derive(Default)]
struct RouteStats {
    throughput: AtomicU64,
    latency_ms: AtomicU64,
    active: AtomicU64,
    failures: AtomicU64,
    rate_limited: AtomicBool,
}

impl RouteStats {
    fn score(&self) -> u64 {
        let active = self.active.load(Ordering::Relaxed);
        let failures = self.failures.load(Ordering::Relaxed);
        let throughput = self.throughput.load(Ordering::Relaxed);
        if throughput == 0 && active == 0 && failures == 0 {
            return u64::MAX;
        }
        let latency = self.latency_ms.load(Ordering::Relaxed);
        throughput.max(64 * 1024) / (1 + active) / (1 + failures) * 200 / (200 + latency)
    }

    fn sample(&self, throughput: u64) {
        smooth_sample(&self.throughput, throughput);
        self.failures.store(0, Ordering::Relaxed);
    }
}

fn smooth_sample(value: &AtomicU64, sample: u64) {
    let mut previous = value.load(Ordering::Relaxed);
    loop {
        let next = if previous == 0 {
            sample
        } else {
            previous.saturating_mul(3).saturating_add(sample) / 4
        };
        match value.compare_exchange_weak(previous, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(current) => previous = current,
        }
    }
}

enum Probe {
    Ranges {
        source: Source,
        total: u64,
    },
    Whole(Response, Permit),
    RetryWhole {
        open_range: bool,
        local: Option<IpAddr>,
    },
}

#[derive(Clone)]
pub(crate) struct Transfer {
    http: Http,
    slots: Arc<Semaphore>,
    warm_starts: Arc<Mutex<tuning::WarmStarts>>,
    origins: origin::Origins,
}

impl Transfer {
    pub fn new(http: Http) -> Self {
        Self {
            http,
            slots: Arc::new(Semaphore::new(ULTRA_RANGE_LIMIT)),
            warm_starts: Arc::default(),
            origins: origin::Origins::default(),
        }
    }

    pub(crate) fn within(&self, http: Http) -> Self {
        Self {
            http,
            slots: self.slots.clone(),
            warm_starts: self.warm_starts.clone(),
            origins: self.origins.clone(),
        }
    }

    pub(crate) fn reset_download_plans(&self) {
        self.warm_starts.lock().unwrap().reset();
    }

    pub(crate) fn learned_routes(&self) -> usize {
        self.warm_starts.lock().unwrap().learned(Instant::now())
    }

    /// Fetch an opening sample without starting a download or writing a resume journal.
    pub(crate) async fn preview_prefix(
        &self,
        url: &Url,
        allow_private: bool,
        path: &Path,
        limit: u64,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        ensure!(limit > 0, "the preview byte limit must be positive");
        let admission = operation(cancel, self.http.admit(url, Traffic::Interactive)).await??;
        let request = identity_request(self.http.client(url, allow_private)?, url)
            .header(header::RANGE, format!("bytes=0-{}", limit - 1));
        let mut response = checked(operation(cancel, send(request)).await??)?;
        admission.observe(&response);
        require_identity(&response)?;
        let ranged = response.status() == StatusCode::PARTIAL_CONTENT;
        let (expected, total) = if ranged {
            let ContentRange {
                start,
                end,
                total: Some(total),
            } = ContentRange::read(&response).context("invalid preview Content-Range")?
            else {
                bail!("invalid preview Content-Range");
            };
            ensure!(
                start == 0
                    && end < limit
                    && response.content_length().is_none_or(|size| size == end + 1),
                "the server returned a different preview range"
            );
            (Some(end + 1), Some(total))
        } else {
            ensure!(
                response.status() == StatusCode::OK,
                "unexpected preview response"
            );
            let length = response.content_length();
            (length.map(|bytes| bytes.min(limit)), length)
        };
        let mut file = File::create_new(path).await?;
        let mut received = 0;
        while received < limit {
            let Some(chunk) = next_chunk(cancel, &mut response).await? else {
                break;
            };
            let take = (chunk.len() as u64).min(limit - received) as usize;
            ensure!(
                !ranged || expected.is_some_and(|size| chunk.len() as u64 <= size - received),
                "preview response exceeds its declared range"
            );
            write_chunk(&self.http, &mut file, &chunk[..take], cancel).await?;
            received += take as u64;
        }
        ensure!(
            received > 0 && expected.is_none_or(|bytes| received == bytes),
            "incomplete preview response"
        );
        file.flush().await?;
        Ok(total.map_or(received == limit, |bytes| received < bytes))
    }

    pub async fn download(
        &self,
        request: &DownloadRequest,
        path: &Path,
        cancel: &CancellationToken,
        mut report: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<()> {
        let max_bytes = request.max_bytes.unwrap_or(DEFAULT_LIMIT);
        ensure!(max_bytes > 0, "the download byte limit must be positive");
        ensure!(request.mirrors.len() <= 16, "too many mirror links");
        ensure!(
            request.mirrors.is_empty() || request.expected_sha256.is_some(),
            "mirror downloads require a trusted SHA-256"
        );
        let checkpoint_path = path.with_extension("checkpoint.json");
        let staged = path.exists();
        if staged {
            ensure_regular_file(path)?;
        }
        let permit = operation(cancel, self.slots.acquire()).await??;
        let generation = self.warm_starts.lock().unwrap().generation();
        if !staged
            && !checkpoint_path.exists()
            && request.mirrors.is_empty()
            && request.bind_addresses.is_empty()
            && request.size_hint.is_some_and(|size| size <= SMALL_FILE)
        {
            let admission =
                operation(cancel, self.http.admit(&request.source, Traffic::Bulk)).await??;
            let response = operation(
                cancel,
                self.whole_response(&request.source, request.allow_private, false, None),
            )
            .await??;
            admission.observe(&response);
            if response.status() == StatusCode::OK
                && identity_encoded(response.headers())
                && response
                    .content_length()
                    .is_some_and(|length| length <= SMALL_FILE)
            {
                return self
                    .stream(response, path, max_bytes, cancel, &mut report)
                    .await;
            }
        }
        let (probe, candidates) = self.discover_routes(request, cancel).await?;
        match probe {
            Probe::Whole(response, _admission) => {
                remove_checkpoint(&checkpoint_path).await?;
                self.stream(response, path, max_bytes, cancel, &mut report)
                    .await?;
            }
            Probe::RetryWhole { open_range, local } => {
                remove_checkpoint(&checkpoint_path).await?;
                let admission =
                    operation(cancel, self.http.admit(&request.source, Traffic::Bulk)).await??;
                let response = operation(
                    cancel,
                    self.whole_response(&request.source, request.allow_private, open_range, local),
                )
                .await??;
                admission.observe(&response);
                self.stream(response, path, max_bytes, cancel, &mut report)
                    .await?;
            }
            Probe::Ranges { source, total } => {
                ensure!(
                    total <= max_bytes,
                    "the file exceeds the download byte limit"
                );
                drop(permit);
                let mut sources = vec![source];
                for (source, length) in candidates {
                    if length == total
                        && (request.expected_sha256.is_some()
                            || (sources[0].url == source.url
                                && sources[0].validator == source.validator))
                        && !sources
                            .iter()
                            .any(|known| known.url == source.url && known.local == source.local)
                    {
                        sources.push(source);
                    }
                }
                let resource = &sources[0];
                let identity = request
                    .expected_sha256
                    .clone()
                    .unwrap_or_else(|| {
                        sha256(format!("{}\n{}", resource.url, resource.validator).as_bytes())
                    })
                    .to_ascii_lowercase();
                let block_size = request
                    .performance
                    .block_size()
                    .max(total.div_ceil(MAX_BLOCKS));
                let ultra_fast = request.performance == Performance::UltraFast;
                self.download_ranges(
                    RangeJob {
                        path: path.to_owned(),
                        checkpoint_path,
                        identity,
                        total,
                        block_size,
                        sources,
                        allow_private: request.allow_private,
                        range_traffic: if ultra_fast {
                            Traffic::UltraRange
                        } else {
                            Traffic::Bulk
                        },
                        max_workers: if ultra_fast {
                            ULTRA_RANGE_LIMIT
                        } else {
                            request.performance.connections()
                        },
                        initial_workers: request.performance.initial_connections(),
                        generation,
                    },
                    cancel,
                    &mut report,
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn discover_routes(
        &self,
        request: &DownloadRequest,
        cancel: &CancellationToken,
    ) -> Result<(Probe, Vec<(Source, u64)>)> {
        if request.mirrors.is_empty() && request.bind_addresses.is_empty() {
            return Ok((
                self.probe(&request.source, request.allow_private, None, cancel)
                    .await?,
                Vec::new(),
            ));
        }
        let interfaces: Vec<_> = if request.bind_addresses.is_empty() {
            vec![None]
        } else {
            request.bind_addresses.iter().copied().map(Some).collect()
        };
        let mut tasks = JoinSet::new();
        for (index, source) in std::iter::once(&request.source)
            .chain(&request.mirrors)
            .enumerate()
        {
            for &local in &interfaces {
                let source = source.clone();
                let worker = self.clone();
                let private = request.allow_private;
                let cancel = cancel.clone();
                tasks.spawn(async move {
                    (index, worker.probe(&source, private, local, &cancel).await)
                });
            }
        }
        let candidate = async {
            let mut sources = Vec::new();
            let mut whole_file = None;
            let mut primary_error = None;
            let mut grace = None;
            while !tasks.is_empty() {
                let item = if let Some(deadline) = grace {
                    match tokio::time::timeout_at(deadline, tasks.join_next()).await {
                        Ok(item) => item,
                        Err(_) => break,
                    }
                } else {
                    tasks.join_next().await
                };
                let Some(item) = item else {
                    break;
                };
                match item? {
                    (index, Ok(Probe::Ranges { source, total })) => {
                        sources.push((index, source, total));
                        grace.get_or_insert(
                            tokio::time::Instant::now() + Duration::from_millis(700),
                        );
                    }
                    (0, Ok(probe)) if whole_file.is_none() => {
                        whole_file = Some(probe);
                        grace.get_or_insert(
                            tokio::time::Instant::now() + Duration::from_millis(700),
                        );
                    }
                    (0, Err(error)) => {
                        primary_error.get_or_insert(error);
                    }
                    _ => (),
                }
            }
            sources.sort_by_key(|(index, _, _)| *index);
            if let Some((_, source, total)) = sources.first().cloned() {
                return Ok((
                    Probe::Ranges { source, total },
                    sources.into_iter().map(|(_, s, n)| (s, n)).collect(),
                ));
            }
            let probe = whole_file.ok_or_else(|| {
                primary_error.unwrap_or_else(|| anyhow::anyhow!("no usable download route"))
            })?;
            Ok((probe, Vec::new()))
        };
        operation(cancel, candidate).await?
    }

    async fn probe(
        &self,
        url: &Url,
        allow_private: bool,
        local: Option<IpAddr>,
        cancel: &CancellationToken,
    ) -> Result<Probe> {
        let admission = operation(cancel, self.http.admit(url, Traffic::Bulk)).await??;
        let client = self.http.route(url, allow_private, local)?;
        let builder = identity_request(&client, url).header(header::RANGE, "bytes=0-0");
        let response = operation(cancel, send(builder)).await??;
        let peer = response.remote_addr().map(|addr| addr.ip());
        if admission.observe(&response).is_some() {
            let key = tuning::RouteKey::new(response.url(), local, peer, allow_private);
            self.warm_starts
                .lock()
                .unwrap()
                .rate_limited(key, Instant::now());
        }
        match response.status() {
            StatusCode::OK => Ok(Probe::Whole(response, admission)),
            StatusCode::PARTIAL_CONTENT => {
                require_identity(&response)?;
                let Some(ContentRange {
                    start: 0,
                    end: 0,
                    total: Some(total),
                }) = ContentRange::read(&response)
                else {
                    return Ok(Probe::RetryWhole {
                        open_range: false,
                        local,
                    });
                };
                let Some(validator) = strong_validator(response.headers()) else {
                    return Ok(Probe::RetryWhole {
                        open_range: true,
                        local,
                    });
                };
                let url = response.url().clone();
                // Date-based If-Range is not universally implemented. Check the
                // server honors it before launching workers or creating a checkpoint.
                if !validator.starts_with('"') {
                    drop(response);
                    let client = self.http.route(&url, allow_private, local)?;
                    let request = identity_request(&client, &url)
                        .header(header::RANGE, "bytes=0-0")
                        .header(header::IF_RANGE, &validator);
                    let conditional = operation(cancel, send(request)).await??;
                    if admission.observe(&conditional).is_some() {
                        let key = tuning::RouteKey::new(
                            conditional.url(),
                            local,
                            conditional.remote_addr().map(|addr| addr.ip()),
                            allow_private,
                        );
                        self.warm_starts
                            .lock()
                            .unwrap()
                            .rate_limited(key, Instant::now());
                    }
                    if conditional.status() == StatusCode::OK {
                        return Ok(Probe::Whole(conditional, admission));
                    }
                    if conditional.status() != StatusCode::PARTIAL_CONTENT
                        || conditional.url() != &url
                        || strong_validator(conditional.headers()).as_ref() != Some(&validator)
                        || ContentRange::read(&conditional)
                            != Some(ContentRange {
                                start: 0,
                                end: 0,
                                total: Some(total),
                            })
                    {
                        return Ok(Probe::RetryWhole {
                            open_range: true,
                            local,
                        });
                    }
                    require_identity(&conditional)?;
                }
                Ok(Probe::Ranges {
                    source: Source {
                        url,
                        validator,
                        local,
                        peer,
                        stats: Arc::default(),
                    },
                    total,
                })
            }
            StatusCode::RANGE_NOT_SATISFIABLE | StatusCode::BAD_REQUEST => Ok(Probe::RetryWhole {
                open_range: false,
                local,
            }),
            _ => bail!("server returned HTTP {}", response.status().as_u16()),
        }
    }

    async fn whole_response(
        &self,
        url: &Url,
        allow_private: bool,
        open_range: bool,
        local: Option<IpAddr>,
    ) -> Result<Response> {
        let client = self.http.route(url, allow_private, local)?;
        let request = || identity_request(&client, url);
        if open_range {
            // Some media CDNs serve range requests reliably but stall plain GETs.
            // Without a strong validator all bytes must come from this one response.
            let response = send(request().header(header::RANGE, "bytes=0-")).await?;
            if !matches!(
                response.status(),
                StatusCode::BAD_REQUEST | StatusCode::RANGE_NOT_SATISFIABLE
            ) {
                return Ok(response);
            }
        }
        send(request()).await
    }

    async fn stream(
        &self,
        response: Response,
        path: &Path,
        max_bytes: u64,
        cancel: &CancellationToken,
        report: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<()> {
        let mut response = checked(response)?;
        require_identity(&response)?;
        let total = match response.status() {
            StatusCode::OK => response.content_length(),
            StatusCode::PARTIAL_CONTENT => {
                let Some(ContentRange {
                    start,
                    end,
                    total: Some(size),
                }) = ContentRange::read(&response)
                else {
                    bail!("missing or invalid complete byte range");
                };
                ensure!(
                    start == 0
                        && end == size - 1
                        && response.content_length().is_none_or(|v| v == size),
                    "server returned a partial file for the whole download"
                );
                Some(size)
            }
            _ => bail!("whole download requires a complete response"),
        };
        ensure!(
            total.is_none_or(|length| length <= max_bytes),
            "the file exceeds the download byte limit"
        );
        let mut file = File::create(path).await?;
        let mut received = 0;
        let mut last_update = Instant::now();
        report(0, total);
        while let Some(chunk) = next_chunk(cancel, &mut response).await? {
            received += chunk.len() as u64;
            ensure!(
                received <= max_bytes,
                "the file exceeds the download byte limit"
            );
            write_chunk(&self.http, &mut file, &chunk, cancel).await?;
            if last_update.elapsed() >= Duration::from_millis(140) {
                report(received, total);
                last_update = Instant::now();
            }
        }
        ensure!(
            total.is_none_or(|length| length == received),
            "the server truncated the response"
        );
        file.sync_all().await?;
        report(received, Some(total.unwrap_or(received)));
        Ok(())
    }
}

struct RangeJob {
    path: PathBuf,
    checkpoint_path: PathBuf,
    identity: String,
    total: u64,
    block_size: u64,
    sources: Vec<Source>,
    allow_private: bool,
    range_traffic: Traffic,
    max_workers: usize,
    initial_workers: usize,
    generation: u64,
}

fn strong_validator(headers: &header::HeaderMap) -> Option<String> {
    if headers.contains_key(header::ETAG) {
        return strong_etag(headers).map(str::to_owned);
    }
    // RFC 9110 §8.8.2.2. Use a conservative margin between the server's clocks.
    let date = |name| {
        let mut values = headers.get_all(name).iter();
        let value = httpdate::parse_http_date(values.next()?.to_str().ok()?).ok()?;
        values.next().is_none().then_some(value)
    };
    let modified = date(header::LAST_MODIFIED)?;
    let age = date(header::DATE)?.duration_since(modified).ok()?;
    (age >= Duration::from_secs(60)).then(|| httpdate::fmt_http_date(modified))
}

fn identity_request(client: &Client, url: &Url) -> RequestBuilder {
    let mut builder = client
        .get(url.clone())
        .header(header::ACCEPT_ENCODING, "identity");
    if crate::bilibili::media_host(url) {
        builder = builder.header(header::REFERER, crate::bilibili::SITE_ORIGIN);
    }
    if url.scheme() == "https"
        && url.host_str() == Some("www.googleapis.com")
        && (url.path().starts_with("/drive/v3/") || url.path().starts_with("/download/drive/v3/"))
        && let Ok(token) = std::env::var("UFD_GOOGLE_DRIVE_TOKEN")
    {
        builder = builder.bearer_auth(token);
    }
    builder
}

fn require_identity(response: &Response) -> Result<()> {
    crate::discovery::require_file_url(response.url())?;
    ensure!(
        identity_encoded(response.headers()),
        "the server returned a different content encoding"
    );
    Ok(())
}

async fn write_chunk(
    http: &Http,
    file: &mut File,
    data: &[u8],
    cancel: &CancellationToken,
) -> Result<()> {
    for slice in data.chunks(TRANSFER_CHUNK) {
        let _reservation = operation(cancel, http.buffer(slice.len())).await??;
        file.write_all(slice).await?;
    }
    Ok(())
}

async fn remove_checkpoint(path: &Path) -> Result<()> {
    if let Err(error) = fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(())
}
