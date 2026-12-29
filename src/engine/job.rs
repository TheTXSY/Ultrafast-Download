use super::{Engine, delivery::finish_staging, input::HeldMedia, progress::Tracker};
use crate::{
    DownloadRequest, JobRecord, MediaAction, Phase, ProgressHandler, ResumeAccess, ScanPolicy,
    SecurityLevel,
    cancel::operation,
    discovery, media,
    net::source_label,
    protocols,
    security::InputGuard,
    storage::{read_json, sha256, unix_time, write_json},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use tokio_util::sync::CancellationToken;
use url::Url;

impl Engine {
    pub fn id(&self, request: &DownloadRequest) -> Result<String> {
        let destination = self.store.expand_path(&request.destination);
        let mut source = request.source.clone();
        source.set_fragment(None);
        let identity = request
            .expected_sha256
            .as_ref()
            .map(|value| value.to_ascii_lowercase())
            .unwrap_or_else(|| source.as_str().to_owned());
        let mut identifier = serde_json::to_vec(&(
            identity,
            self.store.portable_path(&destination),
            &request.media,
        ))?;
        if request.manifest && !media::is_manifest(&request.source) {
            identifier.extend_from_slice(b"/manifest");
        }
        if let Some(key) = &request.zip_member {
            identifier.extend_from_slice(b"/zip/");
            identifier.extend_from_slice(key.as_bytes());
        }
        Ok(sha256(&identifier))
    }

    pub async fn download(
        &self,
        request: DownloadRequest,
        cancel: CancellationToken,
        handler: ProgressHandler,
    ) -> Result<JobRecord> {
        self.store.require_consent()?;
        let id = self.id(&request)?;
        self.run(id, request, cancel, handler).await
    }

    pub async fn resume(
        &self,
        id: &str,
        source: Option<Url>,
        cancel: CancellationToken,
        handler: ProgressHandler,
    ) -> Result<JobRecord> {
        self.resume_with_access(id, source, ResumeAccess::default(), cancel, handler)
            .await
    }

    pub async fn resume_with_access(
        &self,
        id: &str,
        source: Option<Url>,
        access: ResumeAccess,
        cancel: CancellationToken,
        handler: ProgressHandler,
    ) -> Result<JobRecord> {
        self.store.require_consent()?;
        let old = self.store.job(id)?;
        let mut request = old
            .request
            .context("re-enter the original media and source options to resume this task")?;
        if let Some(mut source) = source {
            source.set_fragment(None);
            ensure!(
                request.expected_sha256.is_some()
                    || request.source == source
                    || (request.source.scheme() == "ufd-session"
                        && old.source_label == source_label(&source)),
                "a different resource requires a new task or a trusted SHA-256"
            );
            request.source = source;
        }
        request.allow_private = access.allow_private;
        request.allow_peer_upload = access.allow_peer_upload;
        request.security = request.security.max(self.store.settings()?.security);
        ensure!(
            request.source.scheme() != "ufd-session",
            "this link must be entered again because it was not stored"
        );
        self.run(id.to_owned(), request, cancel, handler).await
    }

    async fn run(
        &self,
        id: String,
        mut request: DownloadRequest,
        cancel: CancellationToken,
        handler: ProgressHandler,
    ) -> Result<JobRecord> {
        request.source.set_fragment(None);
        validate(&request)?;
        let _lock = self.store.task_lock(&id)?;
        let mut previous = self.store.existing_job(&id)?;
        let quarantined = match fs::symlink_metadata(self.quarantine_path(&id)) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if quarantined
            && let Some(record) = previous.as_mut()
            && record.phase != Phase::Quarantined
        {
            record.phase = Phase::Quarantined;
            record.detail = "recovered an existing quarantine entry".into();
            record.updated_at = unix_time();
            self.store.save_job(record)?;
        }
        ensure!(
            !quarantined
                && !previous
                    .as_ref()
                    .is_some_and(|job| job.phase == Phase::Quarantined),
            "this task is quarantined"
        );
        if let Some(old) = &previous {
            request.security =
                request
                    .security
                    .max(old.scan_policy.map(|p| p.security).unwrap_or_else(|| {
                        old.request
                            .as_ref()
                            .map_or(SecurityLevel::Enhanced, |r| r.security)
                    }));
        }
        let settings = self.store.settings()?;
        request.security = request.security.max(settings.security);
        let enabled = ScanPolicy::for_level(request.security, &settings);
        let policy = previous
            .as_ref()
            .and_then(|j| j.scan_policy)
            .map_or(enabled, |old| enabled.combined(old));
        request.destination = self.store.expand_path(&request.destination);
        let directory = self.store.job_dir(&id)?;
        let final_path = self.output_path(&request.destination)?;
        let destination_identity = final_path.to_string_lossy();
        #[cfg(windows)]
        let destination_identity = destination_identity.to_lowercase();
        let _destination_lock = self
            .store
            .task_lock(&sha256(
                format!("UFD destination\n{destination_identity}").as_bytes(),
            ))
            .context("another task is using this destination")?;
        let mut progress = Tracker::new(id.clone(), handler);
        let mut record = JobRecord {
            insights: None,
            id,
            source_label: source_label(&request.source),
            destination: self.store.portable_path(&final_path),
            request: self.saved_request(&request),
            scan_policy: Some(policy),
            archive_inspection: None,
            phase: Phase::Queued,
            received: 0,
            total: None,
            sha256: None,
            detail: String::new(),
            updated_at: unix_time(),
            elapsed_ms: previous
                .as_ref()
                .map(|old| old.elapsed_ms.clone())
                .unwrap_or_default(),
        };
        if final_path.try_exists()? {
            let (size, detail) = self
                .recover_published(&mut record, &directory, previous, &request, &cancel)
                .await?;
            progress.received = size;
            progress.total = Some(size);
            progress.phase(&mut record, Phase::Complete, &detail, &self.store)?;
            finish_staging(&directory).await;
            return Ok(record);
        }
        // A previous, interrupted publish no longer has an output to recover.
        // Do not let its receipt authorize a later scan attempt.
        let receipt = directory.join("release.json");
        if receipt.try_exists()? {
            crate::storage::ensure_regular_file(&receipt)?;
            fs::remove_file(receipt)?;
        }
        if !enabled.covers(policy) {
            progress.phase(
                &mut record,
                Phase::AwaitingScan,
                "本任务原先要求的扫描器已关闭。请重新启用后重试。",
                &self.store,
            )?;
            return Ok(record);
        }
        progress.phase(
            &mut record,
            Phase::Queued,
            "waiting for a download slot",
            &self.store,
        )?;
        // Share connection budgets with other jobs, never their measurements.
        let mut worker = self.clone();
        worker.transfer.insights = Some(progress.insights.clone());
        worker.transfer.history = settings.route_history.then(|| self.store.clone());
        if request.media == MediaAction::Original
            && !request.manifest
            && request.zip_member.is_none()
            && request.expected_sha256.is_none()
            && request.mirrors.is_empty()
            && matches!(request.source.scheme(), "http" | "https")
            && !media::is_manifest(&request.source)
            && final_path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "mp4" | "m4a" | "mov" | "m4v" | "m4b" | "3gp" | "3g2" | "f4v"
                    )
                })
        {
            worker.transfer.live_task = Some((record.id.clone(), policy));
        }
        let outcome = worker
            .run_job(
                &request,
                &directory,
                policy,
                &mut record,
                &mut progress,
                &cancel,
            )
            .await;
        if let Err(error) = outcome {
            let error = match error.downcast::<HeldMedia>() {
                Ok(held) => {
                    if held.quarantine {
                        self.quarantine(&held.path, &mut record, &mut progress, &held.reason)?;
                    } else {
                        progress.phase(
                            &mut record,
                            Phase::AwaitingScan,
                            &held.reason,
                            &self.store,
                        )?;
                    }
                    return Ok(record);
                }
                Err(error) => error,
            };
            let phase = if cancel.is_cancelled() {
                Phase::Paused
            } else {
                Phase::Failed
            };
            let detail = if phase == Phase::Paused {
                "download paused".to_owned()
            } else {
                format!("{error:#}")
            };
            progress.phase(&mut record, phase, &detail, &self.store)?;
            if phase == Phase::Failed {
                return Err(error);
            }
        }
        Ok(record)
    }

    async fn run_job(
        &self,
        request: &DownloadRequest,
        directory: &Path,
        policy: ScanPolicy,
        record: &mut JobRecord,
        progress: &mut Tracker,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let transfer_slot = operation(cancel, self.slots.acquire()).await??;
        let mut input = request.clone();
        if matches!(input.media, MediaAction::Excerpt { .. }) {
            input.max_bytes = Some(
                input
                    .max_bytes
                    .unwrap_or(u64::MAX)
                    .min(crate::asset_focus::LIMIT),
            );
        }
        input.source = protocols::transfer_url(&self.store, &request.source)?;
        let ready_path = directory.join("verified.json");
        let ready_identity = request
            .expected_sha256
            .clone()
            .unwrap_or_else(|| sha256(request.source.as_str().as_bytes()))
            .to_ascii_lowercase();
        let ready = read_json::<Ready>(&ready_path).ok().filter(|ready| {
            let raw_download = request.media == MediaAction::Original
                && !request.manifest
                && !media::is_manifest(&request.source);
            (raw_download || ready.policy.covers(policy))
                && ready.identity == ready_identity
                && matches_trusted_output(request, &ready.sha256)
                && request
                    .max_bytes
                    .is_none_or(|limit| ready.input_bytes.is_some_and(|received| received <= limit))
        });
        let ready_kind = if matches!(request.media, MediaAction::Original) {
            "source.part"
        } else {
            "export.part"
        };
        let candidate = directory.join(ready_kind);
        let mut input_bytes;
        // A receipt is only reusable after hashing a newly pinned candidate.
        // Do not keep the pin if a mismatched file needs to be downloaded again.
        let recovered = if let Some(ready) = ready.filter(|_| candidate.is_file()) {
            let mut pin = InputGuard::open(&candidate)?;
            (pin.sha256(cancel).await? == ready.sha256).then_some((ready, pin))
        } else {
            None
        };
        let (pinned, final_hash) = if let Some((ready, pin)) = recovered {
            input_bytes = ready.input_bytes;
            progress.received = ready.received;
            progress.total = ready.total;
            (pin, ready.sha256)
        } else {
            let source = directory.join("source.part");
            progress.phase(record, Phase::Downloading, "receiving source", &self.store)?;
            let window = self
                .receive_job(&input, &source, policy, cancel, |received, total| {
                    progress.bytes(received, total)
                })
                .await?;
            let primary_bytes = fs::metadata(&source)?.len().max(progress.received);
            input_bytes = Some(primary_bytes);
            progress.phase(
                record,
                Phase::Verifying,
                "checking source integrity",
                &self.store,
            )?;
            // The same handle survives verification, inspection and publication.
            let mut verified_input = InputGuard::open(&source)?;
            let input_hash = verified_input.sha256(cancel).await?;
            if request
                .expected_sha256
                .as_ref()
                .is_some_and(|expected| !input_hash.eq_ignore_ascii_case(expected))
            {
                drop(verified_input);
                return self.quarantine(
                    &source,
                    record,
                    progress,
                    "SHA-256 differs from the trusted checksum",
                );
            }

            if matches!(request.media, MediaAction::Original) {
                (verified_input, input_hash)
            } else {
                let input_label = discovery::asset(request.source.clone(), None).title;
                let purpose = if matches!(request.media, MediaAction::Excerpt { .. }) {
                    crate::security::Purpose::File
                } else {
                    crate::security::Purpose::Media
                };
                let source_guard = self
                    .check_input(&source, &input_label, policy, cancel, purpose)
                    .await?;
                verified_input.check()?;
                drop(verified_input);
                let audio = if let Some(audio) = request.media.companion() {
                    let audio_path = directory.join("audio.part");
                    let mut audio_request = DownloadRequest::new(audio.clone(), audio_path.clone());
                    audio_request.allow_private = request.allow_private;
                    audio_request.referring_page = request.referring_page.clone();
                    audio_request.performance = request.performance;
                    audio_request.security = request.security;
                    if let Some((start, end, _)) = request.media.selection() {
                        // The companion may have a different keyframe/segment boundary.
                        audio_request.media = MediaAction::Clip {
                            start,
                            end,
                            audio: true,
                        };
                    }
                    if let Some(limit) = request.max_bytes {
                        audio_request.max_bytes = Some(
                            limit
                                .checked_sub(primary_bytes)
                                .filter(|remaining| *remaining > 0)
                                .context("no byte budget remains for the audio track")?,
                        );
                    }
                    progress.total = None;
                    progress.phase(
                        record,
                        Phase::Downloading,
                        "receiving companion audio",
                        &self.store,
                    )?;
                    let mut audio_received = 0;
                    let audio_window = self
                        .receive_job(
                            &audio_request,
                            &audio_path,
                            policy,
                            cancel,
                            |received, total| {
                                audio_received = received;
                                progress.bytes(
                                    primary_bytes.saturating_add(received),
                                    total.and_then(|n| primary_bytes.checked_add(n)),
                                );
                            },
                        )
                        .await?;
                    let audio_bytes = fs::metadata(&audio_path)?.len().max(audio_received);
                    let total = primary_bytes
                        .checked_add(audio_bytes)
                        .context("media byte count overflow")?;
                    ensure!(
                        request.max_bytes.is_none_or(|limit| total <= limit),
                        "media tracks exceed the download byte limit"
                    );
                    input_bytes = Some(total);
                    progress.bytes(total, Some(total));
                    progress.phase(
                        record,
                        Phase::Verifying,
                        "checking companion audio",
                        &self.store,
                    )?;
                    let audio_guard = self
                        .check_media_input(
                            &audio_path,
                            &discovery::asset(audio.clone(), None).title,
                            policy,
                            cancel,
                        )
                        .await?;
                    let seek = request
                        .media
                        .selection()
                        .map_or(0., |(start, _, _)| (start - audio_window.offset).max(0.));
                    Some((audio_guard, seek))
                } else {
                    None
                };
                progress.phase(
                    record,
                    Phase::Processing,
                    if matches!(request.media, MediaAction::NvidiaVsr { .. }) {
                        "正在运行 NVIDIA RTX 超分辨率"
                    } else if matches!(request.media, MediaAction::Excerpt { .. }) {
                        "正在保存选区"
                    } else {
                        "preparing the selected media"
                    },
                    &self.store,
                )?;
                source_guard.check()?;
                if let Some((track, _)) = &audio {
                    track.check()?;
                }
                crate::security::check_policy(&self.store, policy)?;
                media::process_local(
                    &self.store,
                    &source_guard,
                    audio.as_ref().map(|(track, seek)| (track.path(), *seek)),
                    &candidate,
                    &window.local_action(&request.media),
                    &mut |fraction, remaining| {
                        progress.emit(0, "正在运行 NVIDIA RTX 超分辨率", remaining, Some(fraction));
                    },
                    cancel,
                )
                .await?;
                source_guard.check()?;
                let mut pin = InputGuard::open(&candidate)?;
                pin.mark_from(Some(&source_guard))?;
                if let Some((track, _)) = &audio {
                    pin.mark_from(Some(track))?;
                }
                let digest = pin.sha256(cancel).await?;
                (pin, digest)
            }
        };
        if let Some(limit) = request.max_bytes {
            ensure!(
                fs::metadata(&candidate)?.len() <= limit,
                "finished output exceeds the download byte limit"
            );
        }
        record.sha256 = Some(final_hash.clone());
        write_json(
            &ready_path,
            &Ready {
                identity: ready_identity,
                policy,
                sha256: final_hash,
                received: progress.received,
                total: progress.total,
                input_bytes,
            },
        )?;
        drop(transfer_slot);
        self.deliver(pinned, policy, record, progress, cancel).await
    }

    fn saved_request(&self, request: &DownloadRequest) -> Option<DownloadRequest> {
        let sensitive = |url: &Url| {
            url.query().is_some() || !url.username().is_empty() || url.password().is_some()
        };
        if let Some(audio) = request.media.companion()
            && sensitive(audio)
        {
            return None;
        }
        let mut copy = request.clone();
        copy.allow_private = false;
        copy.allow_peer_upload = false;
        if sensitive(&copy.source) {
            copy.source = Url::parse("ufd-session:source").ok()?;
        }
        copy.mirrors.retain(|url| !sensitive(url));
        copy.destination = self.store.portable_path(&copy.destination);
        Some(copy)
    }
}

// For conversions the caller's checksum belongs to the source, not the export.
pub(super) fn matches_trusted_output(request: &DownloadRequest, hash: &str) -> bool {
    request.media != MediaAction::Original
        || request
            .expected_sha256
            .as_ref()
            .is_none_or(|trusted| trusted.eq_ignore_ascii_case(hash))
}

fn validate(request: &DownloadRequest) -> Result<()> {
    if let Some(key) = &request.zip_member {
        ensure!(
            key.len() == 64
                && key.bytes().all(|b| b.is_ascii_hexdigit())
                && matches!(request.source.scheme(), "http" | "https")
                && !request.manifest
                && !media::is_manifest(&request.source)
                && !protocols::is_torrent(&request.source)
                && request.media == MediaAction::Original
                && request.expected_sha256.is_none()
                && request.mirrors.is_empty()
                && request.bind_addresses.is_empty()
                && !request.http3,
            "invalid ZIP selection"
        );
    }
    discovery::require_file_url(&request.source)?;
    for url in std::iter::once(&request.source)
        .chain(request.mirrors.iter())
        .chain(request.media.companion())
    {
        if matches!(url.scheme(), "http" | "https") {
            crate::net::validate_url(url, request.allow_private)?;
        } else if url.scheme() == "file" {
            protocols::local_path(url)?;
        }
    }
    if let Some(page) = request.referring_page.as_ref() {
        crate::net::validate_url(page, request.allow_private)?;
    }
    if let Some(audio) = request.media.companion() {
        ensure!(
            audio.scheme() != "file" || request.source.scheme() == "file",
            "远程素材不能引用本地文件"
        );
        discovery::require_file_url(audio)?;
        ensure!(
            matches!(
                request.media,
                MediaAction::Merge { .. }
                    | MediaAction::Focus {
                        format: crate::FocusFormat::Video,
                        ..
                    }
            ),
            "a companion track requires a video export"
        );
    }
    if protocols::is_torrent(&request.source) {
        protocols::validate_peer_scope(request)?;
    }
    ensure!(
        request.max_bytes != Some(0),
        "the download byte limit must be positive"
    );
    if matches!(request.media, MediaAction::Excerpt { .. }) {
        ensure!(
            request.expected_sha256.is_some()
                && matches!(request.source.scheme(), "file" | "http" | "https")
                && !protocols::is_torrent(&request.source)
                && !request.manifest
                && !media::is_manifest(&request.source),
            "请重新载入素材后选择内容"
        );
    }
    if matches!(request.media, MediaAction::NvidiaVsr { .. }) {
        ensure!(
            request.source.scheme() == "file" && !request.manifest,
            "NVIDIA 超分辨率只处理已保存的本地视频"
        );
    }
    if let Some(expected) = &request.expected_sha256 {
        ensure!(
            expected.len() == 64 && expected.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "expected SHA-256 must contain 64 hex digits"
        );
    }
    ensure!(
        !request.http3 || request.source.scheme() == "https",
        "HTTP/3 requires HTTPS"
    );
    ensure!(
        request.bind_addresses.len() <= 4
            && request
                .bind_addresses
                .iter()
                .all(|ip| !ip.is_unspecified() && !ip.is_multicast())
            && (request.bind_addresses.is_empty()
                || (matches!(request.source.scheme(), "http" | "https")
                    && !request.http3
                    && !request.manifest
                    && !media::is_manifest(&request.source))),
        "bind addresses require an ordinary HTTP download and at most four interface addresses"
    );
    ensure!(
        request.mirrors.is_empty()
            || (matches!(request.source.scheme(), "http" | "https")
                && !request.http3
                && !media::is_manifest(&request.source)
                && request.expected_sha256.is_some()),
        "mirrors require an HTTP byte-range download and a trusted SHA-256"
    );
    if let Some((start, end, format)) = request.media.selection() {
        ensure!(
            start.is_finite()
                && end.is_finite()
                && start >= 0.0
                && end - start >= 0.000_999
                && end <= 24.0 * 3600.0,
            "invalid clip start/end time"
        );
        ensure!(
            format != crate::FocusFormat::Gif || end - start <= 60.0,
            "GIF 片段最长为 60 秒"
        );
    }
    Ok(())
}

#[derive(Deserialize, Serialize)]
struct Ready {
    #[serde(flatten)]
    policy: ScanPolicy,
    identity: String,
    sha256: String,
    received: u64,
    total: Option<u64>,
    #[serde(default)]
    input_bytes: Option<u64>,
}
