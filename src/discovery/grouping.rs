//! Keep DOM relationships separate from URL identity. Never reorder the asset list:
//! browser selections and queue receipts refer to the original indices.
use super::{Document, HashMap, Url, page_link};
use crate::{Asset, AssetContext, AssetKind, AssetRole};
use dom_query::NodeRef;

fn region(node: &NodeRef<'_>) -> Option<AssetRole> {
    for el in std::iter::once(*node).chain(node.ancestors_it(Some(7))) {
        for name in ["class", "id", "aria-label", "data-section"] {
            let Some(value) = el.attr(name) else { continue };
            let value: String = value
                .chars()
                .take(200)
                .collect::<String>()
                .to_ascii_lowercase();
            let tokens = value.split(|c: char| !c.is_alphanumeric());
            for s in tokens {
                match s {
                    "recommend" | "recommendations" | "recommended" | "related" | "suggestions"
                    | "suggested" | "推荐" | "相关推荐" => return Some(AssetRole::Related),
                    "episode" | "episodes" | "collection" | "season" | "playlist" | "分集"
                    | "合集" => return Some(AssetRole::Collection),
                    _ => (),
                }
            }
        }
    }
    None
}

// Prefer a declared article player over a small autoplay teaser. Only use
// explicit markup, never ranking as evidence of download permission.
fn prominence(el: &NodeRef<'_>) -> i32 {
    let mut score = 0;
    for ancestor in el.ancestors_it(Some(8)) {
        match ancestor.node_name().as_deref() {
            Some("main" | "article") => score += 5,
            Some("aside" | "nav" | "footer") => score -= 8,
            _ => (),
        }
    }
    if el.attr("controls").is_some() {
        score += 3;
    }
    if el.attr("poster").is_some() {
        score += 1;
    }
    if el.attr("hidden").is_some() || el.attr("aria-hidden").as_deref() == Some("true") {
        score -= 16;
    }
    if el.attr("muted").is_some() && el.attr("loop").is_some() {
        score -= 4;
    }
    if let Some(width) = el.attr("width").and_then(|w| w.parse::<u32>().ok()) {
        score += match width {
            0..=240 => -5,
            640.. => 3,
            _ => 0,
        };
    }
    score
}

fn detail(el: &NodeRef<'_>) -> Option<String> {
    let mut fields = Vec::new();
    if let Some(value) = [
        "label",
        "srclang",
        "data-quality",
        "res",
        "size",
        "data-res",
        "data-height",
    ]
    .iter()
    .find_map(|key| el.attr(key).filter(|v| !v.trim().is_empty()))
    {
        fields.push(
            value
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(48)
                .collect::<String>(),
        );
    }
    if let Some(value) = el.attr("type") {
        for part in value.split(';').skip(1) {
            if let Some((k, v)) = part.split_once('=')
                && k.trim().eq_ignore_ascii_case("codecs")
            {
                let code = v.trim().trim_matches(['"', '\'']);
                if code.len() <= 44
                    && !code.is_empty()
                    && code
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".,-_ ".contains(c))
                {
                    fields.push(code.to_string());
                }
                break;
            }
        }
    }
    if let Some(seconds) = el
        .attr("data-duration")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|s| (1..=604800).contains(s))
    {
        fields.push(format!("{}:{:02}", seconds / 60, seconds % 60));
    }
    (!fields.is_empty()).then(|| fields.join(" · "))
}

pub(super) fn annotate(
    doc: &Document,
    base: &Url,
    assets: &mut [Asset],
    rules: &[super::SiteRule],
    page: &Url,
) {
    if assets.is_empty() {
        return;
    }
    let mut lookup: HashMap<_, _> = assets.iter_mut().map(|a| (a.url.clone(), a)).collect();
    let host = page.host_str().unwrap_or_default();
    let player_attrs = rules
        .iter()
        .filter(|r| {
            r.attribute.starts_with("data-")
                && (r.host == "*"
                    || r.host == host
                    || host.strip_suffix(&r.host).is_some_and(|s| s.ends_with('.')))
                && matches!(
                    r.kind,
                    AssetKind::Audio | AssetKind::Video | AssetKind::Playlist
                )
        })
        .map(|r| r.attribute.as_str())
        .collect::<Vec<_>>();
    let mut players = HashMap::new();
    let mut primary = None;
    let mut best = i32::MIN;
    for (i, el) in doc
        .select("video,audio,video-js,amp-video,amp-audio,mux-player,media-player")
        .nodes()
        .iter()
        .take(256)
        .enumerate()
    {
        let id = i as u16 + 1;
        if !matches!(el.node_name().as_deref(), Some("audio" | "amp-audio"))
            && region(el).is_none()
            && prominence(el) > best
        {
            best = prominence(el);
            primary = Some(id);
        }
        players.insert(el.id, id);
    }
    let selector = concat!(
        "video,audio,video-js,amp-video,amp-audio,media-player,mux-player,",
        "source,track,img,a[href],meta[content]"
    );
    for el in doc.select(selector).nodes().iter().take(2600) {
        let tag = el.node_name().unwrap_or_default();
        let attr = match tag.as_ref() {
            "meta"
                if matches!(
                    el.attr("property").as_deref(),
                    Some("og:image" | "og:image:secure_url")
                ) =>
            {
                "content"
            }
            "meta" => continue,
            "a" => "href",
            _ => "src",
        };
        let player = std::iter::once(*el)
            .chain(el.ancestors_it(Some(5)))
            .find_map(|p| players.get(&p.id).copied());
        for key in [
            attr,
            "data-src",
            "data-lazy-src",
            "data-original",
            "data-poster",
            "poster",
            "data-hls",
            "data-dash",
            "data-manifest",
            "data-video-url",
            "data-audio-url",
            "data-hls-url",
            "data-dash-url",
            "data-manifest-url",
        ]
        .into_iter()
        .chain(player_attrs.iter().copied().filter(|_| player.is_some()))
        {
            let Some(raw) = el.attr(key) else { continue };
            let Some(url) = page_link(base, &raw) else {
                continue;
            };
            let Some(asset) = lookup.get_mut(&url) else {
                continue;
            };
            let section = region(el);
            let role = if section == Some(AssetRole::Related) {
                AssetRole::Related
            } else if matches!(key, "poster" | "data-poster") || attr == "content" {
                AssetRole::Cover
            } else if tag.as_ref() == "track" || super::is_caption(&url) {
                AssetRole::Subtitles
            } else if section == Some(AssetRole::Collection) {
                AssetRole::Collection
            } else {
                match asset.kind {
                    AssetKind::Audio => AssetRole::Audio,
                    AssetKind::Video | AssetKind::Playlist
                        if player.is_some() && player == primary =>
                    {
                        AssetRole::Main
                    }
                    AssetKind::Video | AssetKind::Playlist if player.is_some() => {
                        AssetRole::Collection
                    }
                    _ => continue,
                }
            };
            if let Some(ctx) = &asset.context
                && (ctx.role == AssetRole::Main
                    || (ctx.player.is_some() && player.is_none())
                    || (role == AssetRole::Related && ctx.role != role))
            {
                continue;
            }
            let detail = detail(el);
            asset.context = Some(Box::new(AssetContext {
                role,
                player,
                detail,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn article_outranks_looping_teaser_and_keeps_metadata() {
        let html = br#"<video src="teaser.mp4" muted loop width="190"></video>
        <main><video controls data-poster="cover.jpg"><source data-lazy-src="full.mp4" data-quality="1080p"
            type='video/mp4; codecs="avc1.42E01E"' data-duration="125">
            <track data-src="en.vtt"></video></main>"#;
        let (_, list, _) =
            super::super::parse_page(Url::parse("https://example.org/").unwrap(), html);
        let at = |path| {
            list.iter()
                .find(|a| a.url.path() == path)
                .unwrap()
                .context
                .as_ref()
                .unwrap()
        };
        assert_eq!(at("/full.mp4").role, AssetRole::Main);
        assert_eq!(at("/teaser.mp4").role, AssetRole::Collection);
        assert_eq!(
            at("/full.mp4").detail.as_deref(),
            Some("1080p · avc1.42E01E · 2:05")
        );
        assert_eq!(at("/en.vtt").player, at("/cover.jpg").player);
    }

    #[test]
    fn alternatives_share_a_player_and_recommendations_are_separate() {
        let html = br#"<div class="related-list"><video src="other.mp4"></video></div>
          <video poster="cover.jpg"><source label="720p" src="a.mp4">
          <source label="1080p" src="b.mp4"><track src="subs?lang=fr" srclang="fr"></video>
          <ul class="episodes"><li><a href="next.mp4">next</a></li></ul>"#;
        let (_, assets, _) =
            super::super::parse_page(Url::parse("https://example.org/").unwrap(), html);
        let get = |s: &str| {
            assets
                .iter()
                .find(|a| a.url.path() == s)
                .unwrap()
                .context
                .as_ref()
                .unwrap()
        };
        assert_eq!(get("/a.mp4").role, AssetRole::Main);
        assert_eq!(get("/a.mp4").player, get("/b.mp4").player);
        assert_eq!(get("/b.mp4").detail.as_deref(), Some("1080p"));
        assert_eq!(get("/subs").role, AssetRole::Subtitles);
        assert_eq!(get("/subs").player, get("/cover.jpg").player);
        assert_eq!(get("/next.mp4").role, AssetRole::Collection);
        assert_eq!(get("/other.mp4").role, AssetRole::Related);
    }
}
