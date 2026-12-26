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
    for (i, el) in doc
        .select("video,audio,video-js,amp-video,amp-audio,mux-player,media-player")
        .nodes()
        .iter()
        .take(256)
        .enumerate()
    {
        let id = i as u16 + 1;
        if primary.is_none()
            && !matches!(el.node_name().as_deref(), Some("audio" | "amp-audio"))
            && region(el).is_none()
        {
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
            } else if key == "poster" || attr == "content" {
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
            let detail = ["label", "srclang", "data-quality", "res", "size"]
                .iter()
                .find_map(|key| el.attr(key).filter(|v| !v.is_empty()))
                .map(|v| v.chars().filter(|c| !c.is_control()).take(48).collect());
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
