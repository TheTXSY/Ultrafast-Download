//! Last-mile recovery after the per-read retry and mirror budgets have been spent.
//! A fresh link must describe the exact asset; a similar title is never sufficient.
use super::Engine;
use crate::{Asset, DownloadRequest, ScanPolicy, cancel::operation, discovery, media, net};
use anyhow::{Result, ensure};
use std::{path::Path, time::Duration};
use tokio_util::sync::CancellationToken;
use url::Url;

fn stable_url(url: &Url) -> (Url, Vec<(String, String)>) {
    let mut stable = url.clone();
    stable.set_query(None);
    stable.set_fragment(None);
    // Preserve quality, language, clip, object IDs and unknown keys, including repeats.
    let keys = url
        .query_pairs()
        .filter(|(name, _)| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "token"
                    | "access_token"
                    | "signature"
                    | "sign"
                    | "sig"
                    | "expires"
                    | "expire"
                    | "expiry"
                    | "deadline"
                    | "auth_key"
                    | "wssecret"
                    | "wstime"
                    | "w_rid"
                    | "wts"
                    | "policy"
                    | "key-pair-id"
                    | "hdnts"
                    | "hdnea"
                    | "x-amz-signature"
                    | "x-amz-credential"
                    | "x-amz-date"
                    | "x-amz-expires"
                    | "x-amz-security-token"
                    | "x-goog-signature"
                    | "x-goog-credential"
                    | "x-goog-date"
                    | "x-goog-expires"
            )
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    (stable, keys)
}

impl Asset {
    /// Session-only identity for reconciling two snapshots of the same page.
    /// Neither the downloader's resume key nor the URL used for a transfer
    /// is replaced. Keep both tracks, kind and all non-expiry parameters.
    pub fn refresh_key(&self) -> Option<String> {
        let signed = |url: &Url| -> Option<_> {
            if !matches!(url.scheme(), "http" | "https") {
                return None;
            }
            let key = stable_url(url);
            let rotates = key.1.len() != url.query_pairs().count();
            // Opaque tokens on generic endpoints can name entirely different items.
            if rotates
                && !discovery::direct_extension(url.path())
                && !key.1.iter().any(|(k, v)| {
                    !v.is_empty()
                        && matches!(
                            k.as_str(),
                            "id" | "file" | "file_id" | "asset_id" | "video_id" | "track_id"
                        )
                })
            {
                return None;
            }
            Some((key, rotates))
        };
        if self.url.query().is_none()
            && self
                .companion_audio
                .as_ref()
                .is_none_or(|a| a.query().is_none())
        {
            return None;
        }
        let video = signed(&self.url)?;
        let audio = match &self.companion_audio {
            Some(a) => Some(signed(a)?),
            None => None,
        };
        if !video.1 && !audio.as_ref().is_some_and(|a| a.1) {
            return None;
        }
        let key = serde_json::to_vec(&(self.kind, video, audio)).ok()?;
        Some(crate::storage::sha256(&key))
    }
}

fn replacement(request: &DownloadRequest, assets: &[Asset]) -> Option<Url> {
    let original = &request.source;
    let key = stable_url(original);
    let mut exact = None;
    let mut mirror = None;
    for asset in assets {
        for (candidate, primary) in std::iter::once((&asset.url, true))
            .chain(asset.companion_audio.iter().map(|u| (u, false)))
        {
            if candidate == original
                || net::validate_url(candidate, request.allow_private).is_err()
                || (original.scheme() == "https" && candidate.scheme() != "https")
            {
                continue;
            }
            let digest = primary
                .then_some(asset.sha256.as_ref())
                .flatten()
                .zip(request.expected_sha256.as_ref());
            if digest.is_some_and(|(observed, expected)| !observed.eq_ignore_ascii_case(expected)) {
                continue;
            }
            if stable_url(candidate) == key {
                if exact.is_some_and(|other| other != candidate) {
                    return None;
                }
                exact = Some(candidate);
            } else if digest.is_some() && !request.manifest && !media::is_manifest(candidate) {
                mirror = Some(candidate);
            }
        }
    }
    exact.or(mirror).cloned()
}

fn offline(err: &anyhow::Error) -> bool {
    // Never replay local scan, decode or filesystem failures as network failures.
    let Some(error) = err.downcast_ref::<reqwest::Error>() else {
        return false;
    };
    error.status().is_none() && net::retryable(err)
}

impl Engine {
    pub(super) async fn receive_job(
        &self,
        request: &DownloadRequest,
        path: &Path,
        policy: ScanPolicy,
        cancel: &CancellationToken,
        mut report: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<media::Window> {
        let mut current = request.clone();
        let mut retries = [1, 2, 4, 8, 15].into_iter();
        let mut page = request.referring_page.as_ref();
        let mut interrupted_since = None;
        loop {
            let error = match self
                .receive(&current, path, policy, cancel, &mut report)
                .await
            {
                Ok(window) => return Ok(window),
                Err(error) => error,
            };
            if cancel.is_cancelled()
                || !matches!(current.source.scheme(), "http" | "https")
                || current.http3
            {
                return Err(error);
            }
            let status = error
                .downcast_ref::<reqwest::Error>()
                .and_then(|e| e.status())
                .map(|s| s.as_u16());
            let interrupted = offline(&error);
            if (matches!(status, Some(403 | 404 | 410 | 500 | 502 | 503 | 504)) || interrupted)
                && let Some(origin) = page.take()
            {
                // Bypass the page cache on purpose. No cookies, JavaScript or credential
                // prompts. A different signed URL gets its own byte-range identity.
                let resolved = operation(
                    cancel,
                    tokio::time::timeout(
                        Duration::from_secs(18),
                        discovery::discover_with_rules(
                            &self.http,
                            origin,
                            request.allow_private,
                            super::marketplace::site_rules(&self.store),
                        ),
                    ),
                )
                .await?;
                if let Ok(Ok(result)) = resolved
                    && let Some(link) = replacement(request, &result.into_discovery().assets)
                {
                    discovery::require_file_url(&link)?;
                    ensure!(
                        !crate::protocols::is_torrent(&link),
                        "unexpected peer-to-peer source"
                    );
                    current.source = link;
                    continue;
                }
            }
            // A slow origin already used up the transport's per-read retry budget.
            // Do not stack a fresh series of long timeouts on every failed attempt.
            if interrupted
                && interrupted_since
                    .get_or_insert_with(tokio::time::Instant::now)
                    .elapsed()
                    < Duration::from_secs(45)
                && let Some(delay) = retries.next()
            {
                operation(cancel, tokio::time::sleep(Duration::from_secs(delay))).await?;
                continue;
            }
            return Err(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_keys_keep_both_tracks_and_variant_identity() -> Result<()> {
        let mut old = discovery::asset(
            Url::parse("https://example.org/film.mp4?quality=4&tag=a&tag=b&sig=old")?,
            None,
        );
        let mut updated = old.clone();
        updated.url.set_query(Some("quality=4&tag=a&tag=b&sig=new"));
        assert!(old.refresh_key().is_some());
        assert_eq!(old.refresh_key(), updated.refresh_key());
        for key in [
            "quality=3&tag=a&tag=b&sig=new",
            "quality=4&tag=b&tag=a&sig=new",
            "quality=4&tag=a&tag=b&other=1&sig=new",
        ] {
            let mut different = updated.clone();
            different.url.set_query(Some(key));
            assert_ne!(old.refresh_key(), different.refresh_key());
        }
        old.companion_audio = Some(Url::parse(
            "https://example.org/audio.m4a?lang=fr&token=old",
        )?);
        assert_ne!(old.refresh_key(), updated.refresh_key());
        updated.companion_audio = Some(Url::parse(
            "https://example.org/audio.m4a?lang=fr&token=new",
        )?);
        assert_eq!(old.refresh_key(), updated.refresh_key());
        updated.companion_audio = Some(Url::parse(
            "https://example.org/audio.m4a?lang=en&token=new",
        )?);
        assert_ne!(old.refresh_key(), updated.refresh_key());
        assert!(
            discovery::asset(Url::parse("https://example.org/get?token=secret")?, None)
                .refresh_key()
                .is_none()
        );
        assert!(
            discovery::asset(Url::parse("https://example.org/a.mp4")?, None)
                .refresh_key()
                .is_none()
        );
        Ok(())
    }
    #[test]
    fn refresh_is_bound_to_media_identity_and_origin() -> Result<()> {
        let url = Url::parse("https://example.org/v?quality=4&id=5&token=expired")?;
        let req = DownloadRequest::new(url, "ignore".into());
        let candidate = |s: &str| discovery::asset(Url::parse(s).unwrap(), Some("identical title"));
        let ok = candidate("https://example.org/v?quality=4&id=5&token=new");
        for other in [
            "https://example.org/v?quality=3&id=5&token=new",
            "https://example.org/v?quality=4&id=6&token=new",
            "https://example.net/v?quality=4&id=5&token=new",
            "https://example.org/other?quality=4&id=5&token=new",
        ] {
            assert!(replacement(&req, &[candidate(other)]).is_none());
        }
        assert_eq!(
            replacement(&req, std::slice::from_ref(&ok)),
            Some(ok.url.clone())
        );
        assert!(
            replacement(
                &req,
                &[
                    ok,
                    candidate("https://example.org/v?quality=4&id=5&token=other")
                ]
            )
            .is_none()
        );
        Ok(())
    }
}
