use crate::{
    DownloadRequest, Performance,
    cancel::operation,
    net::{
        ContentRange, Http, MAX_ATTEMPTS, Permit, TRANSFER_CHUNK, Traffic, ULTRA_RANGE_LIMIT,
        backoff, checked, identity_encoded, next_chunk, retry_read, retryable, send, status_error,
        strong_etag,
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
    io::{AsyncWriteExt, BufWriter},
    sync::Semaphore,
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;
use url::Url;

mod encoded;
mod focus;
mod history;
mod live;
mod origin;
mod ranges;
#[cfg(test)]
mod tests;
mod tuning;
mod zip;
pub(crate) use tuning::LaneTuning;

const DEFAULT_LIMIT: u64 = 4 * 1024 * 1024 * 1024 * 1024;
const MAX_BLOCKS: u64 = 8192;

#[derive(Clone)]
struct Source {
    url: Url,
    // Only a trusted final digest permits combining responses without If-Range.
    validator: Option<String>,
    local: Option<IpAddr>,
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
    Ranges { source: Source, total: u64 },
    Whole(Box<Whole>),
}

struct Whole {
    url: Url,
    local: Option<IpAddr>,
    open_range: bool,
    expected_length: Option<u64>,
    ready: Option<(Response, Permit)>,
}

impl Whole {
    fn initial(url: &Url, local: Option<IpAddr>, response: Response, permit: Permit) -> Box<Self> {
        Box::new(Self {
            url: url.clone(),
            local,
            open_range: false,
            expected_length: None,
            ready: Some((response, permit)),
        })
    }
}

#[derive(Clone)]
pub(crate) struct Transfer {
    http: Http,
    slots: Arc<Semaphore>,
    warm_starts: Arc<Mutex<tuning::WarmStarts>>,
    origins: origin::Origins,
    streams: live::Streams,
    pub(crate) live_task: Option<(String, crate::ScanPolicy)>,
    pub(crate) history: Option<crate::Store>,
    pub(crate) insights: Option<Arc<Mutex<Option<crate::TransferInsights>>>>,
}

impl Transfer {
    pub fn new(http: Http) -> Self {
        Self {
            http,
            slots: Arc::new(Semaphore::new(ULTRA_RANGE_LIMIT)),
            warm_starts: Arc::default(),
            origins: origin::Origins::default(),
            streams: Default::default(),
            live_task: None,
            insights: None,
            history: None,
        }
    }

    fn observe_transfer(&self, stats: crate::TransferInsights) {
        if let Some(slot) = &self.insights {
            *slot.lock().unwrap() = Some(stats);
        }
    }

    pub(crate) fn within(&self, http: Http) -> Self {
        Self {
            http,
            slots: self.slots.clone(),
            warm_starts: self.warm_starts.clone(),
            origins: self.origins.clone(),
            streams: self.streams.clone(),
            live_task: self.live_task.clone(),
            insights: self.insights.clone(),
            history: self.history.clone(),
        }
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
        let (mut response, _admission) = retry_read(cancel, || async {
            let admission = self.http.admit(url, Traffic::Interactive).await?;
            let client = self.http.client(url, allow_private)?;
            let request = identity_request(client, url)
                .header(header::RANGE, format!("bytes=0-{}", limit - 1));
            let mut response = send(request).await?;
            admission.observe(&response);
            if matches!(
                response.status(),
                StatusCode::BAD_REQUEST | StatusCode::RANGE_NOT_SATISFIABLE
            ) {
                drop(response);
                response = send(identity_request(client, url)).await?;
                admission.observe(&response);
            }
            Ok((checked(response)?, admission))
        })
        .await?;
        require_file_type(url, &response)?;
        require_identity(&response)?;
        let ranged = response.status() == StatusCode::PARTIAL_CONTENT;
        let (expected, total) = if ranged {
            let ContentRange { start, end, total } =
                ContentRange::read(&response).context("invalid preview Content-Range")?;
            ensure!(
                start == 0
                    && end < limit
                    && response.content_length().is_none_or(|size| size == end + 1),
                "the server returned a different preview range"
            );
            (Some(end + 1), total)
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
        Ok(total.map_or(ranged || received == limit, |bytes| received < bytes))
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
        if path.exists() {
            ensure_regular_file(path)?;
        }
        let permit = operation(cancel, self.slots.acquire()).await??;
        let (probe, candidates) = self.discover_routes(request, cancel).await?;
        let whole = match probe {
            Probe::Whole(whole) => {
                self.observe_transfer(crate::TransferInsights {
                    sources: 1,
                    peak_tasks: 1,
                    ..Default::default()
                });
                whole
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
                let identity = match &request.expected_sha256 {
                    Some(hash) => hash.to_ascii_lowercase(),
                    None => {
                        let validator = resource
                            .validator
                            .as_deref()
                            .context("missing range validator")?;
                        sha256(format!("{}\n{validator}", resource.url).as_bytes())
                    }
                };
                let block_size = initial_block_size(request.performance, total);
                let ultra_fast = request.performance == Performance::UltraFast;
                let Some(whole) = self
                    .download_ranges(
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
                        },
                        cancel,
                        &mut report,
                    )
                    .await?
                else {
                    return Ok(());
                };
                whole
            }
        };
        self.download_whole(whole, request, path, cancel, &mut report)
            .await
    }

    async fn discover_routes(
        &self,
        request: &DownloadRequest,
        cancel: &CancellationToken,
    ) -> Result<(Probe, Vec<(Source, u64)>)> {
        if request.mirrors.is_empty() && request.bind_addresses.is_empty() {
            return Ok((
                self.probe(
                    &request.source,
                    request.allow_private,
                    None,
                    request.expected_sha256.is_some(),
                    cancel,
                )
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
                let trusted = request.expected_sha256.is_some();
                let cancel = cancel.clone();
                tasks.spawn(async move {
                    (
                        index,
                        worker
                            .probe(&source, private, local, trusted, &cancel)
                            .await,
                    )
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
                    (index, Ok(probe))
                        if whole_file.as_ref().is_none_or(|(best, _)| index < *best) =>
                    {
                        whole_file = Some((index, probe));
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
            let (_, probe) = whole_file.ok_or_else(|| {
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
        trusted: bool,
        cancel: &CancellationToken,
    ) -> Result<Probe> {
        retry_read(cancel, || {
            self.probe_once(url, allow_private, local, trusted, cancel)
        })
        .await
    }

    async fn probe_once(
        &self,
        url: &Url,
        allow_private: bool,
        local: Option<IpAddr>,
        trusted: bool,
        cancel: &CancellationToken,
    ) -> Result<Probe> {
        let whole = |open_range, expected_length| {
            Probe::Whole(Box::new(Whole {
                url: url.clone(),
                local,
                open_range,
                expected_length,
                ready: None,
            }))
        };
        let admission = operation(cancel, self.http.admit(url, Traffic::Bulk)).await??;
        let client = self.http.route(url, allow_private, local)?;
        let builder = identity_request(&client, url).header(header::RANGE, "bytes=0-0");
        let response = operation(cancel, send(builder)).await??;
        if admission.observe(&response).is_some() {
            let key = tuning::RouteKey::new(response.url(), local, allow_private);
            self.warm_starts
                .lock()
                .unwrap()
                .rate_limited(key, Instant::now());
        }
        require_file_type(url, &response)?;
        match response.status() {
            StatusCode::OK => Ok(Probe::Whole(Whole::initial(
                url, local, response, admission,
            ))),
            StatusCode::PARTIAL_CONTENT => {
                crate::discovery::require_file_url(response.url())?;
                // A compressed range cannot be indexed by decoded byte offsets.
                if !identity_encoded(response.headers()) {
                    crate::net::encoding(response.headers())?;
                    return Ok(whole(false, None));
                }
                let Some(ContentRange {
                    start: 0,
                    end: 0,
                    total: Some(total),
                }) = ContentRange::read(&response)
                else {
                    return Ok(whole(false, None));
                };
                if total == 1 {
                    return Ok(Probe::Whole(Whole::initial(
                        url, local, response, admission,
                    )));
                }
                let validator = strong_validator(response.headers());
                if validator.is_none() && !trusted {
                    return Ok(whole(true, Some(total)));
                }
                let url = response.url().clone();
                // Date-based If-Range is not universally implemented. Check the
                // server honors it before launching workers or creating a checkpoint.
                if let Some(date) = validator.as_deref().filter(|v| !v.starts_with('"')) {
                    drop(response);
                    let client = self.http.route(&url, allow_private, local)?;
                    let request = identity_request(&client, &url)
                        .header(header::RANGE, "bytes=0-0")
                        .header(header::IF_RANGE, date);
                    let conditional = operation(cancel, send(request)).await??;
                    if admission.observe(&conditional).is_some() {
                        let key = tuning::RouteKey::new(conditional.url(), local, allow_private);
                        self.warm_starts
                            .lock()
                            .unwrap()
                            .rate_limited(key, Instant::now());
                    }
                    if conditional.status() == StatusCode::OK {
                        let mut full = Whole::initial(&url, local, conditional, admission);
                        full.expected_length = Some(total);
                        return Ok(Probe::Whole(full));
                    }
                    if conditional.status().is_server_error()
                        || conditional.status() == StatusCode::TOO_MANY_REQUESTS
                    {
                        return Err(status_error(&conditional));
                    }
                    if conditional.status() != StatusCode::PARTIAL_CONTENT
                        || conditional.url() != &url
                        || strong_validator(conditional.headers()) != validator
                        || ContentRange::read(&conditional)
                            != Some(ContentRange {
                                start: 0,
                                end: 0,
                                total: Some(total),
                            })
                    {
                        return Ok(whole(true, Some(total)));
                    }
                    require_identity(&conditional)?;
                }
                Ok(Probe::Ranges {
                    source: Source {
                        url,
                        validator,
                        local,
                        stats: Arc::default(),
                    },
                    total,
                })
            }
            StatusCode::RANGE_NOT_SATISFIABLE | StatusCode::BAD_REQUEST => Ok(whole(false, None)),
            _ => Err(status_error(&response)),
        }
    }

    async fn download_whole(
        &self,
        mut whole: Box<Whole>,
        request: &DownloadRequest,
        path: &Path,
        cancel: &CancellationToken,
        report: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<()> {
        let max_bytes = request.max_bytes.unwrap_or(DEFAULT_LIMIT);
        let mut attempt = 0;
        loop {
            let result = async {
                let (response, _permit) = match whole.ready.take() {
                    Some(ready) => ready,
                    None => {
                        self.whole_response(&mut whole, request.allow_private, cancel)
                            .await?
                    }
                };
                if !response.status().is_success() {
                    return Err(status_error(&response));
                }
                require_file_type(&whole.url, &response)?;
                self.stream(
                    response,
                    path,
                    max_bytes,
                    &mut whole.expected_length,
                    cancel,
                    report,
                )
                .await
            }
            .await;
            match result {
                Err(error) if attempt + 1 < MAX_ATTEMPTS && retryable(&error) => {
                    // A new response replaces the previous one in full, never append
                    // unvalidated bytes across responses.
                    backoff(cancel, attempt).await?;
                    attempt += 1;
                }
                result => return result,
            }
        }
    }

    async fn whole_response(
        &self,
        whole: &mut Whole,
        allow_private: bool,
        cancel: &CancellationToken,
    ) -> Result<(Response, Permit)> {
        let client = self.http.route(&whole.url, allow_private, whole.local)?;
        loop {
            let permit = operation(cancel, self.http.admit(&whole.url, Traffic::Bulk)).await??;
            let mut request = identity_request(&client, &whole.url);
            if whole.open_range {
                request = request.header(header::RANGE, "bytes=0-");
            }
            let response = operation(cancel, send(request)).await??;
            permit.observe(&response);
            // Some CDNs cap open-ended requests but serve a complete plain GET.
            if whole.open_range
                && (matches!(
                    response.status(),
                    StatusCode::BAD_REQUEST | StatusCode::RANGE_NOT_SATISFIABLE
                ) || (response.status() == StatusCode::PARTIAL_CONTENT
                    && !complete_range(&response)))
            {
                whole.open_range = false;
                continue;
            }
            return Ok((response, permit));
        }
    }

    async fn stream(
        &self,
        response: Response,
        path: &Path,
        max_bytes: u64,
        expected_length: &mut Option<u64>,
        cancel: &CancellationToken,
        report: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<()> {
        let mut response = response;
        crate::discovery::require_file_url(response.url())?;
        if !identity_encoded(response.headers()) {
            ensure!(
                response.status() == StatusCode::OK
                    && !response.headers().contains_key(header::CONTENT_RANGE),
                "encoded download requires a complete response"
            );
            let limit = expected_length.map_or(max_bytes, |size| size.min(max_bytes));
            let decoded =
                encoded::stream(&self.http, response, path, limit, cancel, report).await?;
            ensure!(
                expected_length.is_none_or(|n| n == decoded),
                "decoded response length changed"
            );
            report(decoded, Some(decoded));
            return Ok(());
        }
        let total = match response.status() {
            StatusCode::OK if !response.headers().contains_key(header::CONTENT_RANGE) => {
                response.content_length()
            }
            StatusCode::PARTIAL_CONTENT if complete_range(&response) => {
                ContentRange::read(&response).and_then(|range| range.total)
            }
            _ => bail!("whole download requires a complete response"),
        };
        // A plain GET may omit its length or report a shorter success after a failed
        // range. Never lose the known representation size on retries or fallback.
        if let Some(length) = total {
            ensure!(
                expected_length.is_none_or(|n| n == length),
                "the remote file length changed"
            );
            *expected_length = Some(length);
        }
        let total = *expected_length;
        ensure!(
            total.is_none_or(|length| length <= max_bytes),
            "the file exceeds the download byte limit"
        );
        remove_checkpoint(&path.with_extension("checkpoint.json")).await?;
        let _reservation = operation(cancel, self.http.buffer(TRANSFER_CHUNK)).await??;
        let mut file = BufWriter::with_capacity(TRANSFER_CHUNK, File::create(path).await?);
        let mut received = 0;
        let mut last_update = Instant::now();
        report(0, total);
        let result = async {
            while let Some(chunk) = next_chunk(cancel, &mut response).await? {
                received += chunk.len() as u64;
                ensure!(
                    received <= max_bytes && total.is_none_or(|length| received <= length),
                    "the file exceeds the expected length or download byte limit"
                );
                file.write_all(&chunk).await?;
                if last_update.elapsed() >= Duration::from_millis(140) {
                    report(received, total);
                    last_update = Instant::now();
                }
            }
            if total.is_some_and(|length| length != received) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "the server truncated the response",
                )
                .into());
            }
            file.flush().await?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        file.get_mut().flush().await?;
        result?;
        file.get_mut().sync_all().await?;
        report(received, Some(total.unwrap_or(received)));
        Ok(())
    }
}

fn initial_block_size(performance: Performance, total: u64) -> u64 {
    let target = performance.block_size();
    if performance == Performance::UltraFast {
        // Preserve long ranges for sustained transfers, but let medium-sized
        // files fill the initial lanes without creating tiny requests.
        const ALIGN: u64 = 256 * 1024;
        const MIN: u64 = 2 * 1024 * 1024;
        let lanes = performance.initial_connections() as u64;
        if total < target * lanes {
            return total.div_ceil(lanes * ALIGN).saturating_mul(ALIGN).max(MIN);
        }
    }
    target.max(total.div_ceil(MAX_BLOCKS))
}

fn complete_range(response: &Response) -> bool {
    ContentRange::read(response).is_some_and(|range| {
        range.start == 0
            && range.total == Some(range.end + 1)
            && response.content_length().is_none_or(|v| v == range.end + 1)
    })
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

fn require_file_type(requested: &Url, response: &Response) -> Result<()> {
    // Login and error pages sometimes report 200 after a redirect. An explicit
    // HTML download or a server-provided attachment remains a valid response.
    ensure!(
        !response.status().is_success()
            || !crate::discovery::inline_html(response.headers())
            || !(crate::discovery::direct_extension(requested.path())
                || crate::discovery::direct_extension(response.url().path())),
        "the server returned a web page instead of the requested file"
    );
    Ok(())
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
