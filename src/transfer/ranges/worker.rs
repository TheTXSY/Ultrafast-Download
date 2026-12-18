use super::{Bounds, RangeWork, TailPermit};
use crate::{
    cancel::operation,
    net::{
        ContentRange, MAX_ATTEMPTS, Permit, TRANSFER_CHUNK, backoff, next_chunk, retryable, send,
        status_error,
    },
    transfer::{
        RangeJob, Source, Transfer, Whole, identity_request, require_file_type, require_identity,
        smooth_sample, strong_validator,
    },
};
use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, header};
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    io::{ErrorKind, SeekFrom},
    sync::atomic::Ordering,
    time::Instant,
};
use tokio::{
    fs::{File, OpenOptions},
    io::{AsyncSeekExt, AsyncWriteExt, BufWriter},
};
use tokio_util::sync::CancellationToken;

pub(super) enum BlockResult {
    Verified(Bounds, String),
    Whole(Box<Whole>),
}

// One writer and one digest per assignment, including any continuations.
// Only the scheduler can shorten the end, and only beyond reserved bytes.
struct Block<'a> {
    work: &'a RangeWork,
    output: BufWriter<File>,
    digest: Sha256,
    received: u64,
    write_failed: bool,
}

impl Transfer {
    pub(super) async fn fetch_block(
        &self,
        job: &RangeJob,
        work: &RangeWork,
        spare: Option<TailPermit>,
        cancel: &CancellationToken,
    ) -> Result<BlockResult> {
        let (_slot, first) = match spare {
            Some(spare) => (spare.slot, Some((spare.route, spare.admission))),
            None => (
                operation(cancel, self.slots.clone().acquire_owned()).await??,
                None,
            ),
        };
        let _reservation = operation(cancel, self.http.buffer(TRANSFER_CHUNK)).await??;
        let mut file = OpenOptions::new().write(true).open(&job.path).await?;
        file.seek(SeekFrom::Start(work.start)).await?;
        let mut block = Block {
            work,
            output: BufWriter::with_capacity(TRANSFER_CHUNK, file),
            digest: Sha256::new(),
            received: 0,
            write_failed: false,
        };
        let result = self.receive_block(job, &mut block, first, cancel).await;
        // Tokio may still be completing a blocking write when a sibling requests
        // whole-file fallback. Drain it before the scheduler can reopen this path.
        block.output.get_mut().flush().await?;
        match result? {
            Some(whole) => Ok(BlockResult::Whole(whole)),
            None => {
                block.output.flush().await?;
                Ok(BlockResult::Verified(
                    block.work.bounds(),
                    hex::encode(block.digest.finalize()),
                ))
            }
        }
    }

    async fn receive_block(
        &self,
        job: &RangeJob,
        block: &mut Block<'_>,
        mut first: Option<(usize, Permit)>,
        cancel: &CancellationToken,
    ) -> Result<Option<Box<Whole>>> {
        let work = block.work;
        let mut attempts = 0;
        let mut used = Vec::new();
        let mut pieces = 0;
        let mut preferred = None;
        loop {
            let (route, admission) = match first.take() {
                Some(pair) => pair,
                None => {
                    let offset = (work.start / job.block_size) as usize;
                    operation(cancel, self.select_route(job, offset, preferred, &used)).await??
                }
            };
            let source = &job.sources[route];
            let start = Instant::now();
            let before = block.received;
            source.stats.active.fetch_add(1, Ordering::Relaxed);
            let result = block.fetch(self, job, source, admission, cancel).await;
            source.stats.active.fetch_sub(1, Ordering::Relaxed);
            match result {
                Ok(Some(whole)) => return Ok(Some(whole)),
                Ok(None) => {
                    source.stats.sample(
                        ((block.received - before) as f64
                            / start.elapsed().as_secs_f64().max(0.001))
                            as u64,
                    );
                    let bounds = work.bounds();
                    if block.received == bounds.len() {
                        return Ok(None);
                    }
                    // Bound request amplification from servers returning tiny prefixes.
                    pieces += 1;
                    ensure!(
                        pieces < 1024 && block.received - before >= bounds.len().div_ceil(1024),
                        "server repeatedly returned excessively short ranges"
                    );
                    preferred = Some(route);
                    used.clear();
                }
                Err(error) => {
                    source.stats.failures.fetch_add(1, Ordering::Relaxed);
                    attempts += 1;
                    let transient = retryable(&error);
                    // A framing error after all declared bytes is not a successful EOF.
                    // Never continue after disk errors or malformed body data.
                    if cancel.is_cancelled()
                        || attempts >= MAX_ATTEMPTS
                        || block.received >= work.bounds().len()
                        || block.write_failed
                        || (!transient && block.received != before)
                    {
                        return Err(error);
                    }
                    preferred = None;
                    used.push(route);
                    if used.len() == job.sources.len() {
                        if !transient {
                            return Err(error);
                        }
                        used.clear();
                        backoff(cancel, attempts - 1).await?;
                    }
                }
            }
        }
    }

    async fn select_route(
        &self,
        job: &RangeJob,
        offset: usize,
        preferred: Option<usize>,
        used: &[usize],
    ) -> Result<(usize, Permit)> {
        if let [source] = job.sources.as_slice() {
            return Ok((0, self.http.admit(&source.url, job.range_traffic).await?));
        }
        let mut routes: Vec<_> = (0..job.sources.len())
            .map(|n| (offset + n) % job.sources.len())
            .filter(|n| !used.contains(n))
            .collect();
        routes
            .sort_by_cached_key(|&i| Reverse((Some(i) == preferred, job.sources[i].stats.score())));
        for &i in &routes {
            if let Some(permit) = self
                .http
                .try_admit(&job.sources[i].url, job.range_traffic)?
            {
                return Ok((i, permit));
            }
        }
        let i = *routes.first().context("no eligible download source")?;
        Ok((
            i,
            self.http
                .admit(&job.sources[i].url, job.range_traffic)
                .await?,
        ))
    }
}

impl Block<'_> {
    async fn fetch(
        &mut self,
        transfer: &Transfer,
        job: &RangeJob,
        source: &Source,
        admission: Permit,
        cancel: &CancellationToken,
    ) -> Result<Option<Box<Whole>>> {
        let start = self.work.start + self.received;
        let requested_end = self.work.bounds().end;
        let client = transfer
            .http
            .route(&source.url, job.allow_private, source.local)?;
        let mut builder = identity_request(&client, &source.url)
            .header(header::RANGE, format!("bytes={start}-{requested_end}"));
        if let Some(validator) = &source.validator {
            builder = builder.header(header::IF_RANGE, validator);
        }
        let connected = Instant::now();
        let mut response = operation(cancel, send(builder)).await??;
        let latency = (connected.elapsed().as_millis() as u64).min(30_000);
        smooth_sample(&source.stats.latency_ms, latency);
        admission.observe(&response);
        if matches!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            source.stats.rate_limited.store(true, Ordering::Relaxed);
        }
        if !matches!(
            response.status(),
            StatusCode::PARTIAL_CONTENT | StatusCode::OK
        ) {
            return Err(status_error(&response));
        }
        require_file_type(&source.url, &response)?;
        require_identity(&response)?;
        ensure!(
            response.url() == &source.url
                && source
                    .validator
                    .as_ref()
                    .is_none_or(|validator| strong_validator(response.headers()).as_ref()
                        == Some(validator)),
            "the remote object changed while downloading"
        );
        if response.status() == StatusCode::OK {
            ensure!(
                response.content_length() == Some(job.total)
                    && !response.headers().contains_key(header::CONTENT_RANGE),
                "server ignored the range without returning the full file"
            );
            return Ok(Some(Whole::initial(
                &source.url,
                source.local,
                response,
                admission,
            )));
        }
        let range = ContentRange::read(&response).context("invalid byte range")?;
        ensure!(
            range.start == start && range.end <= requested_end && range.total == Some(job.total),
            "server returned the wrong byte range"
        );
        let length = range.end - range.start + 1;
        ensure!(
            response.content_length().is_none_or(|n| n == length),
            "unexpected range length"
        );
        if let Some(headers) = &self.work.headers {
            headers.cancel();
        }
        let mut remaining = length;
        while let Some(chunk) = next_chunk(cancel, &mut response).await? {
            ensure!(
                chunk.len() as u64 <= remaining,
                "server sent too many bytes for a range"
            );
            let (count, assigned) = self.work.reserve(chunk.len());
            let data = &chunk[..count];
            if let Err(error) = self.output.write_all(data).await {
                self.write_failed = true;
                return Err(error.into());
            }
            self.digest.update(data);
            self.received += count as u64;
            remaining -= count as u64;
            self.work.received.store(self.received, Ordering::Relaxed);
            if assigned.end < range.end && self.received == assigned.len() {
                return Ok(None);
            }
        }
        if remaining != 0 {
            return Err(std::io::Error::new(
                ErrorKind::UnexpectedEof,
                "the server truncated a range",
            )
            .into());
        }
        Ok(None)
    }
}
