//! Optional, bounded cross-process hints for public HTTPS transfers only.
//! A hint shortens probe windows. It never grants extra connections.
use super::{RangeJob, tuning::Sample};
use crate::{
    Store,
    storage::{read_bounded, sha256, unix_time, write_json},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};

const LIFETIME: u64 = 1800;
const LIMIT: usize = 32;

#[derive(Serialize, Deserialize)]
struct Hint {
    key: String,
    time: u64,
    workers: usize,
    rate: u64,
}

fn load(store: &Store, now: u64) -> Vec<Hint> {
    let path = store.root().join("cache/routes-v1.json");
    let mut hints: Vec<Hint> = read_bounded(&path, 16384)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    hints.retain(|h| {
        h.key.len() == 64
            && h.key.bytes().all(|b| b.is_ascii_hexdigit())
            && h.time <= now
            && now - h.time < LIFETIME
            && (1..=64).contains(&h.workers)
            && (1..=1 << 40).contains(&h.rate)
    });
    hints.truncate(LIMIT);
    hints
}

fn key(job: &RangeJob) -> Option<String> {
    let [source] = job.sources.as_slice() else {
        return None;
    };
    if job.allow_private || source.local.is_some() || source.url.scheme() != "https" {
        return None;
    }
    Some(sha256(source.url.origin().ascii_serialization().as_bytes()))
}

pub(super) fn read(store: &Store, job: &RangeJob) -> Option<Sample> {
    let hash = key(job)?;
    let now = unix_time();
    let entry = load(store, now).into_iter().find(|h| h.key == hash)?;
    let cap = entry.workers.min(job.max_workers);
    let age = (now - entry.time) as f64 / LIFETIME as f64;
    let baseline = cap.min(job.initial_workers);
    let workers = cap - ((cap - baseline) as f64 * age).round() as usize;
    Some(Sample {
        workers,
        rate: entry.rate as f64 * workers as f64 / entry.workers as f64,
    })
}

fn update(store: &Store, hash: String, sample: Option<Sample>) -> Result<()> {
    let _lock = store.task_lock(&sha256(b"ufd-route-history"))?;
    if !store.settings()?.route_history {
        return Ok(());
    }
    let now = unix_time();
    let mut hints = load(store, now);
    hints.retain(|h| h.key != hash);
    if let Some(sample) = sample {
        hints.insert(
            0,
            Hint {
                key: hash,
                time: now,
                workers: sample.workers,
                rate: sample.rate as u64,
            },
        );
    }
    hints.truncate(LIMIT);
    write_json(&store.root().join("cache/routes-v1.json"), &hints)
}

pub(super) fn save(store: Option<&Store>, job: &RangeJob, sample: Option<Sample>) {
    if let Some(store) = store
        && let Some(hash) = key(job)
    {
        // Diagnostics and tuning must not turn a delivered file into a failed task.
        let _ = update(store, hash, sample);
    }
}

impl Store {
    pub fn clear_route_history(&self) -> Result<()> {
        let _lock = self.task_lock(&sha256(b"ufd-route-history"))?;
        let path = self.root().join("cache/routes-v1.json");
        if path.try_exists()? {
            write_json(&path, &Vec::<Hint>::new())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_bounded_lifetime_and_clear() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::open(tmp.path())?;
        let key = sha256(b"https://example.org");
        let sample = Some(Sample {
            workers: 9,
            rate: 456000.0,
        });
        update(&store, key.clone(), sample)?;
        assert!(load(&store, unix_time()).is_empty());
        store.update_settings(|s| {
            s.route_history = true;
            Ok(())
        })?;
        update(&store, key, sample)?;
        let now = unix_time();
        assert_eq!(load(&store, now).len(), 1);
        assert!(load(&store, now + LIFETIME).is_empty());
        assert!(load(&store, now - 30).is_empty());
        store.clear_route_history()?;
        assert!(load(&store, now).is_empty());
        Ok(())
    }
}
