use super::tuning::{LaneTuning, Meter, Sample};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub(super) struct Origins(Arc<Mutex<HashMap<String, Weak<Mutex<Origin>>>>>);

impl Origins {
    pub(super) fn join(
        &self,
        key: String,
        initial: usize,
        maximum: usize,
        warm: Option<Sample>,
        now: Instant,
    ) -> OriginJob {
        let origin = {
            let mut origins = self.0.lock().unwrap();
            origins.retain(|_, origin| origin.strong_count() > 0);
            if let Some(existing) = origins.get(&key).and_then(Weak::upgrade) {
                existing
            } else {
                let origin = Arc::new(Mutex::new(Origin::new(initial, maximum, warm, now)));
                origins.insert(key, Arc::downgrade(&origin));
                origin
            }
        };
        let id = origin.lock().unwrap().join(now);
        OriginJob { origin, id }
    }
}

pub(super) struct OriginJob {
    origin: Arc<Mutex<Origin>>,
    id: u64,
}

impl OriginJob {
    pub(super) fn start(&self, restored: u64, now: Instant) {
        let mut origin = self.origin.lock().unwrap();
        origin.jobs.get_mut(&self.id).unwrap().seen = restored;
        if origin.jobs.len() == 1 && origin.held == 0 {
            origin.meter = Meter::new(now, origin.bytes);
        }
    }

    pub(super) fn prioritize(&self, preview: bool, tail: bool) {
        self.origin
            .lock()
            .unwrap()
            .jobs
            .get_mut(&self.id)
            .unwrap()
            .priority = if preview { 2 } else { u8::from(tail) };
    }

    pub(super) fn demand(&self, lanes: usize) {
        self.origin
            .lock()
            .unwrap()
            .jobs
            .get_mut(&self.id)
            .unwrap()
            .demand = lanes;
    }

    pub(super) fn try_lane(&self) -> Option<OriginLane> {
        self.origin
            .lock()
            .unwrap()
            .take(self.id)
            .then(|| OriginLane {
                origin: self.origin.clone(),
                id: self.id,
            })
    }

    pub(super) fn observe(&self, bytes: u64, receiving: usize, now: Instant) {
        self.origin
            .lock()
            .unwrap()
            .observe(self.id, bytes, receiving, now);
    }

    pub(super) fn rate_limited(&self, now: Instant) {
        self.origin.lock().unwrap().rate_limited(now);
    }

    pub(super) fn excess(&self) -> usize {
        let origin = self.origin.lock().unwrap();
        let excess = origin.held.saturating_sub(origin.budget);
        if excess == 0 {
            return 0;
        }
        let held = origin.jobs[&self.id].held;
        excess.min(held.saturating_sub(origin.share(self.id)))
    }

    pub(super) fn confirmed(&self) -> Option<Sample> {
        let origin = self.origin.lock().unwrap();
        (!origin.shared)
            .then(|| origin.tuning.confirmed())
            .flatten()
    }
}

impl Drop for OriginJob {
    fn drop(&mut self) {
        let mut origin = self.origin.lock().unwrap();
        origin.jobs.remove(&self.id);
        origin.reset_shared(Instant::now());
    }
}

pub(super) struct OriginLane {
    origin: Arc<Mutex<Origin>>,
    id: u64,
}

impl Drop for OriginLane {
    fn drop(&mut self) {
        let mut origin = self.origin.lock().unwrap();
        origin.held -= 1;
        if let Some(job) = origin.jobs.get_mut(&self.id) {
            job.held -= 1;
        }
    }
}

#[derive(Default)]
struct Job {
    priority: u8,
    demand: usize,
    held: usize,
    receiving: usize,
    seen: u64,
}

struct Origin {
    jobs: BTreeMap<u64, Job>,
    next_id: u64,
    maximum: usize,
    budget: usize,
    held: usize,
    bytes: u64,
    meter: Meter,
    tuning: LaneTuning,
    shared: bool,
    cooldown_until: Instant,
}

impl Origin {
    fn new(initial: usize, maximum: usize, warm: Option<Sample>, now: Instant) -> Self {
        let tuning = LaneTuning::new(now, warm);
        Self {
            jobs: BTreeMap::new(),
            next_id: 0,
            maximum,
            budget: tuning.initial(initial),
            held: 0,
            bytes: 0,
            meter: Meter::new(now, 0),
            tuning,
            shared: false,
            cooldown_until: now,
        }
    }

    fn join(&mut self, now: Instant) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.jobs.insert(id, Job::default());
        self.budget = self.budget.max(self.jobs.len()).min(self.maximum);
        if self.jobs.len() > 1 {
            self.shared = true;
            self.reset_shared(now);
        }
        id
    }

    fn reset_shared(&mut self, now: Instant) {
        if self.shared {
            self.tuning = LaneTuning::new(now.max(self.cooldown_until), None);
            self.meter = Meter::new(now, self.bytes);
        }
    }

    fn share(&self, id: u64) -> usize {
        if self.jobs.len() == 1 {
            return self.budget.min(self.jobs[&id].demand);
        }
        let mut available = self.budget;
        let mut share = 0;
        for level in 1..=self.budget {
            // Everyone gets a first lane. Assign spare capacity in priority
            // order on subsequent rounds without starving background jobs.
            for priority in (0..=2).rev() {
                for (other, job) in &self.jobs {
                    if (if level == 1 { 0 } else { job.priority }) == priority
                        && job.demand >= level
                    {
                        share += usize::from(*other == id);
                        available -= 1;
                        if available == 0 {
                            return share;
                        }
                    }
                }
            }
        }
        share
    }

    fn take(&mut self, id: u64) -> bool {
        let job = &self.jobs[&id];
        if job.demand <= job.held {
            return false;
        }
        // Let a newly queued job start while older leases drain into their new shares.
        if self.held < self.budget {
            if job.held >= self.share(id) {
                return false;
            }
        } else if !self.shared || job.held != 0 || self.held >= self.maximum {
            return false;
        }
        self.jobs.get_mut(&id).unwrap().held += 1;
        self.held += 1;
        true
    }

    fn observe(&mut self, id: u64, bytes: u64, receiving: usize, now: Instant) {
        let job = self.jobs.get_mut(&id).unwrap();
        job.receiving = receiving.min(job.held);
        self.bytes += bytes.saturating_sub(job.seen);
        job.seen = job.seen.max(bytes);
        let demand: usize = self.jobs.values().map(|job| job.demand).sum();
        let receiving: usize = self
            .jobs
            .values()
            .map(|job| job.receiving.min(job.held))
            .sum();
        let ready = now >= self.cooldown_until
            && self.held == self.budget
            && receiving == self.budget
            && demand > self.budget;
        let Some(rate) =
            self.meter
                .measure(now, self.bytes, self.tuning.window(self.budget), ready)
        else {
            return;
        };
        let floor = self.jobs.len().clamp(1, self.maximum);
        let next = self
            .tuning
            .sample(self.budget, floor, self.maximum, rate, now);
        self.meter.settling = next < self.budget;
        self.budget = next;
    }

    fn rate_limited(&mut self, now: Instant) {
        if now >= self.cooldown_until {
            self.budget = self
                .budget
                .saturating_sub(1)
                .max(self.jobs.len().clamp(1, self.maximum));
        }
        self.cooldown_until = now + Duration::from_secs(8);
        self.reset_shared(now);
        self.tuning.rate_limited(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_only_borrows_spare_lanes() {
        let origins = Origins::default();
        let now = Instant::now();
        let a = origins.join("http://origin".into(), 5, 64, None, now);
        let b = origins.join("http://origin".into(), 5, 64, None, now);
        a.demand(8);
        b.demand(8);
        b.prioritize(false, true);
        let share = |job: &OriginJob| job.origin.lock().unwrap().share(job.id);
        assert_eq!((share(&a), share(&b)), (2, 3));
        a.prioritize(true, false);
        assert_eq!((share(&a), share(&b)), (3, 2));
        a.origin.lock().unwrap().budget = 2;
        assert_eq!((share(&a), share(&b)), (1, 1));
    }

    #[test]
    fn active_jobs_share_lanes_and_reuse_capacity_after_completion() {
        let origins = Origins::default();
        let now = Instant::now();
        let a = origins.join("http://origin".into(), 6, 64, None, now);
        let b = origins.join("http://origin".into(), 6, 64, None, now);
        let c = origins.join("http://origin".into(), 6, 64, None, now);
        for job in [&a, &b, &c] {
            job.demand(16);
        }
        let a_lanes = [a.try_lane().unwrap(), a.try_lane().unwrap()];
        let b_lanes = [b.try_lane().unwrap(), b.try_lane().unwrap()];
        let c_lanes = [c.try_lane().unwrap(), c.try_lane().unwrap()];
        assert!(a.try_lane().is_none());
        assert!(b.try_lane().is_none());
        assert!(c.try_lane().is_none());
        drop(a_lanes);
        drop(a);
        assert!(b.try_lane().is_some());
        assert!(c.try_lane().is_some());
        drop((b_lanes, c_lanes));
    }

    #[test]
    fn a_new_job_can_start_while_older_ranges_finish() {
        let origins = Origins::default();
        let now = Instant::now();
        let a = origins.join("http://origin".into(), 6, 64, None, now);
        a.demand(16);
        let old: Vec<_> = (0..6).map(|_| a.try_lane().unwrap()).collect();
        let b = origins.join("http://origin".into(), 6, 64, None, now);
        b.demand(16);
        let new = b.try_lane().unwrap();
        assert!(b.try_lane().is_none());
        assert!(a.try_lane().is_none());
        assert_eq!(a.excess(), 1);
        assert_eq!(b.excess(), 0);
        drop((old, new));
        assert!(b.try_lane().is_some());
    }

    #[test]
    fn restored_bytes_are_not_counted_as_network_traffic() {
        let origins = Origins::default();
        let now = Instant::now();
        let first = origins.join("http://origin".into(), 6, 64, None, now);
        let resumed = origins.join("http://origin".into(), 6, 64, None, now);
        first.observe(129, 0, now);
        resumed.start(1024 * 1024, now);
        resumed.observe(1024 * 1024 + 64, 0, now);
        assert_eq!(first.origin.lock().unwrap().bytes, 193);
    }

    #[test]
    fn one_shared_probe_then_reduce_lanes_when_bandwidth_falls() {
        let now = Instant::now();
        let mut origin = Origin::new(6, 64, None, now);
        let a = origin.join(now);
        let b = origin.join(now);
        for id in [a, b] {
            origin.jobs.get_mut(&id).unwrap().demand = 16;
            for _ in 0..3 {
                assert!(origin.take(id));
            }
        }
        let tick = |origin: &mut Origin, a_bytes, b_bytes, second| {
            let t = now + Duration::from_secs(second);
            origin.observe(a, a_bytes, 3, t);
            origin.observe(b, b_bytes, 3, t);
        };
        tick(&mut origin, 4000, 4000, 1);
        assert_eq!(origin.budget, 6, "both jobs must have data before probing");
        tick(&mut origin, 8000, 8000, 2);
        assert_eq!(origin.budget, 7, "one origin-wide increase");
        assert!(origin.take(a));
        origin.observe(a, 9000, 4, now + Duration::from_secs(3));
        origin.observe(a, 13000, 4, now + Duration::from_secs(4));
        assert_eq!(origin.budget, 6);
        origin.jobs.get_mut(&a).unwrap().held -= 1;
        origin.held -= 1;
        origin.observe(a, 17200, 3, now + Duration::from_secs(5));
        assert_eq!(origin.budget, 5);
        origin.jobs.get_mut(&b).unwrap().held -= 1;
        origin.held -= 1;
        origin.observe(a, 19900, 3, now + Duration::from_secs(6));
        assert_eq!(
            origin.budget, 6,
            "restore a lane if the downward probe lost throughput"
        );
    }
}
