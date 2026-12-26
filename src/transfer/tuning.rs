use super::RangeJob;
use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

const HINT_LIFETIME: Duration = Duration::from_secs(300);
const LIMIT_COOLDOWN: Duration = Duration::from_secs(60);
const MAX_HINTS: usize = 32;
pub(super) const PROBE_WINDOW: Duration = Duration::from_millis(700);
const WARM_WINDOW: Duration = Duration::from_millis(140);

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) struct RouteKey {
    origin: String,
    local: Option<IpAddr>,
    allow_private: bool,
}

impl RouteKey {
    pub(super) fn new(url: &url::Url, local: Option<IpAddr>, allow_private: bool) -> Self {
        Self {
            origin: url.origin().ascii_serialization(),
            local,
            allow_private,
        }
    }

    pub(super) fn single_source(job: &RangeJob) -> Option<Self> {
        let [source] = job.sources.as_slice() else {
            return None;
        };
        Some(Self::new(&source.url, source.local, job.allow_private))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sample {
    pub(super) workers: usize,
    pub(super) rate: f64,
}

struct Entry {
    sample: Option<Sample>,
    expires: Instant,
}

#[derive(Default)]
pub(super) struct WarmStarts {
    entries: HashMap<RouteKey, Entry>,
}

impl WarmStarts {
    pub(super) fn get(&self, key: &RouteKey, now: Instant) -> Option<Sample> {
        self.entries
            .get(key)
            .filter(|entry| now < entry.expires)?
            .sample
    }

    pub(super) fn cooling(&self, key: &RouteKey, now: Instant) -> bool {
        self.entries
            .get(key)
            .is_some_and(|e| e.sample.is_none() && now < e.expires)
    }

    pub(super) fn remember(&mut self, key: RouteKey, sample: Sample, now: Instant) {
        if self
            .entries
            .get(&key)
            .is_some_and(|entry| entry.sample.is_none() && now < entry.expires)
        {
            return;
        }
        self.insert(key, Some(sample), now, HINT_LIFETIME);
    }

    pub(super) fn rate_limited(&mut self, key: RouteKey, now: Instant) {
        self.insert(key, None, now, LIMIT_COOLDOWN);
    }

    fn insert(&mut self, key: RouteKey, sample: Option<Sample>, now: Instant, lifetime: Duration) {
        self.entries.retain(|_, entry| now < entry.expires);
        if self.entries.len() >= MAX_HINTS
            && !self.entries.contains_key(&key)
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.expires)
                .map(|(key, _)| key.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(
            key,
            Entry {
                sample,
                expires: now + lifetime,
            },
        );
    }
}

// Both a single transfer and a shared origin sample *useful* bytes. Discard
// the first tick while a retired response drains so its bandwidth is not
// attributed to the next, smaller set of lanes.
pub(super) struct Meter {
    at: Instant,
    bytes: u64,
    pub(super) settling: bool,
}

impl Meter {
    pub(super) fn new(at: Instant, bytes: u64) -> Self {
        Self {
            at,
            bytes,
            settling: false,
        }
    }

    pub(super) fn measure(
        &mut self,
        now: Instant,
        bytes: u64,
        window: Duration,
        ready: bool,
    ) -> Option<f64> {
        let elapsed = now.saturating_duration_since(self.at);
        if !ready {
            // A tick can fall between ranges while the next request is
            // awaiting headers. Keep the useful bytes for up to two ticks.
            // Prolonged stalls and retiring bodies cannot inform a new probe.
            if self.settling || elapsed >= window + Duration::from_millis(280) {
                self.at = now;
                self.bytes = bytes;
            }
            return None;
        }
        if elapsed < window {
            if self.settling && elapsed >= Duration::from_millis(100) {
                *self = Self::new(now, bytes);
            }
            return None;
        }
        let rate = bytes.saturating_sub(self.bytes) as f64 / elapsed.as_secs_f64();
        *self = Self::new(now, bytes);
        Some(rate)
    }
}

// Trials compare total useful bytes per second, not individual socket speed.
// A downward trial can continue across a plateau, but a measurable loss
// restores the previous lane. Control decisions never skip a lane count.
enum Trial {
    Up {
        from: Sample,
        missed: bool,
        first: bool,
    },
    Down {
        from: Sample,
        best: Sample,
    },
    Verify(Sample),
}

pub(crate) struct LaneTuning {
    ordered_segments: bool,
    trial: Option<Trial>,
    probe_after: Instant,
    warm: Option<Sample>,
    confirmed: Option<Sample>,
    reference: f64,
    low_rate: Option<f64>,
    recover_to: usize,
}

impl LaneTuning {
    pub(crate) fn for_segments(now: Instant) -> Self {
        Self {
            ordered_segments: true,
            ..Self::new(now, None)
        }
    }

    pub(super) fn new(now: Instant, warm: Option<Sample>) -> Self {
        Self {
            ordered_segments: false,
            trial: None,
            probe_after: now,
            warm,
            confirmed: None,
            reference: 0.0,
            low_rate: None,
            recover_to: 0,
        }
    }

    pub(super) fn initial(&self, default: usize) -> usize {
        // A previously congested route need not repeat an overloaded start.
        // A faster route still earns every increase through measurements.
        self.warm
            .map_or(default, |hint| hint.workers.clamp(1, default))
    }

    pub(crate) fn window(&self, workers: usize) -> Duration {
        if self.warm.is_some_and(|hint| workers < hint.workers) {
            WARM_WINDOW
        } else if self.recover_to >= workers
            && matches!(self.trial, Some(Trial::Up { missed: false, .. }))
            && self.reference / workers as f64 >= 512. * 1024.
        {
            // Revisit a proven lane count promptly, one measured step at a time.
            Duration::from_millis(240)
        } else if let Some(rate) = self.low_rate.or(match self.trial {
            Some(Trial::Down { from, .. }) => Some(from.rate),
            _ => None,
        }) {
            // Media prefetch already waits for at least a queue of complete
            // segments. Tiny segments can be frequent even at a low byte rate.
            if self.ordered_segments {
                return Duration::from_millis(380);
            }
            // A slow lane may deliver only one burst in a 380 ms window.
            // Wait for two or three 32 KiB bursts per lane, bounded so
            // a slow or stalled transfer can still react within a second.
            let target = if self.low_rate.is_some() { 96.0 } else { 64.0 };
            let seconds = target * 1024.0 * workers as f64 / rate;
            Duration::from_secs_f64(seconds.clamp(0.38, 0.98))
        } else if (self.confirmed.is_none() && self.reference == 0.0 && self.warm.is_none())
            || matches!(
                self.trial,
                Some(Trial::Verify(_) | Trial::Up { missed: true, .. })
            )
        {
            Duration::from_millis(380)
        } else {
            PROBE_WINDOW
        }
    }

    pub(super) fn confirmed(&self) -> Option<Sample> {
        self.confirmed
    }

    pub(crate) fn rate_limited(&mut self, now: Instant) {
        *self = Self {
            ordered_segments: self.ordered_segments,
            ..Self::new(now + Duration::from_secs(8), None)
        };
    }

    fn hold(&mut self, sample: Sample, now: Instant, seconds: u64) -> usize {
        self.low_rate = None;
        self.reference = sample.rate;
        self.confirmed = Some(sample);
        self.probe_after = now + Duration::from_secs(seconds);
        sample.workers
    }

    fn reduce(&mut self, from: Sample, best: Sample, min: usize, now: Instant) -> usize {
        if from.workers <= min {
            return self.hold(from, now, 2);
        }
        if let Some(confirmed) = self.confirmed {
            self.recover_to = self.recover_to.max(confirmed.workers);
        }
        self.trial = Some(Trial::Down { from, best });
        self.confirmed = None;
        self.low_rate = None;
        from.workers - 1
    }

    pub(crate) fn sample(
        &mut self,
        workers: usize,
        min: usize,
        max: usize,
        rate: f64,
        now: Instant,
    ) -> usize {
        // Silence during a stall is not evidence that a smaller budget helps.
        if rate <= 0.0 {
            return workers;
        }
        let current = Sample { workers, rate };
        // An extra lane at 63 can only add about 1.6% on a linear link.
        let gain = |n: usize| 1.0 + (0.4 / n as f64).clamp(0.01, 0.04);
        if let Some(hint) = self.warm
            && workers < hint.workers.min(max)
        {
            let expected = hint.rate * workers as f64 / hint.workers as f64;
            if rate >= expected * 0.55 {
                return workers + 1;
            }
            self.warm = None;
            self.reference = rate;
            return workers;
        }
        let warmed = self.warm.take().is_some();
        match self.trial.take() {
            Some(Trial::Verify(previous)) => {
                // If undoing the last increase restored throughput, that lane
                // caused the loss. Only keep going down when the link itself fell.
                if rate >= previous.rate * 0.9 {
                    return self.hold(current, now, 2);
                }
                return self.reduce(current, current, min, now);
            }
            Some(Trial::Down { from, best }) => {
                // A sparse stream can gain or lose a whole burst at either
                // edge of a window. During a confirmed collapse require a
                // clearer loss, or one extra flat step, before reversing.
                let sparse = !self.ordered_segments
                    && best.rate < self.reference * 0.65
                    && best.rate < best.workers as f64 * 256. * 1024.;
                let (keep, flat_steps) = if sparse { (0.68, 3) } else { (0.93, 2) };
                if rate < best.rate * keep {
                    return self.hold(from, now, 2);
                }
                // Buffered bytes can mask the cost of closing a lane for a
                // short window. Require a measurable gain to keep descending
                // through repeated flat steps, or go back one before the tail.
                let best = if rate >= best.rate * gain(best.workers) {
                    current
                } else if best.workers.saturating_sub(workers) >= flat_steps {
                    return self.hold(from, now, 2);
                } else {
                    best
                };
                return self.reduce(current, best, min, now);
            }
            Some(Trial::Up {
                from,
                missed,
                first,
            }) if rate < from.rate * gain(from.workers) => {
                if !missed {
                    self.trial = Some(Trial::Up {
                        from,
                        missed: true,
                        first,
                    });
                    return workers;
                }
                // At cold start there is no evidence that even the initial
                // concurrency is useful. Explore below it on a flat first trial.
                if first {
                    return self.reduce(current, current, min, now);
                }
                if rate < from.rate * 0.92 {
                    // At the hard floor no further reduction is possible.
                    // Skip the verification window and check for recovery sooner.
                    if from.workers == min {
                        return self.hold(from, now, 1);
                    }
                    self.trial = Some(Trial::Verify(from));
                    return from.workers;
                }
                return self.hold(
                    from,
                    now,
                    if from.workers < self.recover_to { 2 } else { 8 },
                );
            }
            None if workers > min && rate < self.reference * 0.82 => {
                if self.low_rate.replace(rate).is_some() {
                    return self.reduce(current, current, min, now);
                }
                return workers;
            }
            _ => (),
        }
        self.low_rate = None;
        if now < self.probe_after {
            return workers;
        }
        let first = self.confirmed.is_none() && !warmed;
        // Lite and media prefetch start at their ceiling. With a slow but
        // perfectly steady link they have no higher count to compare against.
        // Take a second baseline before testing one lane below the ceiling.
        if first && workers == max && workers > min {
            if self.reference == 0.0 {
                self.reference = rate;
                return workers;
            }
            if (rate - self.reference).abs() <= self.reference * 0.10 {
                self.confirmed = Some(current);
                return self.reduce(current, current, min, now);
            }
        }
        if workers >= self.recover_to {
            self.recover_to = 0;
        }
        self.confirmed = Some(current);
        // At a hard ceiling a gradual fall can evade a previous-window
        // comparison. Keep a slowly decaying reference for that case.
        self.reference = if workers == max {
            rate.max(self.reference * 0.98)
        } else {
            rate
        };
        if workers < max {
            self.trial = Some(Trial::Up {
                from: current,
                missed: false,
                first,
            });
            workers + 1
        } else {
            workers
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_handoff_delays_sampling_without_losing_a_window_of_goodput() {
        let now = Instant::now();
        let mut meter = Meter::new(now, 100);
        let mut tick = |ms, bytes, ready| {
            meter.measure(now + Duration::from_millis(ms), bytes, PROBE_WINDOW, ready)
        };
        assert_eq!(tick(700, 800, false), None);
        assert!((tick(840, 940, true).unwrap() - 1000.).abs() < 1e-9);
        assert_eq!(tick(1850, 1000, false), None);
        assert_eq!(tick(1990, 1140, true), None);
        assert!((tick(2550, 1700, true).unwrap() - 1000.).abs() < 1e-9);
    }

    #[test]
    fn a_retired_lane_does_not_skew_the_next_measurement() {
        let now = Instant::now();
        let mut meter = Meter::new(now, 5000);
        meter.settling = true;
        let mut sample =
            |ms, bytes| meter.measure(now + Duration::from_millis(ms), bytes, PROBE_WINDOW, true);
        assert_eq!(sample(0, 5000), None);
        assert_eq!(sample(140, 6000), None);
        assert_eq!(sample(700, 6560), None);
        assert_eq!(sample(1140, 7000), Some(1000.));
    }

    #[test]
    fn a_cold_ceiling_compares_the_lower_lane_and_reverts_if_needed() {
        let now = Instant::now();
        for (rate, wanted) in [(180., 1), (50., 2)] {
            let mut tuning = LaneTuning::new(now, None);
            assert_eq!(tuning.sample(2, 1, 2, 100., now), 2);
            assert_eq!(tuning.sample(2, 1, 2, 99., now), 1);
            assert_eq!(tuning.sample(1, 1, 2, rate, now), wanted);
            assert_eq!(tuning.sample(wanted, 1, 2, 100., now), wanted);
        }
    }

    #[test]
    fn small_fluctuations_at_low_concurrency_do_not_trigger_larger_probes() {
        let now = Instant::now();
        let mut tuning = LaneTuning::new(now, None);
        assert_eq!(tuning.sample(6, 1, 64, 100., now), 7);
        assert_eq!(tuning.sample(7, 1, 64, 102., now), 7);
        assert_eq!(tuning.sample(7, 1, 64, 101., now), 6);
    }

    #[test]
    fn a_bad_probe_at_the_floor_can_recover_without_a_second_reduction_trial() {
        let now = Instant::now();
        let mut tuning = LaneTuning::new(now, None);
        let mut lanes = 2;
        for (second, speed, expected) in [
            (0, 130., 2),
            (1, 130., 1),
            (2, 200., 1),
            (4, 200., 2),
            (5, 130., 2),
            (6, 130., 1),
            (7, 200., 2),
            (8, 400., 2),
        ] {
            lanes = tuning.sample(lanes, 1, 2, speed, now + Duration::from_secs(second));
            assert_eq!(lanes, expected);
        }
    }

    #[test]
    fn a_gradual_decline_at_the_ceiling_is_not_lost_to_smoothing() {
        let now = Instant::now();
        let mut tuning = LaneTuning::new(now, None);
        let mut lanes = tuning.sample(7, 1, 8, 86., now);
        for speed in [100., 92., 84., 76., 68.] {
            lanes = tuning.sample(lanes, 1, 8, speed, now);
        }
        assert_eq!(lanes, 7);
    }

    #[test]
    fn warm_probe_still_adds_one_lane_and_discards_stale_rates() {
        let now = Instant::now();
        let hint = Sample {
            workers: 10,
            rate: 1_000.0,
        };
        let mut warm = LaneTuning::new(now, Some(hint));
        let mut lanes = 6;
        for expected in 7..=10 {
            assert_eq!(warm.window(lanes), WARM_WINDOW);
            lanes = warm.sample(lanes, 1, 64, (lanes * 100) as f64, now);
            assert_eq!(lanes, expected);
        }
        assert_eq!(warm.window(lanes), PROBE_WINDOW);
        assert_eq!(warm.sample(lanes, 1, 64, 1_000.0, now), 11);
        assert_eq!(warm.confirmed(), Some(hint));
        let mut slow = LaneTuning::new(now, Some(hint));
        assert_eq!(slow.sample(6, 1, 64, 200.0, now), 6);
        assert_eq!(slow.window(6), PROBE_WINDOW);
    }

    #[test]
    fn reacts_to_a_sustained_drop_during_cooldown_and_recovers() {
        let now = Instant::now();
        let mut tuning = LaneTuning::new(now, None);
        let mut lanes = 5;
        let mut tick = |second, rate| {
            lanes = tuning.sample(lanes, 1, 8, rate, now + Duration::from_secs(second));
            lanes
        };
        assert_eq!(tick(0, 50.0), 6);
        assert_eq!(tick(1, 60.0), 7);
        assert_eq!(tick(2, 60.0), 7);
        assert_eq!(tick(3, 60.0), 6);
        assert_eq!(tick(4, 30.0), 6);
        assert_eq!(tick(5, 60.0), 6, "a single slow window is ignored");
        assert_eq!(tick(6, 28.0), 6);
        assert_eq!(tick(7, 29.0), 5);
        assert_eq!(tick(8, 34.0), 4);
        assert_eq!(tick(9, 39.0), 3);
        assert_eq!(tick(10, 29.0), 4, "restore the faster budget");
        assert_eq!(tick(11, 39.0), 4);
        assert_eq!(tick(12, 40.0), 5);
        assert_eq!(tick(13, 50.0), 6);
    }

    #[test]
    fn undoing_a_bad_probe_keeps_the_last_fast_count_and_tracks_recovery() {
        let now = Instant::now();
        let mut tuner = LaneTuning::new(now, None);
        let mut lanes = 5;
        for (second, speed, expected) in [
            (0, 5., 6),
            (1, 6., 7),
            (2, 4., 7),
            (3, 4., 6),
            (4, 6., 6),
            (5, 2., 6),
            (6, 2., 5),
            (7, 3., 4),
            (8, 4., 3),
            (9, 3., 4),
            (10, 4., 4),
            (11, 4., 5),
            (12, 5., 6),
        ] {
            lanes = tuner.sample(
                lanes,
                1,
                64,
                speed * 1048576.,
                now + Duration::from_secs(second),
            );
            assert_eq!(lanes, expected, "at {second}");
        }
        assert!(tuner.window(lanes) < PROBE_WINDOW);
    }

    #[test]
    fn sparse_arrivals_get_a_longer_but_bounded_sample_window() {
        let now = Instant::now();
        let mut tuning = LaneTuning::new(now, None);
        let mib = 1024. * 1024.;
        for (lanes, rate) in [(15, 30.), (16, 32.), (17, 32.), (17, 32.), (16, 1.6)] {
            tuning.sample(lanes, 1, 64, rate * mib, now);
        }
        assert!(tuning.window(16) > PROBE_WINDOW);
        assert_eq!(tuning.sample(16, 1, 64, 1.6 * mib, now), 15);
        assert!(tuning.window(15) > Duration::from_millis(500));
        assert!(tuning.window(15) <= Duration::from_secs(1));
        // A burst straddled the first measurement. The following samples
        // must be able to confirm a faster route with fewer active workers.
        let mut lanes = 15;
        for (rate, expected) in [
            (1.35, 14),
            (1.90, 13),
            (2.13, 12),
            (2.45, 11),
            (2.42, 10),
            (2.89, 9),
            (3.12, 8),
            (4.00, 7),
            (5.09, 6),
            (6.78, 5),
            (9.98, 4),
            (8.01, 5),
        ] {
            lanes = tuning.sample(lanes, 1, 64, rate * mib, now);
            assert_eq!(lanes, expected);
        }
        assert_eq!(tuning.confirmed().unwrap().workers, 5);
    }

    #[test]
    fn a_plateau_cannot_retire_the_entire_fanout_on_buffered_bytes() {
        let now = Instant::now();
        let mut tuning = LaneTuning::new(now, None);
        let mut lanes = 6;
        for (rate, expected) in [
            (800., 7),
            (800., 7),
            (800., 6),
            (807., 5),
            (803., 6),
            (800., 6),
            (800., 6),
            // A later, real slowdown must still be handled during the hold.
            (400., 6),
            (400., 5),
            (480., 4),
            (560., 3),
            (450., 4),
        ] {
            lanes = tuning.sample(lanes, 1, 64, rate, now);
            assert_eq!(lanes, expected);
        }
    }

    #[test]
    fn an_overloaded_start_searches_below_initial_but_respects_each_job() {
        let now = Instant::now();
        let mut tuning = LaneTuning::new(now, None);
        let mut lanes = 6;
        for (rate, expected) in [
            (20., 7),
            (20., 7),
            (20., 6),
            (20., 5),
            (25., 4),
            (30., 3),
            (34., 3),
        ] {
            lanes = tuning.sample(lanes, 3, 64, rate, now);
            assert_eq!(lanes, expected);
        }
        assert_eq!(tuning.confirmed().unwrap().workers, 3);
        tuning.rate_limited(now);
        assert!(tuning.confirmed().is_none());
        assert_eq!(tuning.sample(3, 3, 64, 100., now), 3);
    }

    #[test]
    fn a_slow_route_can_start_the_next_transfer_below_the_default() {
        let now = Instant::now();
        let cold = LaneTuning::new(now, None);
        assert_eq!(cold.initial(6), 6);
        for (hint, start) in [(2, 2), (9, 6)] {
            let mut warm = LaneTuning::new(
                now,
                Some(Sample {
                    workers: hint,
                    rate: 100.,
                }),
            );
            assert_eq!(warm.initial(6), start);
            assert_eq!(warm.sample(start, 1, 64, 100., now), start + 1);
        }
    }

    #[test]
    fn rate_limit_clears_shared_hint_until_cooldown_expires() {
        let now = Instant::now();
        let key = RouteKey {
            origin: "https://example.test".into(),
            local: None,
            allow_private: false,
        };
        let hint = Sample {
            workers: 10,
            rate: 1_000.0,
        };
        let mut history = WarmStarts::default();
        history.remember(key.clone(), hint, now);
        assert_eq!(history.get(&key, now), Some(hint));
        assert_eq!(history.get(&key, now + HINT_LIFETIME), None);
        history.rate_limited(key.clone(), now);
        history.remember(key.clone(), hint, now + Duration::from_secs(1));
        assert_eq!(history.get(&key, now + Duration::from_secs(1)), None);
        history.remember(key.clone(), hint, now + LIMIT_COOLDOWN);
        assert_eq!(history.get(&key, now + LIMIT_COOLDOWN), Some(hint));
    }
}
