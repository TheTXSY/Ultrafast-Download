use super::{ASSETS_LIMIT, Asset, AssetKind, Discovery, asset, mime_kind, page_link, path_kind};
use serde_json::Value;
use std::collections::HashSet;
use url::Url;

pub(super) type Emit<'a> = &'a mut dyn FnMut(&str, Option<String>, Option<AssetKind>);

fn media_kind(url: &str, mime: Option<&str>) -> Option<AssetKind> {
    mime.and_then(mime_kind).or_else(|| {
        match path_kind(url.split(['?', '#']).next().unwrap_or("")) {
            kind @ (AssetKind::Audio | AssetKind::Video | AssetKind::Playlist) => Some(kind),
            _ => None,
        }
    })
}
fn schema_kind(value: &Value) -> Option<AssetKind> {
    let ty = value.get("@type")?;
    let types = ty
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(ty));
    for t in types.iter().filter_map(Value::as_str) {
        match t.rsplit(['/', ':']).next()? {
            "VideoObject" => return Some(AssetKind::Video),
            "AudioObject" | "MusicRecording" => return Some(AssetKind::Audio),
            "ImageObject" | "Photograph" => return Some(AssetKind::Image),
            "DataDownload" | "DigitalDocument" | "3DModel" => return Some(AssetKind::File),
            "MediaObject" => {
                if let Some(k) = value["encodingFormat"].as_str().and_then(mime_kind) {
                    return Some(k);
                }
            }
            _ => (),
        }
    }
    None
}

pub(super) fn protection_key(key: &str) -> bool {
    matches!(
        key,
        "drm"
            | "drmInfo"
            | "keySystem"
            | "requiresAuth"
            | "isPrivate"
            | "keySystemOptions"
            | "keySystems"
            | "licenseUrl"
            | "protection"
            | "contentProtection"
            | "protectionData"
    )
}

pub(super) const PLAYER_FORMATS: &[(&str, &str)] = &[
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("oga", "audio/ogg"),
    ("wav", "audio/wav"),
    ("webma", "audio/webm"),
    ("m4v", "video/mp4"),
    ("ogv", "video/ogg"),
    ("webmv", "video/webm"),
];

pub(super) fn player(value: &Value, hint: Option<AssetKind>, push: Emit<'_>) {
    let mut todo = vec![(value, hint, None::<&str>)];
    let mut budget = 2048usize;
    while let Some((node, hint, inherited_title)) = todo.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        if let Some(array) = node.as_array() {
            todo.extend(
                array
                    .iter()
                    .take(budget.saturating_sub(todo.len()))
                    .rev()
                    .map(|v| (v, hint, inherited_title)),
            );
            continue;
        }
        if node.as_object().is_some_and(blocked) {
            continue;
        }
        let title = node
            .get("title")
            .and_then(Value::as_str)
            .or(inherited_title);
        let mime = node
            .get("type")
            .or_else(|| node.get("mimeType"))
            .and_then(Value::as_str);
        let hint = match mime {
            Some("audio") => Some(AssetKind::Audio),
            Some("video") => Some(AssetKind::Video),
            Some("hls" | "dash") => Some(AssetKind::Playlist),
            _ => mime.and_then(mime_kind).or(hint),
        };
        let url = node.as_str().or_else(|| {
            ["file", "src", "url"]
                .into_iter()
                .find_map(|k| node.get(k)?.as_str())
        });
        if let Some(url) = url
            && !url.is_empty()
            && !url.chars().any(char::is_control)
            && let Some(kind) = media_kind(url, mime)
                .map(|k| {
                    if k == AssetKind::Video && hint == Some(AssetKind::Audio) {
                        AssetKind::Audio
                    } else {
                        k
                    }
                })
                .or(hint)
            && matches!(
                kind,
                AssetKind::Audio | AssetKind::Video | AssetKind::Playlist
            )
        {
            let name = media_name(url, mime, title, node.get("label").and_then(Value::as_str));
            push(url, name, Some(kind));
        }
        if let Some(tracks) = node.get("tracks").and_then(Value::as_array) {
            for track in tracks.iter().take(32) {
                if matches!(track["kind"].as_str(), Some("subtitles" | "captions"))
                    && !track.as_object().is_some_and(blocked)
                    && let Some(raw) = track["src"].as_str().or_else(|| track["file"].as_str())
                    && !raw.trim().is_empty()
                {
                    push(raw, None, Some(AssetKind::File));
                }
            }
        }
        if let Some(array) = node.get("src").filter(|v| v.is_array()) {
            todo.push((array, hint, title));
        }
        for &(format, mime) in PLAYER_FORMATS {
            if let Some(url) = node.get(format).and_then(Value::as_str) {
                push(
                    url,
                    media_name(url, Some(mime), title, None),
                    mime_kind(mime),
                );
            }
        }
        for key in ["playlist", "sources", "source"] {
            if let Some(v) = node.get(key) {
                todo.push((v, hint, title));
            }
        }
    }
}

pub(super) fn media_name(
    url: &str,
    mime: Option<&str>,
    title: Option<&str>,
    label: Option<&str>,
) -> Option<String> {
    let tail = url.split(['?', '#']).next()?.rsplit('/').next()?;
    let ext = match mime
        .unwrap_or("")
        .split(';')
        .next()?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "video/mp4" | "mp4" => "mp4",
        "audio/mp4" => "m4a",
        "audio/mpeg" | "mp3" => "mp3",
        "video/webm" | "audio/webm" => "webm",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" => "wav",
        _ if media_kind(tail, None).is_some() => tail.rsplit_once('.')?.1,
        m if !tail.contains('.') => super::formats::mime_extension(m)?,
        _ => return None,
    };
    let stem = title
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tail.rsplit_once('.').map_or(tail, |p| p.0));
    let stem: String = stem.trim().chars().take(100).collect();
    let label: String = label.unwrap_or("").trim().chars().take(28).collect();
    let stem = if label.is_empty() {
        stem
    } else {
        format!("{stem} - {label}")
    };
    Some(crate::safe_filename(&format!(
        "{}.{}",
        if stem.is_empty() { "media" } else { &stem },
        ext
    )))
}

pub(super) fn blocked(obj: &serde_json::Map<String, Value>) -> bool {
    obj.iter()
        .any(|(k, v)| protection_key(k) && !v.is_null() && v.as_bool() != Some(false))
}

// JSON-LD allows repeated properties and explicit IRI references. Never
// interpret a schema object's page URL or embedded player as the file.
fn schema_urls(field: &Value) -> impl Iterator<Item = &str> {
    field
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(field))
        .iter()
        .take(64)
        .filter(|v| !v.as_object().is_some_and(blocked))
        .filter_map(|v| v.as_str().or_else(|| v.get("@id")?.as_str()))
        .filter(|url| !url.trim().is_empty() && !url.trim().starts_with("_:"))
}

pub(super) fn json(root: &Value, schema: bool, push: Emit<'_>) {
    let mut todo = vec![(root, false, None)];
    let mut budget = 8192usize;
    while let Some((node, in_sources, inherited)) = todo.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        match node {
            Value::Object(obj) => {
                if blocked(obj) {
                    continue;
                }
                let kind = if schema {
                    schema_kind(node).or(inherited)
                } else {
                    None
                };
                if schema {
                    for url in schema_urls(&node["contentUrl"]) {
                        let mime = node["encodingFormat"].as_str();
                        if let Some(k) = kind.or_else(|| media_kind(url, mime)) {
                            push(url, media_name(url, mime, None, None), Some(k));
                        }
                    }
                    for raw in schema_urls(&node["downloadUrl"]) {
                        push(raw, None, Some(AssetKind::File));
                    }
                    if kind.is_some() {
                        for raw in schema_urls(&node["thumbnailUrl"]) {
                            push(raw, None, Some(AssetKind::Image));
                        }
                    }
                } else if in_sources || obj.contains_key("type") || obj.contains_key("mimeType") {
                    let mime = node["type"].as_str().or_else(|| node["mimeType"].as_str());
                    if let Some(url) = ["file", "src", "url"].iter().find_map(|k| node[k].as_str())
                        && let Some(k) = media_kind(url, mime)
                    {
                        push(url, media_name(url, mime, None, None), Some(k));
                    }
                }
                for (key, v) in obj.iter().rev().take(budget.saturating_sub(todo.len())) {
                    let inherit =
                        matches!(key.as_str(), "encoding" | "associatedMedia" | "contentUrl")
                            .then_some(kind)
                            .flatten();
                    todo.push((
                        v,
                        matches!(key.as_str(), "sources" | "source" | "renditions"),
                        inherit,
                    ));
                }
            }
            Value::Array(items) => todo.extend(
                items
                    .iter()
                    .take(budget.saturating_sub(todo.len()))
                    .rev()
                    .map(|v| (v, in_sources, inherited)),
            ),
            Value::String(url) if in_sources && !schema => {
                if let Some(k) = media_kind(url, None) {
                    push(url, None, Some(k));
                }
            }
            _ => (),
        }
    }
}

pub(super) fn feed(base: &Url, bytes: &[u8]) -> Option<Discovery> {
    let raw = std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}');
    if raw.trim_start().starts_with('{') {
        return json_feed(base, raw);
    }
    let doc = roxmltree::Document::parse_with_options(
        raw,
        roxmltree::ParsingOptions {
            nodes_limit: 60_000,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    let channel = match root.tag_name().name() {
        "rss" => root.children().find(|n| n.has_tag_name("channel"))?,
        "feed" | "RDF" => root,
        _ => return None,
    };
    let child_title = |n: roxmltree::Node<'_, '_>| {
        n.children()
            .find(|c| c.is_element() && c.tag_name().name() == "title")
            .and_then(|c| c.text())
            .map(|s| s.trim().chars().take(130).collect::<String>())
    };
    let title = child_title(channel).unwrap_or_else(|| "媒体订阅".into());
    let mut assets: Vec<Asset> = Vec::new();
    let mut seen = HashSet::new();
    for n in channel.descendants().filter(|n| n.is_element()) {
        if assets.len() >= ASSETS_LIMIT {
            break;
        }
        let transcript = n.tag_name().name() == "transcript"
            && n.tag_name().namespace() == Some("https://podcastindex.org/namespace/1.0");
        let link = match n.tag_name().name() {
            "transcript" if transcript => n.attribute("url"),
            "content"
                if n.tag_name().namespace() == Some("http://www.w3.org/2005/Atom")
                    && n.attribute("type").and_then(mime_kind).is_some() =>
            {
                n.attribute("src")
            }
            "enclosure" => n.attribute("url"),
            "link" if n.attribute("rel") == Some("enclosure") => n.attribute("href"),
            "content" if n.tag_name().namespace() == Some("http://search.yahoo.com/mrss/") => {
                n.attribute("url")
            }
            _ => None,
        };
        let Some(raw) = link else { continue };
        let mut context = base.clone();
        let mut layers = n
            .ancestors()
            .filter_map(|a| a.attribute(("http://www.w3.org/XML/1998/namespace", "base")))
            .collect::<Vec<_>>();
        let mut valid = true;
        while let Some(layer) = layers.pop() {
            if let Some(next) = page_link(&context, layer) {
                context = next;
            } else {
                valid = false;
                break;
            }
        }
        if !valid {
            continue;
        }
        let Some(url) = page_link(&context, raw) else {
            continue;
        };
        if super::official_page_handoff(&url).is_some() || !seen.insert(url.clone()) {
            continue;
        }
        let mut item = asset(url, None);
        if let Some(k) = media_kind(raw, n.attribute("type")) {
            item.kind = k;
        }
        if transcript {
            item.context = Some(Box::new(crate::AssetContext {
                role: crate::AssetRole::Subtitles,
                player: None,
                detail: n
                    .attribute("language")
                    .map(|s| s.chars().take(32).collect()),
            }));
        }
        if let Some(name) = n
            .ancestors()
            .find(|a| a.is_element() && matches!(a.tag_name().name(), "entry" | "item"))
            .and_then(child_title)
        {
            name_attachment(&mut item, &name, n.attribute("type"));
        }
        item.bytes = n
            .attribute("length")
            .or_else(|| n.attribute("fileSize"))
            .and_then(|l| l.parse().ok())
            .filter(|n| *n > 0);
        assets.push(item);
    }
    Some(Discovery {
        title,
        assets,
        note: None,
    })
}

fn name_attachment(item: &mut Asset, title: &str, mime: Option<&str>) {
    let title = title.trim();
    if title.is_empty() {
        return;
    }
    let ext = std::path::Path::new(&item.title)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.len() <= 8 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .or_else(|| {
            match mime?
                .split(';')
                .next()?
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "audio/mpeg" => Some("mp3"),
                "audio/mp4" => Some("m4a"),
                "video/mp4" => Some("mp4"),
                "audio/ogg" => Some("ogg"),
                "video/webm" | "audio/webm" => Some("webm"),
                _ => None,
            }
        });
    if let Some(ext) = ext {
        let title: String = title.chars().take(130).collect();
        item.title = crate::safe_filename(&format!("{title}.{ext}"));
    }
}

fn json_feed(base: &Url, raw: &str) -> Option<Discovery> {
    let feed: Value = serde_json::from_str(raw).ok()?;
    if !matches!(
        feed["version"].as_str(),
        Some("https://jsonfeed.org/version/1" | "https://jsonfeed.org/version/1.1")
    ) {
        return None;
    }
    let title = feed["title"].as_str()?.chars().take(180).collect();
    let mut seen = HashSet::new();
    let mut assets = Vec::new();
    for entry in feed["items"].as_array()? {
        for attachment in entry["attachments"].as_array().into_iter().flatten() {
            let Some(url) = attachment["url"].as_str().and_then(|s| page_link(base, s)) else {
                continue;
            };
            if super::official_page_handoff(&url).is_some() || !seen.insert(url.clone()) {
                continue;
            }
            let mut item = asset(url, None);
            let mime = attachment["mime_type"].as_str();
            if let Some(kind) = mime.and_then(mime_kind) {
                item.kind = kind;
            }
            if let Some(name) = attachment["title"]
                .as_str()
                .or_else(|| entry["title"].as_str())
            {
                name_attachment(&mut item, name, mime);
            }
            item.bytes = attachment["size_in_bytes"].as_u64();
            assets.push(item);
            if assets.len() == ASSETS_LIMIT {
                return Some(Discovery {
                    title,
                    assets,
                    note: None,
                });
            }
        }
    }
    Some(Discovery {
        title,
        assets,
        note: None,
    })
}
