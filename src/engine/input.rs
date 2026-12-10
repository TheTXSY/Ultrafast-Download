use super::Engine;
use crate::{
    DownloadRequest, ScanPolicy,
    cancel::operation,
    media, protocols,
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
        report: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<()> {
        if (request.manifest || media::is_manifest(&request.source))
            && matches!(request.source.scheme(), "http" | "https")
        {
            let tracks = media::collect_manifest(&self.http, request, path, cancel, report).await?;
            for track in &tracks {
                self.check_media_input(track, "media track", policy, cancel)
                    .await?;
            }
            media::mux_manifest(&self.store, &tracks, path, cancel).await
        } else if matches!(request.source.scheme(), "http" | "https") && !request.http3 {
            self.transfer.download(request, path, cancel, report).await
        } else {
            protocols::external_download(&self.store, &self.transfer, request, path, cancel, report)
                .await
        }
    }

    pub(super) async fn check_media_input(
        &self,
        path: &Path,
        name: &str,
        policy: ScanPolicy,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let _permit = operation(cancel, self.scan_slots.acquire()).await??;
        let (reason, quarantine) =
            match security::evaluate(path, name, policy, self.inspector.as_deref(), cancel).await {
                Ok(Verdict::Release(_)) => return Ok(()),
                Ok(Verdict::Awaiting(reason)) => (reason, false),
                Ok(Verdict::Quarantine(reason)) => (reason, true),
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
