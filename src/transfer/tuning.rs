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
    workers: usize,
    rate: f64,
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

pub(super) struct UltraTuning {
    baseline: Option<f64>,
    missed_gain: bool,
    probe_after: Instant,
    warm: Option<Sample>,
    confirmed: Option<Sample>,
}

impl UltraTuning {
    pub(super) fn new(now: Instant, warm: Option<Sample>) -> Self {
        Self {
            baseline: None,
            missed_gain: false,
            probe_after: now,
            warm,
            confirmed: None,
        }
    }

    pub(super) fn window(&self, workers: usize) -> Duration {
        if self.warm.is_some_and(|hint| workers < hint.workers) {
            WARM_WINDOW
        } else {
            PROBE_WINDOW
        }
    }

    pub(super) fn confirmed(&self) -> Option<Sample> {
        self.confirmed
    }

    pub(super) fn rate_limited(&mut self, now: Instant) {
        *self = Self::new(now + Duration::from_secs(8), None);
    }

    pub(super) fn sample(
        &mut self,
        workers: usize,
        max_workers: usize,
        rate: f64,
        now: Instant,
    ) -> usize {
        if now < self.probe_after {
            return workers;
        }
        if let Some(hint) = self.warm
            && workers < hint.workers.min(max_workers)
        {
            let expected = hint.rate * workers as f64 / hint.workers as f64;
            if rate >= expected * 0.55 {
                return workers + 1;
            }
            self.warm = None;
            return workers;
        }
        self.warm = None;
        if self.baseline.is_some_and(|baseline| rate < baseline * 1.01) {
            if !self.missed_gain {
                self.missed_gain = true;
                return workers;
            }
            self.baseline = None;
            self.missed_gain = false;
            self.probe_after = now + Duration::from_secs(8);
            return workers.saturating_sub(1).max(1);
        }
        self.missed_gain = false;
        if rate > 0.0 {
            self.confirmed = Some(Sample { workers, rate });
            if workers < max_workers {
                self.baseline = Some(rate);
                return workers + 1;
            }
        }
        self.baseline = None;
        workers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_probe_still_adds_one_lane_and_discards_stale_rates() {
        let now = Instant::now();
        let hint = Sample {
            workers: 10,
            rate: 1_000.0,
        };
        let mut warm = UltraTuning::new(now, Some(hint));
        let mut lanes = 6;
        for expected in 7..=10 {
            assert_eq!(warm.window(lanes), WARM_WINDOW);
            lanes = warm.sample(lanes, 64, (lanes * 100) as f64, now);
            assert_eq!(lanes, expected);
        }
        assert_eq!(warm.window(lanes), PROBE_WINDOW);
        assert_eq!(warm.sample(lanes, 64, 1_000.0, now), 11);
        assert_eq!(warm.confirmed(), Some(hint));
        let mut slow = UltraTuning::new(now, Some(hint));
        assert_eq!(slow.sample(6, 64, 200.0, now), 6);
        assert_eq!(slow.window(6), PROBE_WINDOW);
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
