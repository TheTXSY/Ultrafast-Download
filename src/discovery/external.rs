use super::{
    Asset, checked, decoded_body, official_only, page_link, players, record_asset, scoped_client,
    send,
};
use crate::net::{Http, Traffic};
use dom_query::Document;
use reqwest::header;
use std::{collections::HashSet, time::Duration};
use tokio::task::JoinSet;
use url::Url;

pub(super) struct PlayerScripts {
    page: Url,
    base: Url,
    urls: Vec<Url>,
    video: bool,
    audio: bool,
}

impl PlayerScripts {
    pub fn new(page: Url) -> Self {
        Self {
            base: page.clone(),
            page,
            urls: Vec::new(),
            video: false,
            audio: false,
        }
    }

    pub fn needed(&self, assets: &[Asset]) -> bool {
        !self.urls.is_empty()
            && (!assets.iter().any(super::primary_media)
                || self.video
                    && !assets.iter().filter(|a| super::primary_media(a)).any(|a| {
                        matches!(a.kind, super::AssetKind::Video | super::AssetKind::Playlist)
                    })
                || self.audio
                    && !assets
                        .iter()
                        .filter(|a| super::primary_media(a))
                        .any(|a| a.kind == super::AssetKind::Audio || a.companion_audio.is_some()))
    }

    pub fn limit(&mut self, remaining: usize) -> usize {
        self.urls.truncate(remaining);
        self.urls.len()
    }

    pub fn collect(&mut self, doc: &Document, base: &Url) {
        self.video = doc
            .select("video,video-js,amp-video,mux-player,media-player,[data-video-id],meta[property='og:video']")
            .exists();
        self.audio = doc.select("audio,amp-audio,[data-audio-id]").exists();
        self.base = base.clone();
        let mut choices = Vec::new();
        for node in doc.select("script[src]").nodes().iter().take(96) {
            if !players::is_javascript(&node.attr("type").unwrap_or_default()) {
                continue;
            }
            let Some(url) = node.attr("src").and_then(|s| page_link(base, &s)) else {
                continue;
            };
            if url.origin() != self.page.origin() || official_only(&url).is_some() {
                continue;
            }
            let path = url.path().to_ascii_lowercase();
            let Some(name) = path
                .rsplit('/')
                .next()
                .and_then(|n| n.strip_suffix(".mjs").or_else(|| n.strip_suffix(".js")))
            else {
                continue;
            };
            if name.ends_with(".min")
                || ["/vendor/", "/node_modules/"]
                    .iter()
                    .any(|p| path.contains(p))
            {
                continue;
            }
            let priority = if name.split(['.', '-', '_']).any(|s| {
                matches!(
                    s,
                    "player" | "playlist" | "music" | "video" | "audio" | "setup"
                )
            }) {
                0
            } else if matches!(name, "app" | "index" | "main" | "script") {
                1
            } else {
                continue;
            };
            let named = |key: &str| name.split(['.', '-', '_']).any(|s| s == key);
            self.video |= named("video") || named("player");
            self.audio |= named("audio") || named("music");
            if !choices.iter().any(|(_, u)| u == &url) {
                choices.push((priority, url));
            }
        }
        choices.sort_by_key(|(priority, _)| *priority);
        self.urls
            .extend(choices.into_iter().take(2).map(|(_, u)| u));
    }

    pub async fn resolve(self, http: &Http, allow_private: bool) -> Vec<Asset> {
        if self.urls.is_empty() {
            return Vec::new();
        }
        let origin = self.page.origin();
        let Ok(client) = scoped_client(allow_private, move |u| {
            u.origin() == origin && official_only(u).is_none()
        }) else {
            return Vec::new();
        };
        let mut probes = JoinSet::new();
        for (index, url) in self.urls.into_iter().enumerate() {
            let client = client.clone();
            let http = http.clone();
            probes.spawn(async move {
                let fetch = async {
                    let permit = http.admit(&url, Traffic::Interactive).await.ok()?;
                    let response = send(
                        client
                            .get(url)
                            .header(header::ACCEPT_ENCODING, crate::net::DOCUMENT_ENCODINGS),
                    )
                    .await
                    .ok()?;
                    permit.observe(&response);
                    let response = checked(response).ok()?;
                    let mime = response
                        .headers()
                        .get(header::CONTENT_TYPE)?
                        .to_str()
                        .ok()?
                        .split(';')
                        .next()?
                        .trim();
                    if mime.is_empty() || !players::is_javascript(mime) {
                        return None;
                    }
                    decoded_body(response, players::SCRIPT_LIMIT).await.ok()
                };
                (
                    index,
                    tokio::time::timeout(Duration::from_secs(3), fetch)
                        .await
                        .ok()
                        .flatten(),
                )
            });
        }
        let mut bodies = Vec::new();
        while let Some(result) = probes.join_next().await {
            if let Ok((index, Some(body))) = result {
                bodies.push((index, body));
            }
        }
        bodies.sort_by_key(|(index, _)| *index);
        if bodies.is_empty() {
            return Vec::new();
        }
        tokio::task::spawn_blocking(move || {
            let mut assets = Vec::new();
            let mut known = HashSet::new();
            for (_, body) in bodies {
                if let Ok(code) = std::str::from_utf8(&body) {
                    // Classic player URLs resolve relative to the document, including <base>.
                    players::external_script(code, &mut |url, name, kind| {
                        record_asset(&self.base, &mut assets, &mut known, url, name, kind);
                    });
                }
            }
            assets
        })
        .await
        .unwrap_or_default()
    }
}
