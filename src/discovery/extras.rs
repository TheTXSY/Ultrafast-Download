//! Bounded, declarative hints only. Never follow a form, click a control or run
//! site JavaScript to turn an ambiguous candidate into a file.
use super::{AssetKind, Document, Url, direct_extension, page_link, structured::Emit};
use dom_query::NodeRef;

pub(super) fn download_link(node: &NodeRef<'_>) -> bool {
    let label = node
        .attr("aria-label")
        .or_else(|| node.attr("title"))
        .unwrap_or_else(|| node.text());
    let v = label.trim();
    if v.len() > 200 {
        return false;
    }
    let mut parts = v.split(|c: char| c.is_whitespace() || matches!(c, ':' | '：' | '(' | '（'));
    matches!(
        parts.next().unwrap_or_default().to_lowercase().as_str(),
        "download"
            | "télécharger"
            | "téléchargement"
            | "下载"
            | "下载文件"
            | "下载原图"
            | "保存原图"
            | "下载附件"
            | "导出文件"
    )
}

// A data URI has a comma of its own. Splitting on every comma invents a second
// HTTP URL from its payload. Descriptors start only after whitespace.
fn candidates(mut srcset: &str, push: Emit<'_>) {
    for _ in 0..16 {
        srcset = srcset.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
        if srcset.is_empty() {
            break;
        }
        let end = srcset
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(srcset.len());
        let (raw, rest) = srcset.split_at(end);
        let url = raw.trim_end_matches(',');
        if !url.is_empty() {
            push(url, None, Some(AssetKind::Image));
        }
        if raw.ends_with(',') {
            srcset = rest;
        } else if let Some((_, next)) = rest.split_once(',') {
            srcset = next;
        } else {
            break;
        }
    }
}

pub(super) fn extract(doc: &Document, base: &Url, push: Emit<'_>) {
    for node in doc
        .select("link[rel~=preload][as=image][imagesrcset]")
        .nodes()
        .iter()
        .take(100)
    {
        if let Some(raw) = node.attr("imagesrcset") {
            candidates(&raw, push);
        }
    }
    let photos = doc.select("img,picture source,svg image,input[type=image]");
    for node in photos.nodes().iter().take(1200) {
        if node.node_name().as_deref() != Some("img")
            && let Some(src) = node.attr("data-src")
        {
            push(&src, None, Some(AssetKind::Image));
        }
        for name in [
            "data-original",
            "data-original-src",
            "data-lazy-src",
            "data-lazy",
            "data-zoom-image",
            "data-full-src",
            "data-large",
            "data-hires",
            "data-actualsrc",
            "data-url",
            "href",
            "xlink:href",
        ] {
            if let Some(raw) = node.attr(name)
                && (name != "data-url" && name != "data-lazy" || raw.contains(['/', '.']))
            {
                push(&raw, None, Some(AssetKind::Image));
            }
        }
        if node.node_name().as_deref() == Some("input")
            && let Some(src) = node.attr("src")
        {
            push(&src, None, Some(AssetKind::Image));
        }
        for attr in ["srcset", "data-srcset", "data-lazy-srcset"] {
            if let Some(srcset) = node.attr(attr) {
                candidates(&srcset, push);
            }
        }
    }
    let declarations = [
        ("data-download-url", AssetKind::File),
        ("data-download", AssetKind::File),
        ("data-file-url", AssetKind::File),
        ("data-attachment-url", AssetKind::File),
        ("data-video-url", AssetKind::Video),
        ("data-audio-url", AssetKind::Audio),
        ("data-hls-url", AssetKind::Playlist),
        ("data-dash-url", AssetKind::Playlist),
        ("data-manifest-url", AssetKind::Playlist),
        ("data-image-url", AssetKind::Image),
        ("data-subtitle-url", AssetKind::File),
    ];
    let selector = declarations
        .iter()
        .map(|(k, _)| format!("[{k}]"))
        .collect::<Vec<_>>()
        .join(",");
    for node in doc.select(&selector).nodes().iter().take(400) {
        for (attr, kind) in declarations {
            if let Some(raw) = node.attr(attr)
                && !raw.trim().starts_with('#')
                && !matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "" | "true" | "false" | "null" | "undefined" | "auto" | "0" | "1"
                )
                && (attr != "data-download" || raw.contains(['/', '.', '?']))
            {
                let title = node
                    .attr("data-filename")
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
                push(raw.trim(), title, Some(kind));
            }
        }
    }
    for node in doc.select("model-viewer,link[rel~=icon],link[rel~=apple-touch-icon],link[rel~=mask-icon],meta[name='twitter:image'],meta[property='twitter:image']").nodes().iter().take(150) {
        for (attr, kind) in [("src",AssetKind::File),("ios-src",AssetKind::File),("poster",AssetKind::Image),("href",AssetKind::Image),("content",AssetKind::Image)] {
            if let Some(value)=node.attr(attr) {push(&value,None,Some(kind));}
        }
    }
    for node in doc
        .select("[data-href],[data-url],[data-file]")
        .nodes()
        .iter()
        .take(500)
    {
        for attr in ["data-href", "data-url", "data-file"] {
            if let Some(value) = node.attr(attr)
                && let Some(url) = page_link(base, &value)
                && direct_extension(url.path())
            {
                push(&value, None, None);
            }
        }
    }
    for url in crate::mirror::inline_assets(doc, base) {
        push(url.as_str(), None, None);
    }
}
