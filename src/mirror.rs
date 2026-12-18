use crate::{CrawledPage, discovery::document_base, storage::read_bounded};
use cssparser::{ParseError, Parser, ParserInput, Token};
use dom_query::Document;
use std::{collections::HashMap, ops::Range, path::Path};
use url::Url;

pub(crate) const POLICY: &str = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src file:; media-src file:; base-uri 'none'; form-action 'none'";

type CssReferences = Vec<(Range<usize>, String)>;

fn css_references(css: &str) -> Option<CssReferences> {
    parse_references(css, true)
}

// Discovery can list a typeface without ever copying an active @font-face
// declaration into a saved page. Keep the rewrite allowlist independent.
fn parse_references(css: &str, rewriting: bool) -> Option<CssReferences> {
    if css.len() > 256 * 1024 || css.contains('<') {
        return None;
    }
    let mut input = ParserInput::new(css);
    let mut urls = Vec::new();
    scan_css(&mut Parser::new(&mut input), 0, &mut urls, rewriting).ok()?;
    Some(urls)
}

fn scan_css<'a>(
    parser: &mut Parser<'a, '_>,
    depth: u8,
    urls: &mut CssReferences,
    rewriting: bool,
) -> Result<(), ParseError<'a, ()>> {
    if depth == 32 {
        return Err(parser.new_custom_error(()));
    }
    while !parser.is_exhausted() {
        let start = parser.position().byte_index();
        let token = parser.next_including_whitespace_and_comments()?.clone();
        let url = match token {
            Token::UnquotedUrl(url) => Some(url.to_string()),
            Token::Function(name) if name.eq_ignore_ascii_case("url") => Some(
                parser
                    .parse_nested_block(|nested| Ok(nested.expect_string_cloned()?.to_string()))?,
            ),
            Token::Function(name)
                if rewriting
                    && ["image-set", "-webkit-image-set", "src", "image", "paint"]
                        .iter()
                        .any(|keyword| name.eq_ignore_ascii_case(keyword)) =>
            {
                return Err(parser.new_custom_error(()));
            }
            Token::AtKeyword(name)
                if rewriting
                    && ["import", "namespace", "font-face"]
                        .iter()
                        .any(|keyword| name.eq_ignore_ascii_case(keyword)) =>
            {
                return Err(parser.new_custom_error(()));
            }
            Token::Function(_)
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock
            | Token::CurlyBracketBlock => {
                parser.parse_nested_block(|nested| scan_css(nested, depth + 1, urls, rewriting))?;
                None
            }
            token if token.is_parse_error() => return Err(parser.new_custom_error(())),
            _ => None,
        };
        if let Some(url) = url {
            if urls.len() == 128 {
                return Err(parser.new_custom_error(()));
            }
            urls.push((start..parser.position().byte_index(), url));
        }
    }
    Ok(())
}

fn image_reference(base: &Url, raw: &str) -> Option<Url> {
    let mut url = base.join(raw).ok()?;
    url.set_fragment(None);
    let path = url.path().to_ascii_lowercase();
    (matches!(url.scheme(), "http" | "https")
        && matches!(
            path.rsplit('.').next()?,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "ico" | "bmp"
        ))
    .then_some(url)
}

pub(crate) fn inline_assets(doc: &Document, base: &Url) -> Vec<Url> {
    doc.select("style, [style]")
        .nodes()
        .iter()
        .take(128)
        .filter_map(|node| {
            parse_references(
                &node
                    .attr("style")
                    .map_or_else(|| node.text().to_string(), |css| css.to_string()),
                false,
            )
        })
        .flatten()
        .filter_map(|(_, raw)| crate::discovery::page_link(base, &raw))
        .filter(|url| crate::discovery::is_visual_style(url.path()))
        .take(128)
        .collect()
}

fn inline_style(css: &str, base: &Url, assets: &HashMap<Url, String>) -> Option<String> {
    let mut safe = String::new();
    let mut offset = 0;
    for (span, raw) in css_references(css)? {
        safe.push_str(&css[offset..span.start]);
        let local = image_reference(base, &raw)
            .and_then(|url| link(base, url.as_str(), &HashMap::new(), assets));
        safe.push_str("url(\"");
        safe.push_str(local.as_deref().unwrap_or("data:,"));
        safe.push_str("\")");
        offset = span.end;
    }
    safe.push_str(&css[offset..]);
    Some(safe)
}

fn link(
    base: &Url,
    raw: &str,
    pages: &HashMap<Url, String>,
    assets: &HashMap<Url, String>,
) -> Option<String> {
    let raw = raw.trim();
    if raw.starts_with('#') {
        return Some(raw.to_owned());
    }
    let mut url = base.join(raw).ok()?;
    let fragment = url.fragment().map(str::to_owned);
    url.set_fragment(None);
    let local = pages.get(&url).or_else(|| assets.get(&url))?;
    let mut target = local
        .split('/')
        .map(|part| {
            url::form_urlencoded::byte_serialize(part.as_bytes())
                .collect::<String>()
                .replace('+', "%20")
        })
        .collect::<Vec<_>>()
        .join("/");
    if let Some(fragment) = fragment {
        target.push('#');
        target.push_str(&fragment);
    }
    Some(target)
}

pub(crate) fn render(
    page: &CrawledPage,
    pages: &HashMap<Url, String>,
    assets: &HashMap<Url, String>,
    root: &Path,
) -> Option<String> {
    let raw = String::from_utf8_lossy(page.snapshot.as_ref()?);
    let doc = Document::from(raw.as_ref());
    let base = document_base(&doc, &page.url);
    let mut styles = String::new();
    for node in doc
        .select("style, link[rel~=stylesheet][href]")
        .nodes()
        .iter()
        .take(32)
    {
        let css = if let Some(raw) = node.attr("href") {
            base.join(&raw).ok().and_then(|mut url| {
                url.set_fragment(None);
                let file = root.join(assets.get(&url)?);
                Some((
                    String::from_utf8(read_bounded(&file, 256 * 1024).ok()?).ok()?,
                    url,
                ))
            })
        } else {
            Some((node.text().to_string(), base.clone()))
        };
        if let Some(css) = css.and_then(|(css, source)| inline_style(&css, &source, assets)) {
            styles.push_str("<style>");
            styles.push_str(&css);
            styles.push_str("</style>");
        }
    }
    let strip = "script, iframe, frame, object, embed, svg, math, template, link, meta, base, style, input, select, textarea, button, noscript, noembed, noframes, plaintext, xmp";
    for node in doc.select(strip).nodes() {
        node.remove_from_parent();
    }
    let no_pages = HashMap::new();
    for node in doc.select("body *").nodes() {
        let tag = node.node_name().unwrap_or_default();
        if tag.as_ref() == "form" {
            node.rename("div");
        }
        let attrs = node.attrs();
        node.remove_all_attrs();
        for attr in attrs {
            if attr.name.prefix.is_some() {
                continue;
            }
            let name = attr.name.local.as_ref();
            let value = attr.value.as_ref();
            match (tag.as_ref(), name) {
                ("a", "href") => {
                    if let Some(target) = link(&base, value, pages, assets) {
                        node.set_attr("href", &target);
                    }
                }
                ("img" | "video" | "audio" | "source" | "track", "src") | ("video", "poster") => {
                    if let Some(target) = link(&base, value, &no_pages, assets) {
                        node.set_attr(name, &target);
                    }
                }
                (_, "style") => {
                    if let Some(css) = inline_style(value, &base, assets) {
                        node.set_attr(name, &css);
                    }
                }
                (
                    _,
                    "id" | "class" | "title" | "lang" | "dir" | "role" | "alt" | "width" | "height"
                    | "colspan" | "rowspan" | "open" | "hidden" | "controls" | "kind" | "srclang"
                    | "label",
                ) => node.set_attr(name, value),
                (_, attr) if attr.starts_with("aria-") => node.set_attr(name, value),
                _ => (),
            }
        }
    }
    let selection = doc.select("body");
    let node = selection.nodes().first()?;
    let class = escape(&node.attr("class").unwrap_or_default());
    let id = escape(&node.attr("id").unwrap_or_default());
    let body = node.inner_html();
    let mut files = String::new();
    for asset in &page.assets {
        if let Some(target) = link(&base, asset.as_str(), &no_pages, assets) {
            let label = asset
                .path_segments()
                .and_then(|mut p| p.next_back())
                .filter(|p| !p.is_empty())
                .unwrap_or("Asset");
            files.push_str(&format!(
                "<li><a href=\"{}\">{}</a></li>",
                escape(&target),
                escape(label)
            ));
        }
    }
    let files = if files.is_empty() {
        files
    } else {
        format!("<section><h2>Saved files</h2><ul>{files}</ul></section>")
    };
    Some(format!(
        "{styles}<body class=\"{class}\" id=\"{id}\"><nav><a href='index.html'>Index</a></nav>{body}{files}</body>"
    ))
}

pub(crate) fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
