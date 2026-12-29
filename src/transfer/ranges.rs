use super::{
    RangeJob, Transfer, Whole,
    tuning::{LaneTuning, Meter, PROBE_WINDOW, RouteKey},
};
use crate::net::{Permit, Traffic};
use anyhow::{Result, ensure};
use std::{
    cmp::Reverse,
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{fs::OpenOptions, sync::OwnedSemaphorePermit, task::JoinSet};
use tokio_util::sync::CancellationToken;

mod checkpoint;
mod worker;
use checkpoint::{Checkpoint, MAX_CHECKPOINT_RANGES};
use worker::BlockResult;

const MAX_TAIL_SPLITS: usize = 16;
// Leave room for a full reduction from the maximum lane count to one.
// The checkpoint's global range bound still applies to resumed jobs.
const MAX_RETIREMENTS: usize = crate::net::ULTRA_RANGE_LIMIT;
const LONG_TAIL_SECONDS: f64 = 2.0;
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
        job: RangeJob,
        cancel: &CancellationToken,
        report: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<Option<Box<Whole>>> {
        let is_ultra = matches!(job.range_traffic, Traffic::UltraRange);
        let warm_key = is_ultra.then(|| RouteKey::single_source(&job)).flatten();
        let warm = warm_key.as_ref().and_then(|key| {
            let now = Instant::now();
            let memory = self.warm_starts.lock().unwrap();
            if memory.cooling(key, now) {
                return None;
            }
            let sample = memory.get(key, now);
            drop(memory);
            sample.or_else(|| super::history::read(self.history.as_ref()?, &job))
        });
        let origin = warm_key.as_ref().map(|_| {
            self.origins.join(
                job.sources[0].url.origin().ascii_serialization(),
                job.initial_workers,
                job.max_workers,
                warm,
                Instant::now(),
            )
        });
        let mut source = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&job.path)
            .await?;
        let (mut checkpoint, mut complete, mut pending) =
            Checkpoint::restore(&job, &mut source, cancel).await?;
        if let Some(origin) = &origin {
            origin.start(complete, Instant::now());
        }
        // A failed preview registration must not interfere with delivery.
        let mut stream = if let Some((id, policy)) = &self.live_task {
            self.streams.register(id, *policy, &job).await.ok()
        } else {
            None
        };
        let mut stats = crate::TransferInsights {
            live_preview: stream.is_some(),
            range_mode: true,
            warm_start: warm.is_some(),
            sources: job.sources.len(),
            resumed_bytes: complete,
            target_bytes: checkpoint.block_size,
            ..Default::default()
        };
        self.observe_transfer(stats);
        let job = Arc::new(job);
        report(complete, Some(job.total));

        let split_budget = MAX_CHECKPOINT_RANGES
            .saturating_sub(checkpoint.count() + pending.len())
            .min(64 + MAX_TAIL_SPLITS + MAX_RETIREMENTS);
        let mut tail_splits = 0;
        let mut retired = 0;
        let mut resized = 0;
        let mut target_size = checkpoint.block_size;
        let mut workers = job.initial_workers;
        let rate_start = Instant::now();
        let mut local_tuning = origin.is_none().then(|| LaneTuning::new(rate_start, warm));
        // Coalesce a burst of status codes, but observe later waves of throttling too.
        let take_limit = || {
            let mut limited = false;
            for source in &job.sources {
                limited |= source.stats.rate_limited.swap(false, Ordering::Relaxed);
            }
            limited
        };
        let mut limit_until = None;
        let mut meter = Meter::new(rate_start, complete);
        let mut uncommitted = 0;
        let child_cancel = cancel.child_token();
        let mut tasks = JoinSet::new();
        let mut active = HashMap::<u64, Arc<RangeWork>>::new();
        let mut failure = None;
        let mut whole = None;
        let mut clock = tokio::time::interval(Duration::from_millis(140));
        // Let the first actual range validate If-Range before fanning out.
        // A slow first response must never hold back the other lanes for long.
        let headers = CancellationToken::new();
        let mut warming = job.sources.len() == 1 && pending.len() > 1;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(30);
        loop {
            let urgent = stream
                .as_mut()
                .and_then(|s| s.poll(|span| checkpoint.covers(span)));
            let worker_limit = if warming {
                1
            } else {
                origin.as_ref().map_or(workers, |_| job.max_workers)
            };
            if let Some(origin) = &origin {
                let now = Instant::now();
                let can_split = pending.is_empty()
                    && tail_splits < MAX_TAIL_SPLITS
                    && resized + retired + tail_splits < split_budget
                    && active.values().any(|work| work.tail(now).is_some());
                origin.prioritize(urgent.is_some(), job.total - complete <= job.total / 20);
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
                // Preserve the exact partition and the order of unrelated work.
                let preferred = urgent.as_ref().and_then(|span| {
                    pending
                        .iter()
                        .position(|b| b.start < span.end && b.end >= span.start)
                });
                let (bounds, spare) =
                    if let Some(mut bounds) = pending.remove(preferred.unwrap_or(0)) {
                        if resized < 64
                            && resized + retired + tail_splits < split_budget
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
                        if tail_splits == MAX_TAIL_SPLITS
                            || resized + retired + tail_splits == split_budget
                        {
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
                let work = Arc::new(RangeWork::new(bounds, warming.then(|| headers.clone())));
                active.insert(bounds.start, work.clone());
                let worker = self.clone();
                let job = Arc::clone(&job);
                let cancel = child_cancel.clone();
                stats.peak_tasks = stats.peak_tasks.max(tasks.len() + 1);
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
                _ = async { if let Some(s) = &mut stream { s.requested().await; } }, if stream.is_some() => {},
                _ = headers.cancelled(), if warming => warming = false,
                _ = tokio::time::sleep_until(deadline), if warming => warming = false,
                _ = child_cancel.cancelled(), if tasks.is_empty() => break,
                result = tasks.join_next(), if !tasks.is_empty() => if let Some(result) = result {
                    for result in std::iter::once(result).chain(std::iter::from_fn(|| tasks.try_join_next())) {
                        match result {
                            Ok((start, result)) => {
                                active.remove(&start);
                                match result {
                                    Ok(BlockResult::Verified(bounds, sha256)) => {
                                        checkpoint.record(bounds, sha256);
                                        complete += bounds.len();
                                        uncommitted += 1;
                                    }
                                    Ok(BlockResult::Whole(response)) if whole.is_none() => {
                                        // Drain all other writers before truncating the staging file.
                                        whole = Some(response);
                                        child_cancel.cancel();
                                    }
                                    Err(error) if whole.is_none() => {
                                        failure.get_or_insert(error);
                                        child_cancel.cancel();
                                    }
                                    _ => (),
                                }
                            },
                            Err(error) => { failure.get_or_insert(error.into()); child_cancel.cancel(); }
                        }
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
                    stats.target_bytes=target_size;
                    stats.handovers=tail_splits;
                    self.observe_transfer(stats);
                    report(bytes, Some(job.total));
                    if take_limit() {
                        stats.limit_events+=1;
                        if let Some(origin) = &origin {
                            origin.rate_limited(now);
                        } else if let Some(tuning) = &mut local_tuning {
                            if limit_until.is_none_or(|until| now >= until) {
                                workers = workers.saturating_sub(1).max(1);
                            }
                            tuning.rate_limited(now);
                        }
                        if let Some(key) = &warm_key {
                            self.warm_starts.lock().unwrap().rate_limited(key.clone(), now);
                        }
                        limit_until = Some(now + Duration::from_secs(8));
                    }
                    if let Some(origin) = &origin {
                        origin.observe(bytes, receiving, now);
                    }
                    let window = local_tuning.as_ref().map_or(PROBE_WINDOW, |tuning| tuning.window(workers));
                    let ready = local_tuning.is_none() || (tasks.len() == workers && receiving == workers);
                    if let Some(rate) = meter.measure(now, bytes, window, ready) {
                        if rate as u64 > stats.best_rate && receiving>0 {
                            stats.best_rate=rate as u64;
                            stats.sampled_tasks=tasks.len();
                        }
                        if rate > 0.0 && window == PROBE_WINDOW {
                            // Aim for a short committed unit on slow links while
                            // keeping the profile's larger ranges on fast links.
                            let measured = (rate * 1.5 / (tasks.len().max(1) as f64)) as u64;
                            target_size = (target_size * 3 / 4 + measured / 4)
                                .clamp(MIN_TAIL_BYTES, checkpoint.block_size.max(MIN_TAIL_BYTES));
                        }
                        if let Some(tuning) = &mut local_tuning
                            && (!pending.is_empty() || active.values().any(|work| {
                                work.tail(now).is_some_and(|tail| tail.seconds >= LONG_TAIL_SECONDS)
                            }))
                        {
                            let next = tuning.sample(workers, 1, job.max_workers, rate, now);
                            meter.settling = next < workers;
                            workers = next;
                        }
                    }
                    // Shrinking the launch budget alone can leave slow, long-lived
                    // requests active for many seconds. Commit their prefix and
                    // put only the unreserved suffix back into the work queue.
                    if retired < MAX_RETIREMENTS
                        && resized + retired + tail_splits < split_budget
                    {
                        let excess = origin.as_ref().map_or_else(
                            || tasks.len().saturating_sub(workers), |origin| origin.excess());
                        if let Some(suffix) = retire_slowest(&active, excess, !pending.is_empty(), now) {
                            pending.push_front(suffix);
                            retired += 1;
                        }
                    }
                }
            }
        }
        if uncommitted > 0 {
            source.sync_all().await?;
            checkpoint.save(&job.checkpoint_path).await?;
        }
        let limited = take_limit();
        stats.limit_events += usize::from(limited);
        stats.live_preview = false;
        stats.whole_fallback = whole.is_some();
        if stats.whole_fallback || stats.limit_events > 0 {
            super::history::save(self.history.as_ref(), &job, None);
        }
        stats.handovers = tail_splits;
        stats.target_bytes = target_size;
        self.observe_transfer(stats);
        report(complete, Some(job.total));
        if limited {
            let now = Instant::now();
            if let Some(origin) = &origin {
                origin.rate_limited(now);
            }
            if let Some(key) = &warm_key {
                self.warm_starts
                    .lock()
                    .unwrap()
                    .rate_limited(key.clone(), now);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        ensure!(!cancel.is_cancelled(), "download paused");
        if whole.is_some() {
            return Ok(whole);
        }
        ensure!(complete == job.total, "range checkpoint is incomplete");
        if !limited
            && limit_until.is_none()
            && let Some(key) = warm_key
            && let Some(sample) = origin.as_ref().and_then(|origin| origin.confirmed())
        {
            self.warm_starts
                .lock()
                .unwrap()
                .remember(key, sample, Instant::now());
            super::history::save(self.history.as_ref(), &job, Some(sample));
        }
        Ok(None)
    }

    fn try_tail_permit(&self, job: &RangeJob) -> Option<TailPermit> {
        let slot = self.slots.clone().try_acquire_owned().ok()?;
        // A suffix must have both permits before it becomes a separate range.
        let mut routes: Vec<_> = (0..job.sources.len()).collect();
        routes.sort_by_cached_key(|&route| Reverse(job.sources[route].stats.score()));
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
}

fn retire_slowest(
    active: &HashMap<u64, Arc<RangeWork>>,
    excess: usize,
    queued: bool,
    now: Instant,
) -> Option<Bounds> {
    if excess == 0 || active.values().filter(|work| work.retiring()).count() >= excess {
        return None;
    }
    // Even a fully assigned file can have minutes left after a sudden drop.
    // Leave a short final drain alone to avoid an extra request at the finish.
    active
        .values()
        .filter_map(|work| work.tail(now).map(|tail| (work, tail.seconds)))
        .filter(|(_, seconds)| queued || *seconds >= LONG_TAIL_SECONDS)
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .and_then(|(work, _)| work.retire(now))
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
    retiring: bool,
    started: Instant,
    sample_at: Instant,
    sample_bytes: u64,
    rate: f64,
}

struct RangeWork {
    start: u64,
    headers: Option<CancellationToken>,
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
        if self.retiring
            || elapsed < TAIL_DELAY
            || received == 0
            || remaining < MIN_TAIL_BYTES + MIN_DONOR_BYTES
        {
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
    fn new(bounds: Bounds, headers: Option<CancellationToken>) -> Self {
        let now = Instant::now();
        Self {
            start: bounds.start,
            headers,
            state: Mutex::new(RangeState {
                end: bounds.end,
                next: bounds.start,
                retiring: false,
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

    fn retiring(&self) -> bool {
        self.state.lock().unwrap().retiring
    }

    fn retire(&self, now: Instant) -> Option<Bounds> {
        let mut state = self.state.lock().unwrap();
        state.tail(now, self.received.load(Ordering::Relaxed))?;
        // Keep the writer's current reservation, plus a short final read.
        let cut = state.next + 16 * 1024;
        let suffix = Bounds {
            start: cut,
            end: state.end,
        };
        state.end = cut - 1;
        state.retiring = true;
        Some(suffix)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Performance, net::ULTRA_RANGE_LIMIT};

    #[test]
    fn tail_prefers_remaining_time_and_keeps_inflight_bytes_with_the_donor() {
        const MIB: u64 = 1024 * 1024;
        let now = Instant::now();
        let make = |start, remaining, rate| {
            let work = RangeWork::new(
                Bounds {
                    start,
                    end: start + MIB + remaining - 1,
                },
                None,
            );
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
    fn retiring_a_live_lane_never_reassigns_reserved_bytes() {
        let work = RangeWork::new(
            Bounds {
                start: 100,
                end: 2 * 1024 * 1024,
            },
            None,
        );
        work.reserve(128 * 1024);
        work.received.store(64 * 1024, Ordering::Relaxed);
        let now = Instant::now() + TAIL_DELAY;
        let suffix = work.retire(now).unwrap();
        assert!(work.retire(now).is_none());
        assert!(work.split(now, 5_000_000., 0.1).is_none());
        let (took, assigned) = work.reserve(64 * 1024);
        assert_eq!(took, 16 * 1024);
        assert_eq!(assigned.len(), 128 * 1024 + took as u64);
        assert_eq!(assigned.end + 1, suffix.start);
        assert_eq!(suffix.end, 2 * 1024 * 1024);
    }

    #[test]
    fn a_full_fanout_can_shrink_to_one_without_gaps_or_overlaps() {
        const BLOCK: u64 = 8 * 1024 * 1024;
        let total = ULTRA_RANGE_LIMIT as u64 * BLOCK;
        let mut active = HashMap::new();
        for index in 0..ULTRA_RANGE_LIMIT {
            let work = Arc::new(RangeWork::new(
                Bounds::new(index as u64, BLOCK, total),
                None,
            ));
            work.reserve(128 * 1024);
            work.received.store(128 * 1024, Ordering::Relaxed);
            active.insert(work.start, work);
        }
        let now = Instant::now() + Duration::from_secs(2);
        let mut spans = Vec::new();
        for retired in 0..MAX_RETIREMENTS {
            if active.len() == 1 {
                break;
            }
            let suffix = retire_slowest(&active, 1, retired > 0, now).unwrap();
            assert!(retire_slowest(&active, 1, true, now).is_none());
            let key = active.values().find(|work| work.retiring()).unwrap().start;
            let work = active.remove(&key).unwrap();
            work.reserve(64 * 1024);
            spans.extend([work.bounds(), suffix]);
        }
        assert_eq!(active.len(), 1);
        spans.push(active.values().next().unwrap().bounds());
        spans.sort_by_key(|span| span.start);
        let mut next = 0;
        for span in spans {
            assert_eq!(span.start, next);
            next = span.end + 1;
        }
        assert_eq!(next, total);
    }

    #[test]
    fn ultra_range_tuning_visits_each_count_up_to_the_limit() {
        let now = Instant::now();
        let mut tuner = LaneTuning::new(now, None);
        let initial_workers = Performance::UltraFast.initial_connections();
        let mut workers = initial_workers;
        for current in initial_workers..ULTRA_RANGE_LIMIT {
            assert_eq!(workers, current);
            workers = tuner.sample(workers, 1, ULTRA_RANGE_LIMIT, current as f64, now);
        }
        assert_eq!(workers, ULTRA_RANGE_LIMIT);
        assert_eq!(
            tuner.sample(workers, 1, ULTRA_RANGE_LIMIT, 64.0, now),
            workers
        );
        assert_eq!(
            tuner.sample(workers, 1, ULTRA_RANGE_LIMIT, 64.0, now),
            workers
        );
    }

    #[test]
    fn ultra_range_tuning_retries_after_a_sustained_plateau() {
        let now = Instant::now();
        let mut tuner = LaneTuning::new(now, None);
        let sample = |tuner: &mut LaneTuning, workers, rate, seconds| {
            tuner.sample(
                workers,
                1,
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
