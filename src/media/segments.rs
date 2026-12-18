use super::Segment;
use crate::{
    DownloadRequest,
    cancel::operation,
    net::{
        ContentRange, Http, MAX_ATTEMPTS, TRANSFER_CHUNK, Traffic, backoff, checked,
        identity_encoded, next_chunk, retryable, send, strong_etag,
    },
    storage::{hash_span, read_json, sha256, write_json},
    transfer::LaneTuning,
};
use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use reqwest::{Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    io::{ErrorKind, SeekFrom},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    fs::File,
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::{OwnedSemaphorePermit, mpsc},
    task::JoinSet,
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

const DEFAULT_LIMIT: u64 = 256 * 1024 * 1024 * 1024;

pub(super) enum TrackBudget<'a> {
    Serial(u64),
    Parallel {
        received: &'a Mutex<[u64; 2]>,
        index: usize,
    },
}

impl TrackBudget<'_> {
    fn prior(&self) -> u64 {
        match self {
            Self::Serial(bytes) => *bytes,
            Self::Parallel { .. } => 0,
        }
    }

    fn update(&self, bytes: u64, limit: u64) -> Result<()> {
        if let Self::Parallel { received, index } = self {
            let mut received = received.lock().unwrap();
            ensure!(
                bytes <= limit - received[1 - index],
                "media tracks exceed the download byte budget"
            );
            received[*index] = bytes;
        }
        Ok(())
    }
}

// Segment sizes and completion order vary. Compare complete, ordered
// bytes over at least one queue of pieces, ignoring the restored prefix
// and discarded attempts. Shrink by draining, never by cancelling a body.
struct Prefetch {
    tuning: LaneTuning,
    limit: usize,
    maximum: usize,
    start: Instant,
    bytes: u64,
    pieces: usize,
    cooldown: Instant,
}

impl Prefetch {
    fn new(maximum: usize, now: Instant) -> Self {
        Self {
            tuning: LaneTuning::for_segments(now),
            limit: maximum,
            maximum,
            start: now,
            bytes: 0,
            pieces: 0,
            cooldown: now,
        }
    }

    fn reset(&mut self, now: Instant) {
        self.start = now;
        self.bytes = 0;
        self.pieces = 0;
    }

    fn throttled(&mut self, now: Instant) {
        if now >= self.cooldown {
            self.limit = self.limit.saturating_sub(1).max(1);
        }
        self.tuning.rate_limited(now);
        self.cooldown = now + Duration::from_secs(8);
        self.reset(now);
    }

    fn committed(&mut self, n: u64, depth: usize, now: Instant) {
        if now < self.cooldown || depth != self.limit {
            self.reset(now);
            return;
        }
        self.pieces += 1;
        self.bytes += n;
        let elapsed = now.duration_since(self.start);
        if self.pieces >= self.limit && elapsed >= self.tuning.window(self.limit) {
            let rate = self.bytes as f64 / elapsed.as_secs_f64();
            self.limit = self.tuning.sample(self.limit, 1, self.maximum, rate, now);
            self.reset(now);
        }
    }
}

struct Incoming {
    reader: mpsc::Receiver<(Bytes, OwnedSemaphorePermit)>,
    head: CancellationToken,
    worker: AbortOnDropHandle<Result<Option<Validator>>>,
}

impl Incoming {
    fn start(
        http: &Http,
        segment: &Segment,
        private: bool,
        budget: u64,
        cancel: &CancellationToken,
    ) -> Self {
        let (writer, reader) = mpsc::channel(1);
        let http = http.clone();
        let segment = segment.clone();
        let head = CancellationToken::new();
        let promote = head.clone();
        let cancel = cancel.clone();
        let task = tokio::spawn(async move {
            fetch(&http, &segment, private, budget, writer, promote, &cancel).await
        });
        Self {
            reader,
            head,
            worker: AbortOnDropHandle::new(task),
        }
    }
}

async fn fetch(
    http: &Http,
    part: &Segment,
    private: bool,
    budget: u64,
    writer: mpsc::Sender<(Bytes, OwnedSemaphorePermit)>,
    head: CancellationToken,
    cancel: &CancellationToken,
) -> Result<Option<Validator>> {
    let permit = tokio::select! {
        biased;
        _ = head.cancelled() => http.admit(&part.url, Traffic::Interactive).await?,
        permit = http.admit(&part.url, Traffic::Bulk) => permit?,
    };
    let mut request = http
        .client(&part.url, private)?
        .get(part.url.clone())
        .header(header::ACCEPT_ENCODING, "identity");
    if let Some((start, end)) = part.range {
        request = request.header(header::RANGE, format!("bytes={start}-{end}"));
    }
    let response = operation(cancel, send(request)).await??;
    permit.observe(&response);
    let mut response = checked(response)?;
    ensure!(
        !crate::discovery::inline_html(response.headers()),
        "a web page was returned for a media segment"
    );
    let validator = Validator::from_response(&response);
    ensure!(
        identity_encoded(response.headers()),
        "unexpected media content encoding"
    );
    let expected = if let Some((start, end)) = part.range {
        let exact = response.status() == StatusCode::PARTIAL_CONTENT
            && ContentRange::read(&response)
                .is_some_and(|range| (range.start, range.end) == (start, end));
        let whole = response.status() == StatusCode::OK
            && start == 0
            && !response.headers().contains_key(header::CONTENT_RANGE)
            && response
                .content_length()
                .is_some_and(|n| Some(n) == end.checked_add(1));
        ensure!(exact || whole, "unexpected media byte range");
        let length = end
            .checked_sub(start)
            .and_then(|v| v.checked_add(1))
            .context("invalid media range")?;
        ensure!(
            response.content_length().is_none_or(|v| v == length),
            "incorrect media range length"
        );
        Some(length)
    } else {
        ensure!(
            response.status() == StatusCode::OK
                && !response.headers().contains_key(header::CONTENT_RANGE),
            "media segment requires a complete response"
        );
        response.content_length()
    };
    ensure!(
        expected.is_none_or(|size| size <= budget),
        "media segment exceeds the remaining byte budget"
    );
    let mut bytes = 0u64;
    while let Some(chunk) = next_chunk(cancel, &mut response).await? {
        bytes = bytes
            .checked_add(chunk.len() as u64)
            .context("media segment size overflow")?;
        ensure!(
            bytes <= expected.unwrap_or(budget),
            "media segment exceeds its expected size"
        );
        for start in (0..chunk.len()).step_by(TRANSFER_CHUNK) {
            let slice = chunk.slice(start..(start + TRANSFER_CHUNK).min(chunk.len()));
            let reservation = operation(cancel, http.buffer(slice.len())).await??;
            operation(cancel, writer.send((slice, reservation)))
                .await?
                .context("media receiver closed")?;
        }
    }
    if bytes == 0 || expected.is_some_and(|n| n != bytes) {
        return Err(
            std::io::Error::new(ErrorKind::UnexpectedEof, "truncated media segment").into(),
        );
    }
    Ok(validator)
}

#[derive(Deserialize, Serialize, Eq, PartialEq)]
struct Validator {
    location: String,
    etag: String,
}

impl Validator {
    fn from_response(response: &Response) -> Option<Self> {
        let tag = strong_etag(response.headers())?;
        if tag.len() > 512 {
            return None;
        }
        Some(Self {
            location: sha256(response.url().as_str().as_bytes()),
            etag: tag.to_owned(),
        })
    }
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    end: u64,
    sha256: String,
    validator: Option<Validator>,
}

#[derive(Deserialize, Serialize)]
struct Journal {
    identity: String,
    receipts: Vec<Receipt>,
}

async fn still_current(http: Http, segment: Segment, private: bool, validator: &Validator) -> bool {
    let check = async {
        let permit = http.admit(&segment.url, Traffic::Bulk).await.ok()?;
        let response = send(
            http.client(&segment.url, private)
                .ok()?
                .head(segment.url)
                .header(header::ACCEPT_ENCODING, "identity"),
        )
        .await
        .ok()?;
        permit.observe(&response);
        (response.status() == StatusCode::OK && identity_encoded(response.headers()))
            .then(|| Validator::from_response(&response))
            .flatten()
    };
    tokio::time::timeout(Duration::from_secs(4), check)
        .await
        .ok()
        .flatten()
        .as_ref()
        == Some(validator)
}

async fn verified_prefix(
    http: &Http,
    request: &DownloadRequest,
    segments: &[Segment],
    output: &mut File,
    journal: &mut Journal,
    limit: u64,
    cancel: &CancellationToken,
) -> Result<u64> {
    let actual = output.metadata().await?.len().min(limit);
    let mut end = 0;
    let mut verified = 0;
    'resume: for (parts, receipts) in segments.chunks(8).zip(journal.receipts.chunks(8)) {
        let mut tasks = JoinSet::new();
        for (i, (segment, receipt)) in parts.iter().zip(receipts).enumerate() {
            let Some(validator) = &receipt.validator else {
                break;
            };
            let validator = Validator {
                etag: validator.etag.clone(),
                location: validator.location.clone(),
            };
            let segment = segment.clone();
            let http = http.clone();
            let private = request.allow_private;
            tasks
                .spawn(async move { (i, still_current(http, segment, private, &validator).await) });
        }
        let mut good = [false; 8];
        while let Some(result) = operation(cancel, tasks.join_next()).await? {
            let (i, matches) = result?;
            good[i] = matches;
        }
        for (i, receipt) in receipts.iter().enumerate() {
            if !good[i]
                || receipt.end <= end
                || receipt.end > actual
                || hash_span(output, end, receipt.end - end, cancel).await? != receipt.sha256
            {
                break 'resume;
            }
            end = receipt.end;
            verified += 1;
        }
    }
    journal.receipts.truncate(verified);
    Ok(end)
}

// Only this future writes to disk. Each prefetch can queue one shared Bytes slice.
pub(super) async fn write_track(
    http: &Http,
    request: &DownloadRequest,
    segments: Vec<Segment>,
    path: &Path,
    budget: TrackBudget<'_>,
    cancel: &CancellationToken,
    progress: &mut impl FnMut(u64, Option<u64>),
) -> Result<u64> {
    let limit = request.max_bytes.unwrap_or(DEFAULT_LIMIT);
    let prior = budget.prior();
    let journal_path = path.with_extension("segments.json");
    let identity = sha256(&serde_json::to_vec(&segments)?);
    let mut journal = read_json::<Journal>(&journal_path)
        .ok()
        .filter(|j| j.identity == identity && j.receipts.len() <= segments.len())
        .unwrap_or(Journal {
            identity,
            receipts: Vec::new(),
        });
    let mut output = tokio::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .await?;
    let end = verified_prefix(
        http,
        request,
        &segments,
        &mut output,
        &mut journal,
        limit - prior,
        cancel,
    )
    .await?;
    budget.update(end, limit)?;
    output.set_len(end).await?;
    output.seek(SeekFrom::Start(end)).await?;
    journal = save_journal(&journal_path, journal).await?;
    let mut bytes = prior + end;
    progress(bytes, None);
    let mut segments = segments.into_iter().skip(journal.receipts.len());
    let mut pending = VecDeque::new();
    let mut prefetch = Prefetch::new(request.performance.initial_connections(), Instant::now());
    let mut notified = Instant::now();
    let mut last_commit = Instant::now();
    let mut uncommitted = 0;
    loop {
        while pending.len() < prefetch.limit {
            let Some(part) = segments.next() else { break };
            let incoming =
                Incoming::start(http, &part, request.allow_private, limit - bytes, cancel);
            pending.push_back((part, incoming));
        }
        let Some((part, mut incoming)) = pending.pop_front() else {
            break;
        };
        let start = bytes;
        let mut retries = 0;
        loop {
            incoming.head.cancel();
            let mut digest = Sha256::new();
            while let Some((chunk, _reservation)) =
                operation(cancel, incoming.reader.recv()).await?
            {
                let length = chunk.len();
                ensure!(
                    length as u64 <= limit - bytes,
                    "media tracks exceed the download byte budget"
                );
                budget.update(bytes - prior + length as u64, limit)?;
                output.write_all(&chunk).await?;
                digest.update(chunk);
                bytes += length as u64;
                if notified.elapsed() >= Duration::from_millis(150) {
                    progress(bytes, None);
                    notified = Instant::now();
                }
            }
            match operation(cancel, incoming.worker).await?? {
                Ok(validator) => {
                    journal.receipts.push(Receipt {
                        end: bytes - prior,
                        sha256: hex::encode(digest.finalize()),
                        validator,
                    });
                    if segments.len() > 0 {
                        prefetch.committed(bytes - start, pending.len() + 1, Instant::now());
                    }
                    uncommitted += 1;
                    if uncommitted >= 4 || last_commit.elapsed() >= Duration::from_secs(2) {
                        output.sync_data().await?;
                        journal = save_journal(&journal_path, journal).await?;
                        last_commit = Instant::now();
                        uncommitted = 0;
                    }
                    break;
                }
                Err(e) if retries + 1 < MAX_ATTEMPTS && retryable(&e) => {
                    // Discard this attempt, including bytes already flushed by Tokio.
                    if bytes != start {
                        output.flush().await?;
                        output.set_len(start - prior).await?;
                        output.seek(SeekFrom::Start(start - prior)).await?;
                        bytes = start;
                        budget.update(bytes - prior, limit)?;
                        progress(bytes, None);
                    }
                    if matches!(
                        e.downcast_ref::<reqwest::Error>()
                            .and_then(reqwest::Error::status),
                        Some(StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE)
                    ) {
                        prefetch.throttled(Instant::now());
                    }
                    backoff(cancel, retries).await?;
                    retries += 1;
                    incoming =
                        Incoming::start(http, &part, request.allow_private, limit - bytes, cancel);
                }
                Err(e) => return Err(e),
            }
        }
    }
    output.sync_all().await?;
    save_journal(&journal_path, journal).await?;
    Ok(bytes)
}

async fn save_journal(path: &Path, journal: Journal) -> Result<Journal> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        write_json(&path, &journal)?;
        Ok(journal)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_ordered_segments_and_large_segments_find_the_same_peak() {
        let now = Instant::now();
        for scale in [1, 1024] {
            let mut prefetch = Prefetch::new(6, now);
            for (second, (size, expected)) in [
                (1000, 6),
                (400, 6),
                (400, 5),
                (550, 4),
                (800, 3),
                (1200, 2),
                (1350, 3),
            ]
            .into_iter()
            .enumerate()
            {
                let depth = prefetch.limit;
                let at = now + Duration::from_secs(second as u64 + 1);
                for _ in 0..depth {
                    prefetch.committed(size * scale, depth, at);
                }
                assert_eq!(prefetch.limit, expected);
                if second == 2 {
                    assert_eq!(prefetch.tuning.window(expected), Duration::from_millis(380));
                }
            }
        }
    }

    #[test]
    fn segment_prefetch_uses_ordered_goodput_and_drains_throttled_requests() {
        let now = Instant::now();
        let mut prefetch = Prefetch::new(4, now);
        let tick = |p: &mut Prefetch, bytes, second| {
            let depth = p.limit;
            for _ in 0..depth {
                p.committed(bytes, depth, now + Duration::from_secs(second));
            }
        };
        tick(&mut prefetch, 1000, 1);
        tick(&mut prefetch, 400, 2);
        assert_eq!(prefetch.limit, 4);
        tick(&mut prefetch, 400, 3);
        assert_eq!(prefetch.limit, 3);
        tick(&mut prefetch, 900, 4);
        assert_eq!(prefetch.limit, 2);
        tick(&mut prefetch, 900, 5);
        assert_eq!(prefetch.limit, 3);
        prefetch.throttled(now + Duration::from_secs(6));
        prefetch.throttled(now + Duration::from_secs(7));
        assert_eq!(prefetch.limit, 2, "coalesce a burst of 429 responses");
        tick(&mut prefetch, 3000, 8);
        assert_eq!(prefetch.limit, 2);
        tick(&mut prefetch, 3000, 16);
        assert_eq!(prefetch.limit, 3);
        tick(&mut prefetch, 3000, 17);
        assert_eq!(prefetch.limit, 4);
    }
}
