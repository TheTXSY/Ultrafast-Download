use crate::{JobRecord, Phase, Progress, ProgressHandler, Store, storage::unix_time};
use anyhow::Result;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub(super) struct Tracker {
    id: String,
    phase: Phase,
    phase_since: Instant,
    pub(super) received: u64,
    pub(super) total: Option<u64>,
    samples: VecDeque<(Instant, u64)>,
    handler: ProgressHandler,
    pub(super) insights: std::sync::Arc<std::sync::Mutex<Option<crate::TransferInsights>>>,
}

impl Tracker {
    pub(super) fn new(id: String, handler: ProgressHandler) -> Self {
        Self {
            id,
            phase: Phase::Queued,
            phase_since: Instant::now(),
            received: 0,
            total: None,
            samples: VecDeque::new(),
            handler,
            insights: Default::default(),
        }
    }

    pub(super) fn bytes(&mut self, received: u64, total: Option<u64>) {
        let now = Instant::now();
        if received < self.received {
            self.samples.clear();
        }
        if self.samples.is_empty() {
            self.samples.push_back((now, received));
        }
        while self
            .samples
            .get(1)
            .is_some_and(|(time, _)| now.duration_since(*time) >= Duration::from_secs(1))
        {
            self.samples.pop_front();
        }
        self.received = received;
        self.total = total;
        let recent =
            received.saturating_sub(self.samples.front().map_or(received, |(_, size)| *size));
        let remaining = self.samples.front().and_then(|(time, _)| {
            let span = now.duration_since(*time).as_secs_f64();
            let total = total?;
            (self.phase == Phase::Downloading && recent > 0 && span >= 0.65 && total > received)
                .then(|| (((total - received) as f64 * span / recent as f64).ceil() as u64).max(1))
        });
        self.samples.push_back((now, received));
        self.emit(recent, "", remaining, None);
    }

    pub(super) fn phase(
        &mut self,
        record: &mut JobRecord,
        phase: Phase,
        detail: &str,
        store: &Store,
    ) -> Result<()> {
        let now = Instant::now();
        let elapsed = self.phase_since.elapsed().as_millis() as u64;
        let total = record.elapsed_ms.entry(self.phase).or_default();
        *total = total.saturating_add(elapsed);
        self.phase_since = now;
        self.phase = phase;
        record.phase = phase;
        record.insights = *self.insights.lock().unwrap();
        record.received = self.received;
        record.total = self.total;
        record.detail = detail.to_owned();
        record.updated_at = unix_time();
        if phase == Phase::AwaitingScan
            && let Ok(settings) = store.settings()
        {
            // If the user tightened the policy during inspection, a subsequent
            // retry must remember that choice even after a restart.
            let current = crate::ScanPolicy::for_level(settings.security, &settings);
            record.scan_policy = Some(record.scan_policy.unwrap_or_default().combined(current));
        }
        store.save_job(record)?;
        let _ = store.log(&serde_json::json!({"time": record.updated_at, "id": record.id, "phase": phase, "bytes": record.received}));
        self.samples.clear();
        self.emit(0, detail, None, None);
        Ok(())
    }

    pub(super) fn emit(
        &self,
        recent_bytes: u64,
        detail: &str,
        remaining_seconds: Option<u64>,
        processing_fraction: Option<f64>,
    ) {
        (self.handler)(Progress {
            id: self.id.clone(),
            insights: *self.insights.lock().unwrap(),
            phase: self.phase,
            received: self.received,
            total: self.total,
            recent_bytes,
            detail: detail.into(),
            remaining_seconds,
            processing_fraction,
        });
    }
}
