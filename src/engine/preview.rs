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

#[derive(Clone, Copy)]
enum PreviewInput {
    Media(f64),
    Captions,
    Sample,
    Document,
}

/// A bounded, inspected sample for explicit user previews. Text is always inert.
pub enum AssetSample {
    Picture(Vec<u8>),
    Text(String, bool),
}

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

    /// A seekable, checked working copy for the editor. Local imports are pinned
    /// in place. Indexed streams retain the original time coordinates.
    pub async fn focus_preview(
        &self,
        asset: &Asset,
        page: Option<&url::Url>,
        allow_private: bool,
        position: f64,
        cancel: &CancellationToken,
    ) -> Result<media::MediaPreview> {
        ensure!(
            position.is_finite() && (0.0..86400.0).contains(&position),
            "预览时间无效"
        );
        self.store.require_consent()?;
        crate::components::executable(&self.store, "ffprobe").await?;
        let (dir, input, policy, window) = self
            .focus_input(
                asset,
                page,
                allow_private,
                PreviewInput::Media(position),
                cancel,
            )
            .await?;
        let mut preview =
            media::MediaPreview::open(self.store.clone(), dir, input, policy, false).await?;
        preview.window = window;
        Ok(preview)
    }

    /// Reuse validated ranges. Never give a decoder the mutable job file.
    pub async fn live_preview(
        &self,
        id: &str,
        position: f64,
        cancel: &CancellationToken,
    ) -> Result<media::MediaPreview> {
        self.store.require_consent()?;
        ensure!(
            position.is_finite() && (0.0..86400.0).contains(&position),
            "预览时间无效"
        );
        let job = self.store.job(id)?;
        let settings = self.store.settings()?;
        let current = ScanPolicy::for_level(settings.security, &settings);
        if job.phase == Phase::Complete {
            return self.preview_released(&job, current, cancel).await;
        }
        crate::components::executable(&self.store, "ffprobe").await?;
        let dir = tempfile::tempdir_in(self.store.root().join("staging"))?;
        let path = dir.path().join("preview.mp4");
        let (window, policy) = operation(
            cancel,
            tokio::time::timeout(
                Duration::from_secs(60),
                self.transfer.live_window(id, &path, position),
            ),
        )
        .await?
        .context("获取预览超时，请稍后重试")??;
        let policy = current.combined(policy);
        let input = self
            .check_media_input(&path, "preview.mp4", policy, cancel)
            .await?;
        let mut preview =
            media::MediaPreview::open(self.store.clone(), Some(dir), input, policy, false).await?;
        preview.window = window;
        Ok(preview)
    }

    pub async fn focus_captions(
        &self,
        asset: &Asset,
        page: Option<&url::Url>,
        allow_private: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<media::Caption>> {
        self.store.require_consent()?;
        let (_dir, input, policy, _) = self
            .focus_input(asset, page, allow_private, PreviewInput::Captions, cancel)
            .await?;
        let captions = media::read_sidecar(input.path()).await?;
        input.check()?;
        security::check_policy(&self.store, policy)?;
        Ok(captions)
    }

    pub async fn asset_sample(
        &self,
        asset: &Asset,
        page: Option<&url::Url>,
        allow_private: bool,
        cancel: &CancellationToken,
    ) -> Result<AssetSample> {
        self.store.require_consent()?;
        ensure!(
            matches!(asset.kind, crate::AssetKind::Image | crate::AssetKind::File)
                && matches!(asset.url.scheme(), "http" | "https"),
            "不支持预览这种素材"
        );
        let (_dir, input, policy, _) = self
            .focus_input(asset, page, allow_private, PreviewInput::Sample, cancel)
            .await?;
        let data = crate::storage::read_bounded(input.path(), 4 * 1024 * 1024)?;
        input.check()?;
        security::check_policy(&self.store, policy)?;
        ensure!(!cancel.is_cancelled(), "编辑器已切换");
        if asset.kind == crate::AssetKind::Image {
            ensure!(
                infer::get(&data).is_some_and(|t| matches!(
                    t.mime_type(),
                    "image/png"
                        | "image/jpeg"
                        | "image/webp"
                        | "image/gif"
                        | "image/bmp"
                        | "image/avif"
                )),
                "不支持预览这种素材"
            );
            return Ok(AssetSample::Picture(data));
        }
        let (encoding, skip) =
            encoding_rs::Encoding::for_bom(&data).unwrap_or((encoding_rs::UTF_8, 0));
        let text = encoding
            .decode_without_bom_handling_and_without_replacement(&data[skip..])
            .context("不支持预览这种素材")?;
        ensure!(!text.contains('\0'), "不支持预览这种素材");
        let mut chars = text
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'));
        let preview = chars.by_ref().take(8192).collect();
        Ok(AssetSample::Text(preview, chars.next().is_some()))
    }

    pub async fn focus_document(
        &self,
        asset: &Asset,
        page: Option<&url::Url>,
        allow_private: bool,
        cancel: &CancellationToken,
    ) -> Result<crate::FocusDocument> {
        self.store.require_consent()?;
        ensure!(
            matches!(asset.kind, crate::AssetKind::Image | crate::AssetKind::File),
            "不支持预览这种素材"
        );
        ensure!(
            asset.bytes.is_none_or(|s| s <= crate::asset_focus::LIMIT),
            "素材超过 32 MiB，请保存原文件。"
        );
        let (dir, guard, policy, _) = self
            .focus_input(asset, page, allow_private, PreviewInput::Document, cancel)
            .await?;
        crate::FocusDocument::open(self.store.clone(), guard, dir, asset, policy, cancel).await
    }

    /// The queue entry must still refer to the file that passed delivery checks.
    pub async fn focus_saved_document(
        &self,
        id: &str,
        asset: &Asset,
        cancel: &CancellationToken,
    ) -> Result<crate::FocusDocument> {
        self.store.require_consent()?;
        ensure!(!self.store.desktop_job_hidden(id)?, "任务已从列表移除");
        let job = self.store.job(id)?;
        let path = self.store.expand_path(&job.destination);
        ensure!(
            crate::asset_focus::supports_path(&path)
                && fs::canonicalize(&path)?
                    == fs::canonicalize(protocols::local_path(&asset.url)?)?,
            "文件已变化，已阻止打开，请核对来源"
        );
        ensure!(
            fs::metadata(&path)?.len() <= crate::asset_focus::LIMIT,
            "素材超过 32 MiB，请保存原文件。"
        );
        let settings = self.store.settings()?;
        let policy = ScanPolicy::for_level(settings.security, &settings)
            .combined(job.scan_policy.unwrap_or_default());
        let input = self
            .verify_released(&job, policy, cancel, security::Purpose::File)
            .await?;
        crate::FocusDocument::open(self.store.clone(), input, None, asset, policy, cancel).await
    }

    async fn focus_input(
        &self,
        asset: &Asset,
        page: Option<&url::Url>,
        allow_private: bool,
        input: PreviewInput,
        cancel: &CancellationToken,
    ) -> Result<(
        Option<tempfile::TempDir>,
        InputGuard,
        ScanPolicy,
        media::Window,
    )> {
        discovery::require_file_url(&asset.url)?;
        let settings = self.store.settings()?;
        let policy = ScanPolicy::for_level(settings.security, &settings);
        let _slot = operation(cancel, self.slots.acquire()).await??;
        let source = discovery::repository_file(&asset.url).unwrap_or_else(|| asset.url.clone());
        ensure!(
            !protocols::is_torrent(&source),
            "preview requires a media asset"
        );
        let (dir, path, window) = if source.scheme() == "file" {
            ensure!(
                if matches!(input, PreviewInput::Media(_)) {
                    matches!(
                        discovery::path_kind(source.path()),
                        crate::AssetKind::Audio | crate::AssetKind::Video
                    )
                } else if matches!(input, PreviewInput::Document) {
                    let path = protocols::local_path(&source)?;
                    ensure!(
                        fs::metadata(&path)?.len() <= crate::asset_focus::LIMIT,
                        "素材超过 32 MiB，请保存原文件。"
                    );
                    crate::asset_focus::supports_path(&path)
                } else {
                    discovery::is_caption(&source)
                },
                "local import expects a media file"
            );
            (
                None,
                protocols::local_path(&source)?,
                media::Window::default(),
            )
        } else {
            ensure!(
                matches!(source.scheme(), "http" | "https"),
                "preview requires a media asset"
            );
            crate::net::validate_url(&source, allow_private)?;
            let directory = tempfile::tempdir_in(self.store.root().join("staging"))?;
            let path = directory.path().join("focus.part");
            let mut request = DownloadRequest::new(source, path.clone());
            if let Some(page) = page.filter(|p| **p != request.source) {
                crate::net::validate_url(page, allow_private)?;
                request.referring_page = Some(page.clone());
            }
            request.allow_private = allow_private;
            request.performance = settings.performance;
            request.security = settings.security;
            request.manifest = asset.kind == crate::AssetKind::Playlist;
            request.expected_sha256 = asset.sha256.clone();
            request.max_bytes = Some(match input {
                PreviewInput::Media(_) => 96 * 1024 * 1024,
                PreviewInput::Captions => 2 * 1024 * 1024,
                PreviewInput::Sample => 4 * 1024 * 1024,
                PreviewInput::Document => crate::asset_focus::LIMIT,
            });
            if let PreviewInput::Media(start) = input {
                // Bound the amount of a long presentation requested for a single visit.
                request.media = MediaAction::Clip {
                    start,
                    end: (start + 30.).min(86400.),
                    audio: asset.kind == crate::AssetKind::Audio,
                };
            } else {
                ensure!(
                    !request.manifest && !media::is_manifest(&request.source),
                    "请选择受支持的文字字幕文件"
                );
            }
            let window = tokio::time::timeout(
                Duration::from_secs(60),
                self.receive_job(&request, &path, policy, cancel, |_, _| ()),
            )
            .await
            .context("获取预览超时，请稍后重试")??;
            (Some(directory), path, window)
        };
        let purpose = if matches!(input, PreviewInput::Document) {
            security::Purpose::File
        } else {
            security::Purpose::Media
        };
        let mut input = self
            .check_input(&path, &asset.title, policy, cancel, purpose)
            .await?;
        if let Some(expected) = &asset.sha256 {
            ensure!(
                input.sha256(cancel).await?.eq_ignore_ascii_case(expected),
                "预览内容与 SHA-256 不一致"
            );
        }
        Ok((dir, input, policy, window))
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
        let source = discovery::repository_file(&asset.url).unwrap_or_else(|| asset.url.clone());
        let mut request = DownloadRequest::new(source, path.clone());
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
        let input = self
            .verify_released(job, policy, cancel, security::Purpose::Media)
            .await?;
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
        let input = self
            .verify_released(&job, policy, cancel, security::Purpose::Media)
            .await?;
        Ok(input.path().to_owned())
    }

    async fn verify_released(
        &self,
        job: &JobRecord,
        policy: ScanPolicy,
        cancel: &CancellationToken,
        purpose: security::Purpose,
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
            .check_input(&path, &name.to_string_lossy(), policy, cancel, purpose)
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
