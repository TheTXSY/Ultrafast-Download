use super::{Bounds, RangeJob};
use crate::{
    storage::{atomic_write, hash_span, metadata_json, read_json},
    transfer::MAX_BLOCKS,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
};
use tokio::fs::File;
use tokio_util::sync::CancellationToken;

pub(super) const MAX_CHECKPOINT_RANGES: usize = 2 * MAX_BLOCKS as usize;

#[derive(Deserialize, Serialize)]
pub(super) struct Checkpoint {
    identity: String,
    total: u64,
    pub(super) block_size: u64,
    // The 0.1.12 journal used fixed block indices.
    #[serde(default)]
    blocks: BTreeMap<u64, String>,
    #[serde(default)]
    ranges: BTreeMap<u64, VerifiedRange>,
}

#[derive(Deserialize, Serialize)]
struct VerifiedRange {
    end: u64,
    sha256: String,
}

impl Checkpoint {
    pub(super) async fn restore(
        job: &RangeJob,
        file: &mut File,
        cancel: &CancellationToken,
    ) -> Result<(Self, u64, VecDeque<Bounds>)> {
        let old = read_json::<Checkpoint>(&job.checkpoint_path).ok();
        let mut checkpoint = match old {
            Some(old)
                if old.identity == job.identity
                    && old.total == job.total
                    && old.block_size > 0
                    && job.total.div_ceil(old.block_size) <= MAX_BLOCKS
                    && file.metadata().await?.len() == job.total =>
            {
                old
            }
            _ => {
                file.set_len(0).await?;
                file.set_len(job.total).await?;
                file.sync_all().await?;
                Checkpoint {
                    identity: job.identity.clone(),
                    total: job.total,
                    block_size: job.block_size,
                    blocks: BTreeMap::new(),
                    ranges: BTreeMap::new(),
                }
            }
        };
        let count = job.total.div_ceil(checkpoint.block_size);
        for (index, sha256) in std::mem::take(&mut checkpoint.blocks) {
            if index < count {
                let bounds = Bounds::new(index, checkpoint.block_size, job.total);
                checkpoint
                    .ranges
                    .entry(bounds.start)
                    .or_insert(VerifiedRange {
                        end: bounds.end,
                        sha256,
                    });
            }
        }
        let (complete, pending) = checkpoint.verify(file, cancel).await?;
        checkpoint.save(&job.checkpoint_path).await?;
        Ok((checkpoint, complete, pending))
    }

    async fn verify(
        &mut self,
        file: &mut File,
        cancel: &CancellationToken,
    ) -> Result<(u64, VecDeque<Bounds>)> {
        let mut pending = VecDeque::new();
        let mut next = 0;
        let mut complete = 0;
        let mut append_gap = |mut start: u64, stop: u64| {
            while start < stop {
                let end = start.saturating_add(self.block_size).min(stop) - 1;
                pending.push_back(Bounds { start, end });
                start = end + 1;
            }
        };
        for (start, saved) in std::mem::take(&mut self.ranges)
            .into_iter()
            .take(MAX_CHECKPOINT_RANGES)
        {
            ensure!(!cancel.is_cancelled(), "download paused");
            if start < next || saved.end < start || saved.end >= self.total {
                continue;
            }
            let bounds = Bounds {
                start,
                end: saved.end,
            };
            if hash_span(file, start, bounds.len(), cancel).await? != saved.sha256 {
                continue;
            }
            append_gap(next, start);
            self.ranges.insert(start, saved);
            complete += bounds.len();
            next = bounds.end + 1;
        }
        append_gap(next, self.total);
        Ok((complete, pending))
    }

    pub(super) fn covers(&self, span: &std::ops::Range<u64>) -> bool {
        if span.start >= span.end || span.end > self.total {
            return false;
        }
        let Some((&first, _)) = self.ranges.range(..=span.start).next_back() else {
            return false;
        };
        let mut next = span.start;
        for (&start, block) in self.ranges.range(first..) {
            if start > next {
                return false;
            }
            next = block.end + 1;
            if next >= span.end {
                return true;
            }
        }
        false
    }

    pub(super) fn count(&self) -> usize {
        self.ranges.len()
    }

    pub(super) fn record(&mut self, bounds: Bounds, sha256: String) {
        self.ranges.insert(
            bounds.start,
            VerifiedRange {
                end: bounds.end,
                sha256,
            },
        );
    }

    pub(super) async fn save(&self, path: &Path) -> Result<()> {
        let path = path.to_owned();
        let bytes = metadata_json(self)?;
        tokio::task::spawn_blocking(move || atomic_write(&path, &bytes)).await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        net::Traffic,
        storage::{sha256, write_json},
    };

    #[tokio::test]
    async fn fixed_block_journal_restores_only_verified_bytes() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let job = RangeJob {
            path: directory.path().join("source.part"),
            checkpoint_path: directory.path().join("source.checkpoint.json"),
            identity: "same-file".to_owned(),
            total: 12,
            block_size: 6,
            sources: Vec::new(),
            allow_private: false,
            range_traffic: Traffic::Bulk,
            max_workers: 1,
            initial_workers: 1,
        };
        tokio::fs::write(&job.path, b"abcdefghijkl").await?;
        write_json(
            &job.checkpoint_path,
            &serde_json::json!({
                "identity": job.identity,
                "total": 12,
                "block_size": 4,
                "blocks": {"0": sha256(b"abcd"), "1": sha256(b"bad!"), "2": sha256(b"ijkl")},
            }),
        )?;
        let mut file = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&job.path)
            .await?;
        let (restored, complete, pending) =
            Checkpoint::restore(&job, &mut file, &CancellationToken::new()).await?;
        assert!(restored.covers(&(0..4)));
        assert!(restored.covers(&(9..12)));
        assert!(!restored.covers(&(0..9)));
        assert!(!restored.covers(&(4..5)));
        assert!(!restored.covers(&(3..8)));
        assert!(!restored.covers(&(11..13)));
        assert_eq!(restored.block_size, 4);
        assert_eq!(complete, 8);
        assert_eq!(pending.len(), 1);
        assert_eq!((pending[0].start, pending[0].end), (4, 7));
        let saved: Checkpoint = read_json(&job.checkpoint_path)?;
        assert!(saved.blocks.is_empty());
        assert_eq!(saved.ranges.keys().copied().collect::<Vec<_>>(), [0, 8]);
        Ok(())
    }
}
