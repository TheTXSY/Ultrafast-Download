use super::Engine;
use crate::{
    Asset, DownloadRequest, JobRecord, MediaAction, Phase, ScanPolicy,
    cancel::operation,
    discovery, media, protocols,
    security::{self, InputGuard},
};
use anyhow::{Context, Result, ensure};
use std::{fs, time::Duration};
use tokio_util::sync::CancellationToken;

impl Engine {
    pub async fn preview(
        &self,
        asset: &Asset,
        allow_private: bool,
        cancel: CancellationToken,
    ) -> Result<media::MediaPreview> {
        self.preview_asset(asset, allow_private, false, cancel)
            .await
    }

    /// Preview the opening of a media asset without downloading the full remote file.
    pub async fn preview_opening(
        &self,
        asset: &Asset,
        allow_private: bool,
        cancel: CancellationToken,
    ) -> Result<media::MediaPreview> {
        self.preview_asset(asset, allow_private, true, cancel).await
    }

    async fn preview_asset(
        &self,
        asset: &Asset,
        allow_private: bool,
        opening: bool,
        cancel: CancellationToken,
    ) -> Result<media::MediaPreview> {
        const OPENING_LIMIT: u64 = 8 * 1024 * 1024;
        self.store.require_consent()?;
        discovery::require_file_url(&asset.url)?;
        let settings = self.store.settings()?;
        let policy = ScanPolicy::for_level(settings.security, &settings);
        crate::components::executable(&self.store, "ffprobe").await?;
        let _slot = operation(&cancel, self.slots.acquire()).await??;
        let directory = tempfile::tempdir_in(self.store.root().join("staging"))?;
        let path = directory.path().join("preview.part");
        let mut request = DownloadRequest::new(asset.url.clone(), path.clone());
        request.allow_private = allow_private;
        request.performance = crate::Performance::Lite;
        request.security = settings.security;
        request.manifest = asset.kind == crate::AssetKind::Playlist;
        request.max_bytes = Some(if opening {
            OPENING_LIMIT
        } else {
            96 * 1024 * 1024
        });
        ensure!(
            matches!(request.source.scheme(), "http" | "https" | "file")
                && !protocols::is_torrent(&request.source),
            "preview requires a media asset"
        );
        let partial = if opening && matches!(request.source.scheme(), "http" | "https") {
            tokio::time::timeout(Duration::from_secs(25), async {
                if request.manifest || media::is_manifest(&request.source) {
                    media::preview_manifest(&self.http, &request, &path, &cancel).await?;
                    Ok(true)
                } else {
                    self.transfer
                        .preview_prefix(
                            &request.source,
                            allow_private,
                            &path,
                            OPENING_LIMIT,
                            &cancel,
                        )
                        .await
                }
            })
            .await
            .context("获取预览超时，请稍后重试")??
        } else {
            self.receive(&request, &path, policy, &cancel, |_, _| ())
                .await?;
            false
        };
        let mut input = self
            .check_media_input(&path, &asset.title, policy, &cancel)
            .await?;
        if let Some(expected) = &asset.sha256 {
            ensure!(!partial, "仅有文件片段，无法核对 SHA-256，请下载完成后预览");
            ensure!(
                input.sha256(&cancel).await?.eq_ignore_ascii_case(expected),
                "预览内容与 SHA-256 不一致"
            );
        }
        let result =
            media::MediaPreview::open(self.store.clone(), Some(directory), input, policy, partial)
                .await;
        if partial {
            result.context(media::OPENING_FRAME_UNAVAILABLE)
        } else {
            result
        }
    }

    /// Preview a verified desktop download and its original when both were released by UFD.
    pub async fn preview_download(
        &self,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<(media::MediaPreview, Option<media::MediaPreview>)> {
        self.store.require_consent()?;
        let job = self.store.job(id)?;
        let settings = self.store.settings()?;
        let policy = ScanPolicy::for_level(settings.security, &settings);
        let current = self.preview_released(&job, policy, cancel).await?;
        let Some(request) = &job.request else {
            return Ok((current, None));
        };
        if !matches!(request.media, MediaAction::NvidiaVsr { .. }) {
            return Ok((current, None));
        }
        let original = if let Ok(path) = protocols::local_path(&request.source)
            && let Ok(path) = fs::canonicalize(path)
        {
            let (records, _) = self.store.jobs_with_warnings()?;
            let source = records.iter().find(|record| {
                record.phase == Phase::Complete
                    && record.id != job.id
                    && record.destination.file_name() == path.file_name()
                    && fs::canonicalize(self.store.expand_path(&record.destination))
                        .is_ok_and(|destination| destination == path)
            });
            if let Some(source) = source {
                self.preview_released(source, policy, cancel).await.ok()
            } else {
                None
            }
        } else {
            None
        };
        Ok((current, original))
    }

    async fn preview_released(
        &self,
        job: &JobRecord,
        policy: ScanPolicy,
        cancel: &CancellationToken,
    ) -> Result<media::MediaPreview> {
        let input = self.verify_released(job, policy, cancel).await?;
        media::MediaPreview::open(self.store.clone(), None, input, policy, false).await
    }

    /// Verify the bytes and current policy just before an explicit user open.
    /// This never opens a shell, moves the file or changes the download record.
    pub async fn verify_open(
        &self,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<std::path::PathBuf> {
        self.store.require_consent()?;
        let job = self.store.job(id)?;
        let settings = self.store.settings()?;
        let policy = ScanPolicy::for_level(settings.security, &settings);
        let input = self.verify_released(&job, policy, cancel).await?;
        Ok(input.path().to_owned())
    }

    async fn verify_released(
        &self,
        job: &JobRecord,
        policy: ScanPolicy,
        cancel: &CancellationToken,
    ) -> Result<InputGuard> {
        static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        ensure!(job.phase == Phase::Complete, "请先完成下载和安全检查");
        let policy = policy.combined(job.scan_policy.unwrap_or_default());
        security::check_policy(&self.store, policy)?;
        let _slot = operation(cancel, READERS.acquire()).await??;
        let path = self.store.expand_path(&job.destination);
        let checksum = job.sha256.as_deref().context("文件缺少完整性记录")?;
        ensure!(
            job.request
                .as_ref()
                .is_none_or(|request| super::job::matches_trusted_output(request, checksum)),
            "已有文件的放行记录与指定的 SHA-256 不符"
        );
        let name = path.file_name().context("文件缺少名称")?;
        let mut input = self
            .check_media_input(&path, &name.to_string_lossy(), policy, cancel)
            .await?;
        ensure!(
            input.sha256(cancel).await? == checksum,
            "文件已变化，已阻止打开，请核对来源"
        );
        input.check()?;
        security::check_policy(&self.store, policy)?;
        Ok(input)
    }
}
