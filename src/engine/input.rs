use super::Engine;
use crate::{
    DownloadRequest, ScanPolicy, media, protocols,
    security::{self, Verdict},
};
use anyhow::Result;
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

impl Engine {
    pub(super) async fn receive(
        &self,
        request: &DownloadRequest,
        path: &Path,
        policy: ScanPolicy,
        cancel: &CancellationToken,
        mut report: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<media::Window> {
        if let Some(key) = &request.zip_member {
            let size = self
                .transfer
                .zip_extract(request, key, path, cancel)
                .await?;
            report(size, Some(size));
            return Ok(media::Window::default());
        }
        // An immediate crop can reuse the bytes inspected for this editor.
        // Basket / resumed jobs fall back to the normal SHA-pinned transfer.
        if let Some(document) = &self.document
            && document.matches(request)
        {
            let bytes = document.stage(path, cancel).await?;
            report(bytes, Some(bytes));
            return Ok(media::Window::default());
        }
        if (request.manifest || media::is_manifest(&request.source))
            && matches!(request.source.scheme(), "http" | "https")
        {
            let (tracks, window) =
                media::collect_manifest(&self.http, request, path, cancel, report).await?;
            let mut inputs = Vec::with_capacity(tracks.len());
            for track in &tracks {
                inputs.push(
                    self.check_media_input(track, "media track", policy, cancel)
                        .await?,
                );
            }
            security::check_policy(&self.store, policy)?;
            media::mux_manifest(&self.store, inputs, path, window, cancel).await?;
            return Ok(window);
        } else if matches!(request.source.scheme(), "http" | "https") && !request.http3 {
            if let Some(window) = self
                .transfer
                .focus_range(request, path, cancel, &mut report)
                .await?
            {
                return Ok(window);
            }
            self.transfer
                .download(request, path, cancel, report)
                .await?;
        } else {
            protocols::external_download(
                &self.store,
                &self.transfer,
                request,
                path,
                cancel,
                report,
            )
            .await?;
        }
        Ok(media::Window::default())
    }

    pub(super) async fn check_media_input(
        &self,
        path: &Path,
        name: &str,
        policy: ScanPolicy,
        cancel: &CancellationToken,
    ) -> Result<security::InputGuard> {
        self.check_input(path, name, policy, cancel, security::Purpose::Media)
            .await
    }

    pub(super) async fn check_input(
        &self,
        path: &Path,
        name: &str,
        policy: ScanPolicy,
        cancel: &CancellationToken,
        purpose: security::Purpose,
    ) -> Result<security::InputGuard> {
        let (reason, quarantine) = match security::evaluate(
            &self.store,
            security::InputGuard::open(path)?,
            name,
            policy,
            self.inspector.as_deref(),
            cancel,
            purpose,
        )
        .await
        {
            Ok(report) => match report.verdict {
                Verdict::Release(_) => return Ok(report.guard),
                Verdict::Awaiting(reason) => (reason, false),
                Verdict::Quarantine(reason) => (reason, true),
            },
            Err(error) if !cancel.is_cancelled() => (error.to_string(), false),
            Err(error) => return Err(error),
        };
        Err(HeldMedia {
            path: path.to_owned(),
            reason,
            quarantine,
        }
        .into())
    }
}

#[derive(Debug)]
pub(super) struct HeldMedia {
    pub(super) path: PathBuf,
    pub(super) reason: String,
    pub(super) quarantine: bool,
}

impl std::fmt::Display for HeldMedia {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "media input held: {}", self.reason)
    }
}

impl std::error::Error for HeldMedia {}
