use super::{Engine, progress::Tracker};
use crate::{
    JobRecord, Phase, ScanPolicy,
    security::{self, Verdict},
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
        candidate: security::InputGuard,
        policy: ScanPolicy,
        record: &mut JobRecord,
        progress: &mut Tracker,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let destination = self.store.expand_path(&record.destination);
        let name = destination.file_name().context("missing output filename")?;
        let path = candidate.path().to_owned();
        let directory = path.parent().context("missing staging directory")?;
        progress.phase(
            record,
            Phase::Scanning,
            "checking the finished file",
            &self.store,
        )?;
        let verdict = security::evaluate(
            &self.store,
            candidate,
            &name.to_string_lossy(),
            policy,
            self.inspector.as_deref(),
            cancel,
            security::Purpose::File,
        )
        .await;
        let report = match verdict {
            Ok(report) => report,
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
        record.archive_inspection = report.archive;
        let guard = report.guard;
        let message = match report.verdict {
            Verdict::Release(message) => message,
            Verdict::Awaiting(reason) => {
                return progress.phase(record, Phase::AwaitingScan, &reason, &self.store);
            }
            Verdict::Quarantine(reason) => {
                drop(guard);
                return self.quarantine(&path, record, progress, &reason);
            }
        };
        let sha256 = record
            .sha256
            .clone()
            .context("missing verified file checksum")?;
        let approval = Approval { sha256, policy };
        let receipt = directory.join("release.json");
        if let Err(error) = publish(
            &self.store,
            guard,
            &destination,
            &approval,
            Some(&receipt),
            cancel,
        )
        .await
        {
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
        finish_staging(directory).await;
        Ok(())
    }

    // Rendered pages contain untrusted site data too. Keep them in private
    // staging until the exact, sanitized output passes the same release gate.
    pub(super) async fn deliver_document(
        &self,
        destination: &Path,
        contents: &[u8],
        policy: ScanPolicy,
        cancel: &CancellationToken,
    ) -> Result<()> {
        security::check_policy(&self.store, policy)?;
        let sha256 = crate::storage::sha256(contents);
        let candidate;
        let existing = destination.try_exists()?;
        let input = if existing {
            destination
        } else {
            let mut staged = tempfile::Builder::new()
                .prefix("mirror-")
                .suffix(".part")
                .tempfile_in(self.store.root().join("staging"))?;
            staged.write_all(contents)?;
            staged.as_file().sync_all()?;
            candidate = staged.into_temp_path();
            candidate.as_ref()
        };
        let name = destination.file_name().context("missing document name")?;
        let security::Inspection {
            verdict, mut guard, ..
        } = security::evaluate(
            &self.store,
            security::InputGuard::open(input)?,
            &name.to_string_lossy(),
            policy,
            self.inspector.as_deref(),
            cancel,
            security::Purpose::File,
        )
        .await?;
        match verdict {
            Verdict::Release(_) => (),
            Verdict::Awaiting(reason) | Verdict::Quarantine(reason) => {
                anyhow::bail!("离线页面未通过检查，未保存；{reason}")
            }
        };
        if existing {
            ensure!(
                guard.sha256(cancel).await? == sha256,
                "existing mirror document differs from this snapshot"
            );
            let _release = self.store.release_lock(policy)?;
            return guard.mark_download();
        }
        let approval = Approval { sha256, policy };
        publish(&self.store, guard, destination, &approval, None, cancel).await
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
        // The selected output root can be a user's link. Reject a swapped
        // category at each nested level before creating its children.
        let root = self.store.output_directory()?;
        if let Ok(suffix) = parent.strip_prefix(&root) {
            fs::create_dir_all(&root)?;
            let mut dir = root;
            for segment in suffix.components() {
                dir.push(segment);
                crate::storage::create_directory(&dir)?;
            }
        } else {
            fs::create_dir_all(parent).context("creating the output directory")?;
        }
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
                | "web-plugins"
                | "web"
                | "updates"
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

impl Engine {
    pub(super) async fn recover_published(
        &self,
        record: &mut JobRecord,
        directory: &Path,
        previous: Option<JobRecord>,
        request: &crate::DownloadRequest,
        cancel: &CancellationToken,
    ) -> Result<(u64, String)> {
        let destination = self.store.expand_path(&record.destination);
        let required = record.scan_policy.context("missing security policy")?;
        // The completed journal takes precedence over a stale pre-commit receipt.
        let approval = match previous.filter(|j| j.phase == Phase::Complete) {
            Some(job) => job.sha256.map(|sha256| Approval {
                sha256,
                policy: job.scan_policy.unwrap_or_default(),
            }),
            None => read_json::<Approval>(&directory.join("release.json")).ok(),
        }
        .filter(|approval| approval.policy.covers(required))
        .context("现有文件缺少当前安全等级的放行记录，请选用新的输出文件名")?;
        ensure!(
            super::job::matches_trusted_output(request, &approval.sha256),
            "已有文件的放行记录与指定的 SHA-256 不符"
        );
        security::check_policy(&self.store, approval.policy)?;
        let mut pinned = security::InputGuard::open(&destination)?;
        let size = fs::metadata(&destination)?.len();
        ensure!(
            request.max_bytes.is_none_or(|limit| size <= limit),
            "existing file exceeds the download byte limit"
        );
        ensure!(
            pinned.sha256(cancel).await? == approval.sha256,
            "已有文件与放行记录不一致，请选择其他文件名"
        );
        // A receipt proves neither today's inspection coverage nor today's
        // scanner result. Only recheck on explicit reuse, never at startup.
        let name = destination.file_name().context("missing output filename")?;
        let mut report = security::evaluate(
            &self.store,
            pinned,
            &name.to_string_lossy(),
            approval.policy,
            self.inspector.as_deref(),
            cancel,
            security::Purpose::File,
        )
        .await?;
        let detail = match report.verdict {
            Verdict::Release(detail) => detail,
            Verdict::Quarantine(reason) | Verdict::Awaiting(reason) => {
                anyhow::bail!("已有文件未通过复查，原文件保持不变；{reason}")
            }
        };
        let _release = self.store.release_lock(approval.policy)?;
        ensure!(!cancel.is_cancelled(), "download paused");
        report.guard.mark_download()?;
        record.archive_inspection = report.archive;
        record.sha256 = Some(approval.sha256);
        record.scan_policy = Some(approval.policy);
        Ok((size, detail))
    }
}

async fn publish(
    store: &crate::Store,
    mut guard: security::InputGuard,
    destination: &Path,
    approval: &Approval,
    receipt: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<()> {
    ensure!(
        guard.sha256(cancel).await? == approval.sha256,
        "staged bytes changed after verification"
    );
    guard.check()?;
    security::check_policy(store, approval.policy)?;
    ensure!(!cancel.is_cancelled(), "download paused");
    if let Some(receipt) = receipt {
        write_json(receipt, approval)?;
    }
    if guard.mark_download().is_ok() {
        let _release = store.release_lock(approval.policy)?;
        ensure!(!cancel.is_cancelled(), "download paused");
        match fs::hard_link(guard.path(), destination) {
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
    let store = store.clone();
    let policy = approval.policy;
    let destination = destination.to_owned();
    let expected = approval.sha256.clone();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        guard.check()?;
        let parent = destination.parent().context("missing delivery directory")?;
        let mut temporary = tempfile::Builder::new()
            .prefix(".ufd-publish-")
            .suffix(".part")
            .tempfile_in(parent)?;
        let mut input = fs::File::open(guard.path())?;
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
        security::mark_copy(guard.path(), temporary.path())?;
        temporary.as_file().sync_all()?;
        guard.check()?;
        let _release = store.release_lock(policy)?;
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

pub(super) async fn finish_staging(directory: &Path) {
    // The durable receipt is committed first. Keep the job lock through cleanup:
    // a delayed cleanup must never remove a subsequent attempt's working files.
    for wait in [0, 20, 60, 160, 360, 600] {
        if wait != 0 {
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
        }
        if ensure_directory(directory).is_err() {
            return;
        }
        match fs::remove_dir_all(directory) {
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::DirectoryNotEmpty
                ) || cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) =>
            {
                continue;
            }
            _ => return,
        }
    }
}

#[cfg(all(windows, test))]
#[tokio::test]
async fn released_media_waits_for_a_transient_read_handle() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("completed");
    fs::create_dir(&dir)?;
    let path = dir.join("source.part");
    fs::write(&path, b"fixture")?;
    let reader = security::InputGuard::open(&path)?;
    let release = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        drop(reader);
    });
    finish_staging(&dir).await;
    release.await?;
    assert!(!dir.exists());
    Ok(())
}
