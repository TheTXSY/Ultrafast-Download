use super::{Engine, progress::Tracker};
use crate::{
    JobRecord, Phase, ScanPolicy,
    cancel::operation,
    security::{self, Verdict},
    storage::hash_file,
    storage::{ensure_directory, ensure_regular_file, read_json, validate_destination, write_json},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

impl Engine {
    pub(super) async fn deliver(
        &self,
        candidate: &Path,
        policy: ScanPolicy,
        record: &mut JobRecord,
        progress: &mut Tracker,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let destination = self.store.expand_path(&record.destination);
        let name = destination.file_name().context("missing output filename")?;
        let directory = candidate.parent().context("missing staging directory")?;
        progress.phase(
            record,
            Phase::Scanning,
            "checking the finished file",
            &self.store,
        )?;
        let _scan = operation(cancel, self.scan_slots.acquire()).await??;
        let verdict = security::evaluate(
            candidate,
            &name.to_string_lossy(),
            policy,
            self.inspector.as_deref(),
            cancel,
        )
        .await;
        let message = match verdict {
            Ok(Verdict::Release(message)) => message,
            Ok(Verdict::Awaiting(reason)) => {
                return progress.phase(record, Phase::AwaitingScan, &reason, &self.store);
            }
            Ok(Verdict::Quarantine(reason)) => {
                return self.quarantine(candidate, record, progress, &reason);
            }
            Err(error) if !cancel.is_cancelled() => {
                return progress.phase(
                    record,
                    Phase::AwaitingScan,
                    &error.to_string(),
                    &self.store,
                );
            }
            Err(error) => return Err(error),
        };
        let sha256 = record
            .sha256
            .clone()
            .context("missing verified file checksum")?;
        let approval = Approval { sha256, policy };
        write_json(&directory.join("release.json"), &approval)?;
        if let Err(error) = publish(candidate, &destination, &approval.sha256, cancel).await {
            if cancel.is_cancelled() {
                return Err(error);
            }
            return progress.phase(
                record,
                Phase::AwaitingScan,
                &format!("could not publish staged file: {error:#}"),
                &self.store,
            );
        }
        progress.phase(record, Phase::Complete, &message, &self.store)?;
        finish_staging(directory);
        Ok(())
    }

    pub(super) fn quarantine(
        &self,
        file: &Path,
        record: &mut JobRecord,
        progress: &mut Tracker,
        reason: &str,
    ) -> Result<()> {
        let target = self.quarantine_path(&record.id);
        ensure!(!target.exists(), "quarantine entry already exists");
        if !file.try_exists()? {
            return progress.phase(
                record,
                Phase::Quarantined,
                &format!("{reason}；暂存文件已不存在"),
                &self.store,
            );
        }
        ensure_regular_file(file)?;
        fs::rename(file, &target)?;
        let detail = if let Err(error) = security::mark_download(&target) {
            format!("{reason}；已隔离，来源标记写入失败：{error}")
        } else {
            reason.to_owned()
        };
        progress.phase(record, Phase::Quarantined, &detail, &self.store)
    }

    pub(super) fn quarantine_path(&self, id: &str) -> PathBuf {
        self.store
            .root()
            .join("quarantine")
            .join(format!("{id}.blocked"))
    }

    pub(super) fn output_path(&self, destination: &Path) -> Result<PathBuf> {
        validate_destination(destination)?;
        let parent = destination.parent().context("missing output directory")?;
        if let Ok(relative) = parent.strip_prefix(self.store.root()) {
            ensure_portable_output(relative)?;
        }
        fs::create_dir_all(parent).context("creating the output directory")?;
        let parent = fs::canonicalize(parent)?;
        if let Ok(relative) = parent.strip_prefix(self.store.root()) {
            ensure_portable_output(relative)?;
        }
        Ok(parent.join(destination.file_name().unwrap()))
    }
}

fn ensure_portable_output(relative: &Path) -> Result<()> {
    let first = relative
        .components()
        .next()
        .context("choose a subfolder for downloads")?
        .as_os_str()
        .to_string_lossy()
        .to_ascii_lowercase();
    ensure!(
        !matches!(
            first.as_str(),
            "tasks"
                | "staging"
                | "quarantine"
                | "cache"
                | "logs"
                | "components"
                | "plugins"
                | "trust"
        ),
        "output overlaps a managed application directory"
    );
    Ok(())
}

#[derive(Deserialize, Serialize)]
struct Approval {
    sha256: String,
    #[serde(flatten)]
    policy: ScanPolicy,
}

pub(super) async fn recover_published(
    destination: &Path,
    directory: &Path,
    previous: Option<JobRecord>,
    policy: ScanPolicy,
    max_bytes: Option<u64>,
    cancel: &CancellationToken,
) -> Result<(String, u64)> {
    let expected = read_json::<Approval>(&directory.join("release.json"))
        .ok()
        .filter(|approval| approval.policy.covers(policy))
        .map(|approval| approval.sha256)
        .or_else(|| {
            let job = previous.filter(|job| job.phase == Phase::Complete)?;
            // Older completed journals did not persist a trustworthy enhanced verdict.
            job.scan_policy
                .unwrap_or_default()
                .covers(policy)
                .then_some(job.sha256)
                .flatten()
        })
        .context("现有文件缺少当前安全等级的放行记录，请选用新的输出文件名")?;
    ensure!(
        hash_file(destination, cancel).await? == expected,
        "已有文件与放行记录不一致，请选择其他文件名"
    );
    let size = fs::metadata(destination)?.len();
    ensure!(
        max_bytes.is_none_or(|limit| size <= limit),
        "existing file exceeds the download byte limit"
    );
    security::mark_download(destination)?;
    Ok((expected, size))
}

async fn publish(
    source: &Path,
    destination: &Path,
    expected: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    ensure!(
        hash_file(source, cancel).await? == expected,
        "staged bytes changed after verification"
    );
    ensure!(!cancel.is_cancelled(), "download paused");
    if security::mark_download(source).is_ok() {
        ensure!(!cancel.is_cancelled(), "download paused");
        match fs::hard_link(source, destination) {
            Ok(()) => {
                #[cfg(unix)]
                fs::File::open(destination.parent().context("missing delivery directory")?)?
                    .sync_all()?;
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(error).context("destination already exists");
            }
            Err(_) => (),
        }
    }
    let source = source.to_owned();
    let destination = destination.to_owned();
    let expected = expected.to_owned();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        ensure_regular_file(&source)?;
        let parent = destination.parent().context("missing delivery directory")?;
        let mut temporary = tempfile::Builder::new()
            .prefix(".ufd-publish-")
            .suffix(".part")
            .tempfile_in(parent)?;
        let mut input = fs::File::open(&source)?;
        let mut digest = Sha256::new();
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            ensure!(!cancel.is_cancelled(), "download paused");
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            temporary.write_all(&buffer[..count])?;
            digest.update(&buffer[..count]);
        }
        ensure!(
            hex::encode(digest.finalize()) == expected,
            "staged bytes changed after verification"
        );
        security::mark_download(temporary.path())?;
        temporary.as_file().sync_all()?;
        ensure!(!cancel.is_cancelled(), "download paused");
        temporary
            .persist_noclobber(&destination)
            .context("committing the verified file without overwriting")?;
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })
    .await?
}

pub(super) fn finish_staging(directory: &Path) {
    if ensure_directory(directory).is_ok() {
        let _ = fs::remove_dir_all(directory);
    }
}
