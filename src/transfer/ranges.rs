use super::{
    RangeJob, Source, Transfer, identity_request, require_identity, smooth_sample,
    strong_validator,
    tuning::{PROBE_WINDOW, RouteKey, UltraTuning, initial_block_size},
    write_chunk,
};
use crate::{
    cancel::operation,
    net::{ContentRange, Permit, Traffic, next_chunk, send},
};
use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, header};
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    fs::OpenOptions,
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::OwnedSemaphorePermit,
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

mod checkpoint;
use checkpoint::{Checkpoint, MAX_CHECKPOINT_RANGES};

const MAX_TAIL_SPLITS: usize = 16;
const MIN_TAIL_BYTES: u64 = 512 * 1024;
const MIN_DONOR_BYTES: u64 = 128 * 1024;
const TAIL_DELAY: Duration = Duration::from_millis(600);
const MIN_TAIL_GAIN: f64 = 0.15;

struct TailPermit {
    route: usize,
    slot: OwnedSemaphorePermit,
    admission: Permit,
}

impl Transfer {
    pub(super) async fn download_ranges(
        &self,
        mut job: RangeJob,
        cancel: &CancellationToken,
        report: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<()> {
        let is_ultra = matches!(job.range_traffic, Traffic::UltraRange);
        let warm_key = is_ultra.then(|| RouteKey::single_source(&job)).flatten();
        let warm = warm_key.as_ref().and_then(|key| {
            let history = self.warm_starts.lock().unwrap();
            (job.generation == history.generation())
                .then(|| history.get(key, Instant::now()))
                .flatten()
        });
        if is_ultra {
            job.block_size =
                initial_block_size(job.total, job.block_size, job.initial_workers, warm)
                    .max(job.total.div_ceil(super::MAX_BLOCKS));
        }
        let mut source = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&job.path)
            .await?;
        let (mut checkpoint, mut complete, mut pending) =
            Checkpoint::restore(&job, &mut source, cancel).await?;
        let origin = warm_key.as_ref().map(|_| {
            self.origins.join(
                job.sources[0].url.origin().ascii_serialization(),
                job.initial_workers,
                job.max_workers,
                warm.filter(|sample| pending.len() > sample.workers),
                Instant::now(),
            )
        });
        if let Some(origin) = &origin {
            origin.start(complete, Instant::now());
        }
        let job = Arc::new(job);
        report(complete, Some(job.total));

        let split_budget = MAX_CHECKPOINT_RANGES
            .saturating_sub(checkpoint.count() + pending.len())
            .min(64 + MAX_TAIL_SPLITS);
        let mut tail_splits = 0;
        let mut resized = 0;
        let mut target_size = checkpoint.block_size;
        let mut workers = job.initial_workers;
        let mut previous_rate = None::<f64>;
        let mut rate_start = Instant::now();
        let mut ultra = (is_ultra && origin.is_none()).then(|| UltraTuning::new(rate_start, warm));
        let rate_limited = || {
            job.sources
                .iter()
                .any(|source| source.stats.rate_limited.load(Ordering::Relaxed))
        };
        let mut handled_limit = false;
        let mut last_measured = complete;
        let mut uncommitted = 0;
        let child_cancel = cancel.child_token();
        let mut tasks = JoinSet::new();
        let mut active = HashMap::<u64, Arc<RangeWork>>::new();
        let mut failure = None;
        let mut clock = tokio::time::interval(Duration::from_millis(140));
        loop {
            let worker_limit = origin.as_ref().map_or(workers, |_| job.max_workers);
            if let Some(origin) = &origin {
                let now = Instant::now();
                let can_split = pending.is_empty()
                    && tail_splits < MAX_TAIL_SPLITS
                    && resized + tail_splits < split_budget
                    && active.values().any(|work| work.tail(now).is_some());
                origin.demand(tasks.len() + pending.len() + usize::from(can_split));
            }
            while tasks.len() < worker_limit && failure.is_none() && !child_cancel.is_cancelled() {
                let lane = match &origin {
                    Some(origin) => match origin.try_lane() {
                        Some(lane) => Some(lane),
                        None => break,
                    },
                    None => None,
                };
                let (bounds, spare) = if let Some(mut bounds) = pending.pop_front() {
                    if resized < 64
                        && resized + tail_splits < split_budget
                        && bounds.len() >= target_size + MIN_TAIL_BYTES
                        && complete != 0
                    {
                        let next = bounds.start + target_size;
                        pending.push_front(Bounds {
                            start: next,
                            end: bounds.end,
                        });
                        bounds.end = next - 1;
                        resized += 1;
                    }
                    (bounds, None)
                } else {
                    if tail_splits == MAX_TAIL_SPLITS || resized + tail_splits == split_budget {
                        break;
                    }
                    let now = Instant::now();
                    let Some((donor, estimate)) = active
                        .values()
                        .filter_map(|work| work.tail(now).map(|estimate| (work, estimate)))
                        .max_by(|(_, left), (_, right)| left.seconds.total_cmp(&right.seconds))
                    else {
                        break;
                    };
                    let Some(spare) = self.try_tail_permit(&job) else {
                        break;
                    };
                    let helper = &job.sources[spare.route].stats;
                    let helper_rate = helper.throughput.load(Ordering::Relaxed);
                    let helper_rate = if helper_rate > 0 {
                        helper_rate as f64
                    } else {
                        estimate.rate
                    };
                    let setup =
                        (helper.latency_ms.load(Ordering::Relaxed) as f64 / 1000.0).max(0.08);
                    let Some(bounds) = donor.split(now, helper_rate, setup) else {
                        break;
                    };
                    tail_splits += 1;
                    (bounds, Some(spare))
                };
                let work = Arc::new(RangeWork::new(bounds));
                active.insert(bounds.start, work.clone());
                let worker = self.clone();
                let job = Arc::clone(&job);
                let cancel = child_cancel.clone();
                tasks.spawn(async move {
                    let _lane = lane;
                    let result = worker.fetch_block(&job, &work, spare, &cancel).await;
                    (bounds.start, result)
                });
            }
            if tasks.is_empty()
                && (pending.is_empty() || failure.is_some() || child_cancel.is_cancelled())
            {
                break;
            }
            tokio::select! {
                _ = child_cancel.cancelled(), if tasks.is_empty() => break,
                result = tasks.join_next(), if !tasks.is_empty() => if let Some(result) = result {
                    match result {
                        Ok((start, result)) => {
                            active.remove(&start);
                            if let Ok((bounds, sha256)) = result {
                                checkpoint.record(bounds, sha256);
                                complete += bounds.len();
                                uncommitted += 1;
                            } else if let Err(error) = result {
                                failure.get_or_insert(error);
                                child_cancel.cancel();
                            }
                        },
                        Err(error) => { failure.get_or_insert(error.into()); child_cancel.cancel(); }
                    }
                    if uncommitted >= 2 {
                        let result = match source.sync_all().await {
                            Ok(()) => checkpoint.save(&job.checkpoint_path).await,
                            Err(error) => Err(error.into()),
                        };
                        uncommitted = 0;
                        if let Err(error) = result { failure.get_or_insert(error); child_cancel.cancel(); }
                    }
                },
                _ = clock.tick() => {
                    let now = Instant::now();
                    let (current, receiving) = active.values().fold((0, 0), |(bytes, lanes), work| {
                        let received = work.sample_rate(now);
                        (bytes + received, lanes + usize::from(received > 0))
                    });
                    let bytes = (complete + current).min(job.total);
                    report(bytes, Some(job.total));
                    if is_ultra && !handled_limit && rate_limited() {
                        if let Some(origin) = &origin {
                            origin.rate_limited(now);
                        } else if let Some(tuning) = &mut ultra {
                            tuning.rate_limited(now);
                            workers = workers.min(job.initial_workers);
                        }
                        if let Some(key) = &warm_key {
                            self.warm_starts.lock().unwrap().rate_limited(key.clone(), now);
                        }
                        handled_limit = true;
                    }
                    if let Some(origin) = &origin {
                        origin.observe(bytes, receiving, now);
                    }
                    let elapsed = rate_start.elapsed();
                    let window = ultra.as_ref().map_or(PROBE_WINDOW, |tuning| tuning.window(workers));
                    if elapsed >= window {
                        let rate = bytes.saturating_sub(last_measured) as f64 / elapsed.as_secs_f64();
                        if rate > 0.0 && window == PROBE_WINDOW {
                            // Aim for a short committed unit on slow links while
                            // keeping the profile's larger ranges on fast links.
                            let measured = (rate * 1.5 / (tasks.len().max(1) as f64)) as u64;
                            target_size = (target_size * 3 / 4 + measured / 4)
                                .clamp(MIN_TAIL_BYTES, checkpoint.block_size.max(MIN_TAIL_BYTES));
                        }
                        if let Some(tuning) = &mut ultra {
                            if tasks.len() == workers && receiving == workers && !pending.is_empty() {
                                workers = tuning.sample(workers, job.max_workers, rate, now);
                            }
                        } else if !is_ultra {
                            if previous_rate.is_some_and(|last| rate < last * 0.75) {
                                workers = workers.saturating_sub(1).max(1);
                            } else if previous_rate.is_none_or(|last| rate > last * 0.98) {
                                workers = (workers + 2).min(job.max_workers);
                            }
                        }
                        previous_rate = Some(rate);
                        last_measured = bytes;
                        rate_start = Instant::now();
                    }
                }
            }
        }
        if uncommitted > 0 {
            source.sync_all().await?;
            checkpoint.save(&job.checkpoint_path).await?;
        }
        report(complete, Some(job.total));
        let limited = rate_limited();
        if !handled_limit
            && limited
            && let Some(origin) = &origin
        {
            origin.rate_limited(Instant::now());
        }
        if !handled_limit
            && limited
            && let Some(key) = &warm_key
        {
            self.warm_starts
                .lock()
                .unwrap()
                .rate_limited(key.clone(), Instant::now());
        }
        if let (Some(key), Some(origin)) = (&warm_key, &origin)
            && origin.rejected_warm_start()
        {
            let mut history = self.warm_starts.lock().unwrap();
            if job.generation == history.generation() {
                history.forget(key);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        ensure!(!cancel.is_cancelled(), "download paused");
        ensure!(complete == job.total, "range checkpoint is incomplete");
        if !limited
            && let Some(key) = warm_key
            && let Some(sample) = origin.as_ref().and_then(|origin| origin.confirmed())
        {
            let mut history = self.warm_starts.lock().unwrap();
            if job.generation == history.generation() {
                history.remember(key, sample, Instant::now());
            }
        }
        Ok(())
    }

    fn try_tail_permit(&self, job: &RangeJob) -> Option<TailPermit> {
        let slot = self.slots.clone().try_acquire_owned().ok()?;
        // A suffix must have both permits before it becomes a separate range.
        let mut routes: Vec<_> = (0..job.sources.len()).collect();
        routes.sort_by_key(|&route| Reverse(job.sources[route].stats.score()));
        for route in routes {
            if let Ok(Some(admission)) = self
                .http
                .try_admit(&job.sources[route].url, job.range_traffic)
            {
                return Some(TailPermit {
                    route,
                    slot,
                    admission,
                });
            }
        }
        None
    }

    async fn fetch_block(
        &self,
        job: &RangeJob,
        work: &RangeWork,
        mut spare: Option<TailPermit>,
        cancel: &CancellationToken,
    ) -> Result<(Bounds, String)> {
        let mut last_error = None;
        let mut used = Vec::new();
        let route_offset = (work.start / job.block_size) as usize;
        for attempt in 0..3 {
            work.restart();
            if used.len() == job.sources.len() {
                used.clear();
            }
            let route = match &spare {
                Some(spare) => spare.route,
                None => (0..job.sources.len())
                    .map(|offset| (offset + route_offset) % job.sources.len())
                    .filter(|route| !used.contains(route))
                    .max_by_key(|route| job.sources[*route].stats.score())
                    .context("no eligible download source")?,
            };
            used.push(route);
            let source = &job.sources[route];
            let start = Instant::now();
            source.stats.active.fetch_add(1, Ordering::Relaxed);
            let result = self
                .fetch_range(job, source, work, spare.take(), cancel)
                .await;
            source.stats.active.fetch_sub(1, Ordering::Relaxed);
            match result {
                Ok((bounds, digest)) => {
                    source.stats.sample(
                        (bounds.len() as f64 / start.elapsed().as_secs_f64().max(0.001)) as u64,
                    );
                    return Ok((bounds, digest));
                }
                Err(error) => {
                    work.received.store(0, Ordering::Relaxed);
                    source.stats.failures.fetch_add(1, Ordering::Relaxed);
                    if cancel.is_cancelled() {
                        return Err(error);
                    }
                    if error
                        .downcast_ref::<RetryAfter>()
                        .is_some_and(|retry| retry.0 > 30)
                    {
                        return Err(error);
                    }
                    let delay = error
                        .downcast_ref::<RetryAfter>()
                        .map(|retry| retry.0)
                        .unwrap_or(1 << attempt)
                        .max(1);
                    last_error = Some(error);
                    if attempt < 2 {
                        operation(cancel, tokio::time::sleep(Duration::from_secs(delay))).await?;
                    }
                }
            }
        }
        work.received.store(0, Ordering::Relaxed);
        Err(last_error.context("no range attempt was made")?)
    }

    async fn fetch_range(
        &self,
        job: &RangeJob,
        source: &Source,
        work: &RangeWork,
        spare: Option<TailPermit>,
        cancel: &CancellationToken,
    ) -> Result<(Bounds, String)> {
        let (_slot, admission) = match spare {
            Some(spare) => (spare.slot, spare.admission),
            None => {
                let slot = operation(cancel, self.slots.clone().acquire_owned()).await??;
                let admission =
                    operation(cancel, self.http.admit(&source.url, job.range_traffic)).await??;
                (slot, admission)
            }
        };
        let requested = work.bounds();
        let client = self
            .http
            .route(&source.url, job.allow_private, source.local)?;
        let builder = identity_request(&client, &source.url)
            .header(
                header::RANGE,
                format!("bytes={}-{}", requested.start, requested.end),
            )
            .header(header::IF_RANGE, &source.validator);
        let connected = Instant::now();
        let mut response = operation(cancel, send(builder)).await??;
        let latency = (connected.elapsed().as_millis() as u64).min(30_000);
        smooth_sample(&source.stats.latency_ms, latency);
        let retry_after = admission.observe(&response);
        if matches!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            source.stats.rate_limited.store(true, Ordering::Relaxed);
            let delay = retry_after.map_or(4, |duration| duration.as_secs().max(1));
            return Err(RetryAfter(delay).into());
        }
        ensure!(
            response.status() == StatusCode::PARTIAL_CONTENT,
            "the server did not honor the selected range (HTTP {})",
            response.status().as_u16()
        );
        require_identity(&response)?;
        ensure!(
            response.url() == &source.url
                && strong_validator(response.headers()).as_deref() == Some(&source.validator),
            "the remote object changed while downloading"
        );
        ensure!(
            ContentRange::read(&response)
                == Some(ContentRange {
                    start: requested.start,
                    end: requested.end,
                    total: Some(job.total),
                }),
            "server returned the wrong byte range"
        );
        ensure!(
            response
                .content_length()
                .is_none_or(|length| length == requested.len()),
            "unexpected range length"
        );

        let mut file = OpenOptions::new().write(true).open(&job.path).await?;
        file.seek(std::io::SeekFrom::Start(requested.start)).await?;
        let mut digest = Sha256::new();
        let mut received = 0;
        let result = async {
            while let Some(chunk) = next_chunk(cancel, &mut response).await? {
                ensure!(
                    chunk.len() as u64 <= requested.len() - received,
                    "server sent too many bytes for a range"
                );
                let (count, assigned) = work.reserve(chunk.len());
                let data = &chunk[..count];
                write_chunk(&self.http, &mut file, data, cancel).await?;
                digest.update(data);
                received += count as u64;
                work.received.store(received, Ordering::Relaxed);
                if assigned.end < requested.end && received == assigned.len() {
                    break;
                }
            }
            let finished = work.bounds();
            ensure!(received == finished.len(), "the server truncated a range");
            Ok::<_, anyhow::Error>(finished)
        }
        .await;
        file.flush().await?;
        Ok((result?, hex::encode(digest.finalize())))
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    start: u64,
    end: u64,
}

impl Bounds {
    fn new(index: u64, block_size: u64, total: u64) -> Self {
        let start = index * block_size;
        Self {
            start,
            end: start.saturating_add(block_size).min(total) - 1,
        }
    }

    fn len(self) -> u64 {
        self.end - self.start + 1
    }
}

struct RangeState {
    end: u64,
    next: u64,
    started: Instant,
    sample_at: Instant,
    sample_bytes: u64,
    rate: f64,
}

struct RangeWork {
    start: u64,
    state: Mutex<RangeState>,
    received: AtomicU64,
}

struct TailEstimate {
    remaining: u64,
    rate: f64,
    seconds: f64,
}

impl RangeState {
    fn tail(&self, now: Instant, received: u64) -> Option<TailEstimate> {
        let remaining = self.end + 1 - self.next;
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed < TAIL_DELAY || received == 0 || remaining < MIN_TAIL_BYTES + MIN_DONOR_BYTES {
            return None;
        }
        let rate = if self.sample_bytes > 0 {
            self.rate.max(1.0)
        } else {
            received as f64 / elapsed.as_secs_f64()
        };
        Some(TailEstimate {
            remaining,
            rate,
            seconds: remaining as f64 / rate,
        })
    }
}

impl RangeWork {
    fn new(bounds: Bounds) -> Self {
        let now = Instant::now();
        Self {
            start: bounds.start,
            state: Mutex::new(RangeState {
                end: bounds.end,
                next: bounds.start,
                started: now,
                sample_at: now,
                sample_bytes: 0,
                rate: 0.0,
            }),
            received: AtomicU64::new(0),
        }
    }

    fn bounds(&self) -> Bounds {
        Bounds {
            start: self.start,
            end: self.state.lock().unwrap().end,
        }
    }

    fn restart(&self) {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        state.next = self.start;
        state.started = now;
        state.sample_at = now;
        state.sample_bytes = 0;
        state.rate = 0.0;
        self.received.store(0, Ordering::Relaxed);
    }

    fn sample_rate(&self, now: Instant) -> u64 {
        let mut state = self.state.lock().unwrap();
        let received = self.received.load(Ordering::Relaxed);
        let elapsed = now.saturating_duration_since(state.sample_at);
        if received > 0 && elapsed >= Duration::from_millis(100) {
            let observed =
                received.saturating_sub(state.sample_bytes) as f64 / elapsed.as_secs_f64();
            state.rate = if state.sample_bytes == 0 {
                observed
            } else {
                (state.rate + observed) * 0.5
            };
            state.sample_at = now;
            state.sample_bytes = received;
        }
        received
    }

    fn tail(&self, now: Instant) -> Option<TailEstimate> {
        self.state
            .lock()
            .unwrap()
            .tail(now, self.received.load(Ordering::Relaxed))
    }

    fn split(&self, now: Instant, helper_rate: f64, setup: f64) -> Option<Bounds> {
        let mut state = self.state.lock().unwrap();
        let estimate = state.tail(now, self.received.load(Ordering::Relaxed))?;
        // Choose a suffix that lets the donor and helper finish at about the same time.
        let size = (helper_rate * (estimate.remaining as f64 - estimate.rate * setup)
            / (estimate.rate + helper_rate)) as u64;
        let size = size.clamp(MIN_TAIL_BYTES, estimate.remaining - MIN_DONOR_BYTES);
        let donor_time = (estimate.remaining - size) as f64 / estimate.rate;
        let helper_time = setup + size as f64 / helper_rate;
        if estimate.seconds - donor_time.max(helper_time) < MIN_TAIL_GAIN {
            return None;
        }
        let suffix_start = state.end + 1 - size;
        let suffix = Bounds {
            start: suffix_start,
            end: state.end,
        };
        state.end = suffix_start - 1;
        Some(suffix)
    }

    fn reserve(&self, available: usize) -> (usize, Bounds) {
        // Reserve before writing so the scheduler can only reassign bytes
        // outside the chunk currently being written. Never hold the lock over I/O.
        let mut state = self.state.lock().unwrap();
        let count = (state.end + 1 - state.next).min(available as u64) as usize;
        state.next += count as u64;
        (
            count,
            Bounds {
                start: self.start,
                end: state.end,
            },
        )
    }
}

#[derive(Debug)]
struct RetryAfter(u64);

impl std::fmt::Display for RetryAfter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the server asked UFD to slow down (Retry-After)")
    }
}

impl std::error::Error for RetryAfter {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Performance, net::ULTRA_RANGE_LIMIT};

    #[test]
    fn tail_prefers_remaining_time_and_keeps_inflight_bytes_with_the_donor() {
        const MIB: u64 = 1024 * 1024;
        let now = Instant::now();
        let make = |start, remaining, rate| {
            let work = RangeWork::new(Bounds {
                start,
                end: start + MIB + remaining - 1,
            });
            work.received.store(MIB, Ordering::Relaxed);
            {
                let mut state = work.state.lock().unwrap();
                state.next += MIB + 16 * 1024;
                state.started = now - Duration::from_secs(2);
                state.sample_bytes = MIB;
                state.rate = rate;
            }
            work
        };
        let fast = make(0, 6 * MIB, 8.0 * MIB as f64);
        let slow = make(8 * MIB, 2 * MIB, 0.5 * MIB as f64);
        let first = fast.tail(now).unwrap();
        let second = slow.tail(now).unwrap();
        assert!(first.remaining > second.remaining && first.seconds < second.seconds);
        let suffix = slow.split(now, 8.0 * MIB as f64, 0.08).unwrap();
        assert!(suffix.len() > second.remaining / 2);
        assert_eq!(slow.bounds().end + 1, suffix.start);
        assert!(suffix.start > 9 * MIB + 16 * 1024);
    }

    #[test]
    fn ultra_range_tuning_visits_each_count_up_to_the_limit() {
        let now = Instant::now();
        let mut tuner = UltraTuning::new(now, None);
        let initial_workers = Performance::UltraFast.initial_connections();
        let mut workers = initial_workers;
        for current in initial_workers..ULTRA_RANGE_LIMIT {
            assert_eq!(workers, current);
            workers = tuner.sample(workers, ULTRA_RANGE_LIMIT, current as f64, now);
        }
        assert_eq!(workers, ULTRA_RANGE_LIMIT);
        assert_eq!(tuner.sample(workers, ULTRA_RANGE_LIMIT, 64.0, now), workers);
        assert_eq!(tuner.sample(workers, ULTRA_RANGE_LIMIT, 64.0, now), workers);
    }

    #[test]
    fn ultra_range_tuning_retries_after_a_sustained_plateau() {
        let now = Instant::now();
        let mut tuner = UltraTuning::new(now, None);
        let sample = |tuner: &mut UltraTuning, workers, rate, seconds| {
            tuner.sample(
                workers,
                ULTRA_RANGE_LIMIT,
                rate,
                now + Duration::from_secs(seconds),
            )
        };
        assert_eq!(sample(&mut tuner, 51, 100.0, 0), 52);
        assert_eq!(sample(&mut tuner, 52, 100.0, 1), 52);
        assert_eq!(sample(&mut tuner, 52, 102.0, 2), 53);
        assert_eq!(sample(&mut tuner, 53, 101.0, 3), 53);
        assert_eq!(sample(&mut tuner, 53, 102.0, 4), 52);
        assert_eq!(sample(&mut tuner, 52, 104.0, 11), 52);
        assert_eq!(sample(&mut tuner, 52, 104.0, 12), 53);
    }
}
