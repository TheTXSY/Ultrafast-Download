use crate::{
    Asset, AssetKind, Discovery, LinkResolution, bilibili,
    net::{
        Http, Traffic, bounded_body, checked, decoded_body, scoped_client, send, source_label,
        validate_url,
    },
    safe_filename,
};
use anyhow::{Context, Result, bail, ensure};
use dom_query::Document;
use reqwest::{Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};
use tokio::task::JoinSet;
use url::Url;

mod adapters;
pub(crate) mod extensions;
mod external;
mod extras;
mod formats;
use formats::mime_kind;
pub(crate) use formats::{
    direct_extension, is_caption, is_visual_style, path_kind, suggested_extension,
};
mod grouping;
mod metadata;
mod names;
mod players;
mod repository;
pub(crate) use repository::file_url as repository_file;
mod structured;

const PAGE_LIMIT: usize = 2 * 1024 * 1024;
const ASSETS_LIMIT: usize = 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct CrawlOptions {
    pub depth: usize,
    pub pages: usize,
    pub concurrency: usize,
    pub allow_private: bool,
}

impl Default for CrawlOptions {
    fn default() -> Self {
        Self {
            depth: 2,
            pages: 24,
            concurrency: 4,
            allow_private: false,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CrawlResult {
    pub pages: Vec<CrawledPage>,
    pub assets: Vec<Asset>,
    pub skipped: usize,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CrawledPage {
    pub url: Url,
    pub title: String,
    pub text: String,
    pub links: Vec<Url>,
    pub assets: Vec<Url>,
    #[serde(skip)]
    pub(crate) snapshot: Option<Vec<u8>>,
}

#[cfg(test)]
pub(crate) async fn discover(
    http: &Http,
    url: &Url,
    allow_private: bool,
) -> Result<LinkResolution> {
    discover_with_rules(http, url, allow_private, vec![]).await
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SiteRule {
    pub host: String,
    pub attribute: String,
    pub kind: AssetKind,
}

pub(crate) async fn discover_with_rules(
    http: &Http,
    url: &Url,
    allow_private: bool,
    rules: Vec<SiteRule>,
) -> Result<LinkResolution> {
    if matches!(
        url.scheme(),
        "magnet" | "ipfs" | "file" | "ftp" | "ftps" | "sftp" | "webdav" | "webdavs"
    ) {
        return Ok(LinkResolution::File(asset(url.clone(), None)));
    }
    validate_url(url, allow_private)?;
    let rules: Arc<[SiteRule]> = rules.into();
    let fallback = official_page_handoff(url);
    if let Some(page) = adapters::resolve(http, url, &rules).await {
        return Ok(LinkResolution::Page(page));
    }
    if let Some(result) = platform(http, url).await? {
        return Ok(LinkResolution::Page(result));
    }
    let cancel = tokio_util::sync::CancellationToken::new();
    let result = crate::net::retry_read(&cancel, || async {
        let admission = http.admit(url, Traffic::Interactive).await?;
        let request = http
            .client(url, allow_private)?
            .get(url.clone())
            .header(header::ACCEPT_ENCODING, crate::net::DOCUMENT_ENCODINGS);
        let response = send(request).await?;
        admission.observe(&response);
        Ok((checked(response)?, admission))
    })
    .await;
    let (response, admission) = match result {
        Ok(response) => response,
        Err(error) => return fallback.map(LinkResolution::Page).ok_or(error),
    };
    let effective_url = response.url().clone();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let disposition = disposition_header(response.headers());
    let attachment = disposition
        .split(';')
        .next()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("attachment"));
    if !attachment && matches!(content_type.as_str(), "text/html" | "application/xhtml+xml") {
        let service = official_only(&effective_url);
        if service == Some("哔哩哔哩")
            && effective_url != *url
            && let Some(result) = bilibili_video(http, &effective_url).await
        {
            return Ok(LinkResolution::Page(result));
        }
        if let Some(service) = service
            && service != "哔哩哔哩"
        {
            if let Some(page) = platform(http, &effective_url).await? {
                return Ok(LinkResolution::Page(page));
            }
            return Ok(LinkResolution::Page(official_handoff(service)));
        }
        let ((page, mut assets, embedded), scripts) = match read_entry_page(
            response,
            effective_url,
            service.is_none(),
            rules.clone(),
        )
        .await
        {
            Ok(page) => page,
            Err(error) => return fallback.map(LinkResolution::Page).ok_or(error),
        };
        drop(admission);
        if service.is_none() {
            related_media(
                http,
                &page.url,
                embedded,
                allow_private,
                &mut assets,
                &rules,
            )
            .await;
            if let Some(scripts) = scripts.filter(|s| s.needed(&assets)) {
                let found = scripts.resolve(http, allow_private).await;
                if !found.is_empty() {
                    let mut seen: HashSet<_> = assets.iter().map(|a| a.url.clone()).collect();
                    for item in found {
                        merge_asset(&mut assets, &mut seen, item);
                    }
                    assets.sort_by_key(|a| !primary_media(a));
                    assets.truncate(ASSETS_LIMIT);
                }
            }
        }
        let note = if service == Some("哔哩哔哩") && !assets.iter().any(is_media) {
            Some(BILIBILI_PLAYBACK_NOTE.into())
        } else {
            assets.is_empty().then(|| {
                "这个网页暂时没有找到素材。若素材在打开页面后才加载，可用浏览器扩展重新识别。"
                    .into()
            })
        };
        return Ok(LinkResolution::Page(Discovery {
            title: page.title,
            assets,
            note,
        }));
    }
    if !attachment && let Some(page) = fallback {
        return Ok(LinkResolution::Page(page));
    }
    let name = names::attachment_name(disposition);
    let mut asset = asset(effective_url, name.as_deref());
    if crate::net::identity_encoded(response.headers()) {
        asset.bytes = response.content_length();
    }
    if let Some(kind) = mime_kind(&content_type)
        && (asset.kind == AssetKind::File || kind != AssetKind::File)
    {
        asset.kind = kind;
    }
    if std::path::Path::new(&asset.title).extension().is_none()
        && let Some(extension) = formats::mime_extension(&content_type)
    {
        asset.title = format!(
            "{}.{}",
            asset.title.chars().take(145).collect::<String>(),
            extension
        );
    }
    formats::classify_file(&mut asset);
    if !attachment
        && (matches!(
            content_type.as_str(),
            "application/rss+xml"
                | "application/atom+xml"
                | "application/xml"
                | "text/xml"
                | "application/feed+json"
                | "application/json+oembed"
                | "application/oembed+json"
                | "application/json"
        ) || effective_feed_path(&asset.url))
    {
        let url = asset.url.clone();
        let sites = rules.clone();
        if response
            .content_length()
            .is_none_or(|n| n <= PAGE_LIMIT as u64)
            && let Ok(body) = decoded_body(response, PAGE_LIMIT).await
            && let Some((page, mut assets, embedded)) =
                tokio::task::spawn_blocking(move || parse_syndication(url, &body, &sites)).await?
        {
            if official_only(&page.url).is_none() {
                drop(admission);
                related_media(
                    http,
                    &page.url,
                    embedded,
                    allow_private,
                    &mut assets,
                    &rules,
                )
                .await;
            }
            return Ok(LinkResolution::Page(Discovery {
                title: page.title,
                assets,
                note: None,
            }));
        }
    }
    // A query-free download URL may redirect to a short-lived signed CDN
    // object. Reopen the original entry point for later downloads and previews.
    // Keep the effective URL for manifests whose relative paths depend on it.
    if url.query().is_none()
        && asset.url.query().is_some()
        && asset.kind != AssetKind::Playlist
        && (attachment || direct_extension(url.path()))
    {
        asset.url = url.clone();
    }
    Ok(LinkResolution::File(asset))
}

fn disposition_header(headers: &header::HeaderMap) -> &str {
    headers
        .get(header::CONTENT_DISPOSITION)
        .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
        .unwrap_or("")
}

pub(crate) fn inline_html(headers: &header::HeaderMap) -> bool {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or("")
        .trim();
    (content_type.eq_ignore_ascii_case("text/html")
        || content_type.eq_ignore_ascii_case("application/xhtml+xml"))
        && !disposition_header(headers)
            .split(';')
            .next()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("attachment"))
}

fn effective_feed_path(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    path.ends_with(".rss") || path.ends_with(".atom") || path.ends_with("/feed.json")
}

pub(crate) async fn crawl(
    http: &Http,
    root: &Url,
    options: CrawlOptions,
    sites: Vec<SiteRule>,
) -> Result<CrawlResult> {
    Ok(crawl_pages(http, root, options, false, sites.into())
        .await?
        .0)
}

pub(crate) async fn crawl_with_snapshots(
    http: &Http,
    root: &Url,
    options: CrawlOptions,
    sites: Vec<SiteRule>,
) -> Result<(CrawlResult, crate::net::UrlScope)> {
    crawl_pages(http, root, options, true, sites.into()).await
}

pub(crate) async fn rendered_snapshot(
    http: &Http,
    url: Url,
    raw: Vec<u8>,
    allow_private: bool,
    sites: Vec<SiteRule>,
) -> Result<(CrawlResult, crate::net::UrlScope)> {
    validate_url(&url, allow_private)?;
    ensure!(
        !raw.is_empty() && raw.len() <= PAGE_LIMIT,
        "invalid rendered HTML size"
    );
    let rules = robots(http, &url, allow_private).await?;
    ensure!(rules.allows(&url), "robots.txt disallows this page");
    let origin = url.origin();
    let (page, mut assets, _) = tokio::task::spawn_blocking(move || {
        let doc = Document::from(String::from_utf8_lossy(&raw).as_ref());
        for node in doc
            .select("script, iframe, object, embed, template, input, textarea, select, base")
            .nodes()
        {
            node.remove_from_parent();
        }
        for node in doc.select("[data-setup], [data-jwplayer]").nodes() {
            node.remove_attr("data-setup");
            node.remove_attr("data-jwplayer");
        }
        parse_snapshot(url, doc.html().as_bytes().to_vec(), &sites)
    })
    .await?;
    let mut seen = HashSet::new();
    assets.retain(|item| seen.insert(item.url.clone()));
    assets.truncate(ASSETS_LIMIT);
    let mut cdns = HashMap::new();
    let mut external = HashSet::new();
    for asset in &assets {
        let host = asset.url.origin();
        if host == origin || validate_url(&asset.url, false).is_err() {
            continue;
        }
        if !cdns.contains_key(&host) && cdns.len() < 8 {
            let result =
                tokio::time::timeout(Duration::from_secs(3), robots(http, &asset.url, false)).await;
            cdns.insert(host.clone(), result.ok().and_then(Result::ok));
        }
        if cdns
            .get(&host)
            .and_then(Option::as_ref)
            .is_some_and(|rules| rules.allows(&asset.url))
        {
            external.insert(asset.url.clone());
        }
    }
    let scope: crate::net::UrlScope = Arc::new(move |url| {
        (url.origin() == origin && rules.allows(url)) || external.contains(url)
    });
    assets.retain(|item| scope(&item.url) && validate_url(&item.url, allow_private).is_ok());
    Ok((
        CrawlResult {
            pages: vec![page],
            assets,
            skipped: 0,
        },
        scope,
    ))
}

fn parse_snapshot(url: Url, raw: Vec<u8>, sites: &[SiteRule]) -> ParsedPage {
    let (mut page, mut assets, embedded) = parse_html(url, &raw, false, None, sites);
    let doc = Document::from(String::from_utf8_lossy(&raw).as_ref());
    let base = document_base(&doc, &page.url);
    let styles = doc.select("link[rel~=stylesheet][href]");
    let locations = styles
        .nodes()
        .iter()
        .take(32)
        .filter_map(|node| node.attr("href").and_then(|value| page_link(&base, &value)));
    for url in locations {
        if assets.iter().any(|a| a.url == url) {
            continue;
        }
        page.assets.push(url.clone());
        assets.push(asset(url, None));
    }
    page.snapshot = Some(raw);
    (page, assets, embedded)
}

async fn crawl_pages(
    http: &Http,
    root: &Url,
    options: CrawlOptions,
    snapshots: bool,
    sites: std::sync::Arc<[SiteRule]>,
) -> Result<(CrawlResult, crate::net::UrlScope)> {
    validate_url(root, options.allow_private)?;
    ensure!(
        options.pages > 0
            && options.pages <= 2048
            && options.depth <= 10
            && (1..=32).contains(&options.concurrency),
        "crawl bounds: 1–2048 pages, depth ≤10, 1–32 queued requests"
    );
    if official_only(root).is_some() {
        bail!("this service requires a permitted download or export entry");
    }
    let origin = root.origin();
    let rules = Arc::new(robots(http, root, options.allow_private).await?);
    ensure!(rules.allows(root), "robots.txt disallows the initial page");
    let permitted = rules.clone();
    let redirect_origin = origin.clone();
    let scope: crate::net::UrlScope =
        Arc::new(move |url| url.origin() == redirect_origin && permitted.allows(url));
    let redirect_scope = scope.clone();
    let client = scoped_client(options.allow_private, move |url| redirect_scope(url))?;

    let first = without_fragment(root.clone());
    let mut scheduled = HashSet::from([first.clone()]);
    let mut queue = VecDeque::from([(first, 0_usize)]);
    let mut visited = HashSet::new();
    let mut final_pages = HashSet::new();
    let mut collected = HashSet::new();
    let mut result = CrawlResult {
        pages: Vec::new(),
        assets: Vec::new(),
        skipped: 0,
    };
    let mut batch = JoinSet::new();
    let mut wave_depth = 0;
    let mut snapshot_bytes = 0usize;
    let mut result_link_bytes = 0usize;
    let asset_limit = options.pages.saturating_mul(16).clamp(512, 4096);
    let mut next_request = tokio::time::Instant::now();
    loop {
        while batch.len() < options.concurrency && visited.len() < options.pages {
            if queue.front().is_some_and(|(_, depth)| *depth > wave_depth) {
                break;
            }
            let Some((url, depth)) = queue.pop_front() else {
                break;
            };
            if !rules.allows(&url) || !visited.insert(url.clone()) {
                continue;
            }
            let client = client.clone();
            let origin = origin.clone();
            let http = http.clone();
            let sites = sites.clone();
            let start = next_request.max(tokio::time::Instant::now());
            next_request = start + Duration::from_millis(150);
            batch.spawn(async move {
                tokio::time::sleep_until(start).await;
                validate_url(&url, options.allow_private)?;
                let permit = http.admit(&url, Traffic::Bulk).await?;
                let response = send(
                    client
                        .get(url)
                        .header(header::ACCEPT_ENCODING, crate::net::DOCUMENT_ENCODINGS),
                )
                .await?;
                let final_url = response.url().clone();
                permit.observe(&response);
                if response.status() == StatusCode::TOO_MANY_REQUESTS {
                    bail!("the site asked UFD to slow down (HTTP 429)");
                }
                let response = checked(response)?;
                ensure!(
                    final_url.origin() == origin,
                    "page redirects outside the selected site"
                );
                let (mut page, assets, embedded) = if snapshots
                    && response
                        .headers()
                        .get(header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(html_type)
                {
                    let raw = names::html_body(response, PAGE_LIMIT).await?;
                    tokio::task::spawn_blocking(move || parse_snapshot(final_url, raw, &sites))
                        .await?
                } else {
                    read_document(response, final_url, sites).await?
                };
                page.links.extend(embedded);
                Ok::<_, anyhow::Error>((depth, page, assets))
            });
        }
        if let Some(item) = batch.join_next().await {
            let item = item?;
            let (depth, mut page, assets) = match item {
                Ok(value) => value,
                Err(error) if error.to_string().contains("HTTP 429") => return Err(error),
                Err(error) if result.pages.is_empty() && visited.len() == 1 => return Err(error),
                Err(_) => {
                    result.skipped += 1;
                    continue;
                }
            };
            if !rules.allows(&page.url) || !final_pages.insert(page.url.clone()) {
                result.skipped += 1;
                continue;
            }
            if depth < options.depth {
                for link in &page.links {
                    if queue.len() < options.pages * 2
                        && link.origin() == origin
                        && rules.allows(link)
                        && scheduled.insert(link.clone())
                    {
                        queue.push_back((link.clone(), depth + 1));
                    }
                }
            }
            for asset in assets {
                if result.assets.len() < asset_limit
                    && validate_url(&asset.url, options.allow_private).is_ok()
                    && asset.url.origin() == origin
                    && rules.allows(&asset.url)
                    && collected.insert(asset.url.clone())
                {
                    result.assets.push(asset);
                }
            }
            let mut text_limit = page.text.len().min(24 * 1024);
            while !page.text.is_char_boundary(text_limit) {
                text_limit -= 1;
            }
            page.text.truncate(text_limit);
            for urls in [&mut page.links, &mut page.assets] {
                urls.retain(|url| {
                    let len = url.as_str().len();
                    if result_link_bytes + len > 24 * 1024 * 1024 {
                        return false;
                    }
                    result_link_bytes += len;
                    true
                });
            }
            if let Some(raw) = &page.snapshot {
                if snapshot_bytes + raw.len() > 48 * 1024 * 1024 {
                    page.snapshot = None;
                } else {
                    snapshot_bytes += raw.len();
                }
            }
            result.pages.push(page);
        } else {
            if visited.len() < options.pages
                && let Some((_, depth)) = queue.front()
            {
                wave_depth = *depth;
                continue;
            }
            break;
        }
    }
    Ok((result, scope))
}

pub(crate) fn primary_media(a: &Asset) -> bool {
    is_media(a)
        && !a
            .context
            .as_ref()
            .is_some_and(|ctx| ctx.role == crate::AssetRole::Related)
}

pub(crate) fn is_media(a: &Asset) -> bool {
    matches!(
        a.kind,
        AssetKind::Audio | AssetKind::Video | AssetKind::Playlist
    )
}

// A generic <a download> may precede an extensionless player source.
// Preserve order and upgrade that row when better type information arrives.
fn merge_asset(assets: &mut Vec<Asset>, seen: &mut HashSet<Url>, item: Asset) {
    if seen.insert(item.url.clone()) {
        assets.push(item);
    } else if let Some(old) = assets.iter_mut().find(|old| {
        old.url == item.url && !is_media(old) && (is_media(&item) || old.context.is_none())
    }) {
        *old = item;
    }
}

async fn related_media(
    http: &Http,
    root: &Url,
    mut targets: Vec<Url>,
    allow_private: bool,
    assets: &mut Vec<Asset>,
    rules: &Arc<[SiteRule]>,
) {
    if targets.is_empty() {
        return;
    }
    // The entire frame tree shares two same-origin fallback script requests.
    // Resolve them only after page permits have been dropped.
    let mut fallbacks = Vec::new();
    let mut script_budget = 2usize;
    let mut player_offset = 0u16;
    let mut visited = HashSet::from([root.clone()]);
    let mut seen: HashSet<_> = assets.iter().map(|a| a.url.clone()).collect();
    for _ in 0..2 {
        let mut probes = JoinSet::new();
        for (order, url) in targets
            .drain(..)
            .filter(|u| official_only(u).is_none() && visited.insert(u.clone()))
            .take(3)
            .enumerate()
        {
            let origin = url.origin();
            let local = allow_private && origin == root.origin();
            let http = http.clone();
            let sites = rules.clone();
            probes.spawn(async move {
                let fetch = async {
                    validate_url(&url, local)?;
                    let permit = http.admit(&url, Traffic::Interactive).await?;
                    let client = scoped_client(local, move |u| {
                        u.origin() == origin && official_only(u).is_none()
                    })?;
                    let response = send(
                        client
                            .get(url)
                            .header(header::ACCEPT_ENCODING, crate::net::DOCUMENT_ENCODINGS),
                    )
                    .await?;
                    permit.observe(&response);
                    let response = checked(response)?;
                    let final_url = response.url().clone();
                    read_embedded(response, final_url, sites).await
                };
                (
                    order,
                    tokio::time::timeout(Duration::from_secs(4), fetch).await,
                )
            });
        }
        let mut results = Vec::new();
        while let Some(done) = probes.join_next().await {
            if let Ok((order, Ok(Ok(doc)))) = done {
                results.push((order, doc));
            }
        }
        results.sort_by_key(|(order, _)| *order);
        for (_, ((page, found, links), scripts)) in results {
            if script_budget > 0
                && let Some(mut scripts) = scripts.filter(|s| s.needed(&found))
            {
                script_budget -= scripts.limit(script_budget);
                fallbacks.push((scripts, allow_private && page.url.origin() == root.origin()));
            }
            visited.insert(page.url.clone());
            targets.extend(links.into_iter().filter(|link| {
                page.url.origin() == root.origin() || link.origin() == page.url.origin()
            }));
            // Each subdocument numbers players from one. Keep attachments scoped
            // to their own frame even when two frames both contain player one.
            player_offset += 256;
            for mut a in found.into_iter().filter(|a| {
                is_media(a)
                    || is_caption(&a.url)
                    || a.context.as_ref().is_some_and(|c| {
                        c.role == crate::AssetRole::Subtitles
                            || (c.role == crate::AssetRole::Cover && c.player.is_some())
                    })
            }) {
                if let Some(context) = &mut a.context
                    && let Some(player) = &mut context.player
                {
                    *player += player_offset;
                }
                merge_asset(assets, &mut seen, a);
            }
        }
        if targets.is_empty() {
            break;
        }
    }
    let mut pending = JoinSet::new();
    for (order, (scripts, local)) in fallbacks.into_iter().enumerate() {
        let http = http.clone();
        pending.spawn(async move { (order, scripts.resolve(&http, local).await) });
    }
    let mut results = Vec::new();
    while let Some(result) = pending.join_next().await {
        if let Ok(group) = result {
            results.push(group);
        }
    }
    results.sort_by_key(|(order, _)| *order);
    for (_, group) in results {
        for a in group.into_iter().filter(is_media) {
            merge_asset(assets, &mut seen, a);
        }
    }
    assets.sort_by_key(|a| !is_media(a));
    assets.truncate(ASSETS_LIMIT);
}

type ParsedPage = (CrawledPage, Vec<Asset>, Vec<Url>);

fn html_type(value: &str) -> bool {
    value.split(';').next().is_some_and(|value| {
        let mime = value.trim();
        mime.eq_ignore_ascii_case("text/html") || mime.eq_ignore_ascii_case("application/xhtml+xml")
    })
}

fn parse_syndication(url: Url, bytes: &[u8], sites: &[SiteRule]) -> Option<ParsedPage> {
    if bytes.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'{')
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes)
        && (v["version"].as_str() == Some("1.0") || v["version"].as_f64() == Some(1.0))
        && !v.as_object().is_some_and(structured::blocked)
    {
        let (mut page, mut assets, links) = match v["type"].as_str()? {
            "photo" => parse_html(url, b"", true, None, sites),
            "video" | "rich" => {
                let html = v["html"].as_str().filter(|s| s.len() <= 128 * 1024)?;
                parse_html(url, html.as_bytes(), true, None, sites)
            }
            _ => return None,
        };
        let mut known = page.assets.iter().cloned().collect();
        if v["type"] == "photo" {
            let raw = v["url"].as_str()?;
            record_asset(
                &page.url,
                &mut assets,
                &mut known,
                raw,
                None,
                Some(AssetKind::Image),
            );
            if assets.is_empty() {
                return None;
            }
        }
        if let Some(thumb) = v["thumbnail_url"].as_str() {
            record_asset(
                &page.url,
                &mut assets,
                &mut known,
                thumb,
                None,
                Some(AssetKind::Image),
            );
        }
        page.assets = assets.iter().map(|a| a.url.clone()).collect();
        if let Some(title) = v["title"].as_str().filter(|s| !s.trim().is_empty()) {
            page.title = title.chars().take(180).collect();
        }
        return Some((page, assets, links));
    }
    let feed = structured::feed(&url, bytes)?;
    let page = CrawledPage {
        url,
        title: feed.title,
        text: String::new(),
        links: Vec::new(),
        assets: feed.assets.iter().map(|a| a.url.clone()).collect(),
        snapshot: None,
    };
    Some((page, feed.assets, Vec::new()))
}

// A declared frame may respond with media directly. Use its headers only,
// and never treat a non-media attachment as an executable player document.
async fn read_embedded(
    response: Response,
    url: Url,
    sites: Arc<[SiteRule]>,
) -> Result<(ParsedPage, Option<external::PlayerScripts>)> {
    ensure!(
        page_link(&url, url.as_str()).is_some(),
        "invalid embedded redirect"
    );
    if inline_html(response.headers()) {
        return read_entry_page(response, url, true, sites).await;
    }
    let mime = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if let Some(kind @ (AssetKind::Video | AssetKind::Audio | AssetKind::Playlist)) =
        mime_kind(mime)
    {
        let name = structured::media_name(url.as_str(), Some(mime), None, None);
        let mut item = asset(url.clone(), name.as_deref());
        item.kind = kind;
        if crate::net::identity_encoded(response.headers()) {
            item.bytes = response.content_length();
        }
        let page = CrawledPage {
            url: url.clone(),
            title: item.title.clone(),
            text: String::new(),
            links: Vec::new(),
            assets: vec![url],
            snapshot: None,
        };
        return Ok(((page, vec![item], Vec::new()), None));
    }
    ensure!(!html_type(mime), "embedded HTML attachment");
    Ok((read_document(response, url, sites).await?, None))
}

async fn read_document(
    response: Response,
    url: Url,
    sites: std::sync::Arc<[SiteRule]>,
) -> Result<(CrawledPage, Vec<Asset>, Vec<Url>)> {
    let content = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if matches!(content.as_str(), "text/html" | "application/xhtml+xml") {
        let body = names::html_body(response, PAGE_LIMIT).await?;
        return Ok(tokio::task::spawn_blocking(move || {
            parse_html(url, &body, false, None, &sites)
        })
        .await?);
    }
    ensure!(
        content.ends_with("xml")
            || matches!(
                content.as_str(),
                "application/feed+json"
                    | "application/json"
                    | "application/json+oembed"
                    | "application/oembed+json"
            )
            || effective_feed_path(&url),
        "嵌入资源没有提供页面或订阅"
    );
    let bytes = decoded_body(response, PAGE_LIMIT).await?;
    tokio::task::spawn_blocking(move || {
        parse_syndication(url, &bytes, &sites).context("不是媒体订阅或嵌入文档")
    })
    .await?
}

#[cfg(test)]
fn parse_page(url: Url, raw: &[u8]) -> ParsedPage {
    parse_html(url, raw, false, None, &[])
}

async fn read_entry_page(
    response: Response,
    url: Url,
    scan_scripts: bool,
    rules: Arc<[SiteRule]>,
) -> Result<(ParsedPage, Option<external::PlayerScripts>)> {
    let body = names::html_body(response, PAGE_LIMIT).await?;
    Ok(tokio::task::spawn_blocking(move || {
        let mut scripts = scan_scripts.then(|| external::PlayerScripts::new(url.clone()));
        let page = parse_html(url, &body, false, scripts.as_mut(), &rules);
        (page, scripts)
    })
    .await?)
}

pub(crate) fn preview_rules(url: &Url, raw: &[u8], rules: &[SiteRule]) -> Discovery {
    let (page, assets, _) = parse_html(url.clone(), raw, false, None, rules);
    let (_, baseline, _) = parse_html(url.clone(), raw, false, None, &[]);
    let original: HashMap<_, _> = baseline.into_iter().map(|a| (a.url, a.kind)).collect();
    Discovery {
        title: page.title,
        assets: assets
            .into_iter()
            .filter(|a| original.get(&a.url) != Some(&a.kind))
            .collect(),
        note: Some(
            "Offline preview. Only added or reclassified assets are shown. No URLs were requested."
                .to_owned(),
        ),
    }
}

fn parse_html(
    url: Url,
    raw: &[u8],
    oembed: bool,
    external: Option<&mut external::PlayerScripts>,
    rules: &[SiteRule],
) -> ParsedPage {
    let html = String::from_utf8_lossy(raw);
    let doc = Document::from(html.as_ref());
    let title = doc
        .select("meta[property='og:title']")
        .nodes()
        .first()
        .and_then(|node| node.attr("content"))
        .map(|title| title.to_string())
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| doc.select("title").text().to_string());
    let title = title.trim().chars().take(180).collect::<String>();
    let title = if title.is_empty() {
        url.host_str().unwrap_or("Website").to_owned()
    } else {
        title
    };
    let mut assets: Vec<Asset> = Vec::new();
    let mut links = Vec::new();
    let mut known = HashSet::new();
    let base = document_base(&doc, &url);
    let mut push = |raw_url: &str, name, kind| {
        record_asset(&base, &mut assets, &mut known, raw_url, name, kind)
    };
    if let Some(cover) = doc
        .select("meta[property='og:image'], meta[property='og:image:secure_url']")
        .nodes()
        .iter()
        .find_map(|node| {
            let url = node.attr("content")?;
            page_link(&base, &url)
        })
    {
        let extension = cover
            .path()
            .rsplit('.')
            .next()
            .filter(|_| path_kind(cover.path()) == AssetKind::Image)
            .unwrap_or("jpg");
        let stem = title.chars().take(130).collect::<String>();
        push(
            cover.as_str(),
            Some(format!("{stem} - 封面.{extension}")),
            Some(AssetKind::Image),
        );
    }
    let mut fields = extensions::Fields::collect(&doc, &url, &base, rules, &mut push);
    for node in doc.select("a[href],area[href]").nodes().iter().take(3000) {
        let Some(href) = node.attr("href") else {
            continue;
        };
        if let Some(link) = page_link(&base, &href) {
            let mime = node.attr("type");
            let kind = mime.as_deref().and_then(mime_kind);
            let attachment = node.attr("rel").is_some_and(|rel| {
                rel.split_ascii_whitespace().any(|value| {
                    value.eq_ignore_ascii_case("attachment")
                        || value.eq_ignore_ascii_case("download")
                })
            });
            if attachment
                || node.attr("download").is_some()
                || kind.is_some()
                || direct_extension(link.path())
                || formats::query_filename(&link).is_some()
                || extras::download_link(node)
            {
                let name = node
                    .attr("download")
                    .filter(|value| !value.is_empty())
                    .map(|value| value.to_string());
                push(
                    &href,
                    name.or_else(|| structured::media_name(&href, mime.as_deref(), None, None)),
                    kind,
                );
            } else if links.len() < 1500 && link != url {
                links.push(link);
            }
        }
    }
    for node in doc
        .select("link[rel~=preload][href][as]")
        .nodes()
        .iter()
        .take(150)
    {
        let kind = match node.attr("as").as_deref() {
            Some("audio") => AssetKind::Audio,
            Some("video") => AssetKind::Video,
            Some("image") => AssetKind::Image,
            Some("font" | "document") => AssetKind::File,
            _ => continue,
        };
        if let Some(url) = node.attr("href") {
            push(
                &url,
                node.attr("type")
                    .and_then(|mime| structured::media_name(&url, Some(&mime), None, None)),
                node.attr("type")
                    .as_deref()
                    .and_then(mime_kind)
                    .or(Some(kind)),
            );
        }
    }
    for (selector, current) in [
        ("object[data]", "data"),
        ("embed[src]", "src"),
        ("iframe[src]", "src"),
        ("iframe[data-src]", "data-src"),
    ] {
        for node in doc.select(selector).nodes().iter().take(150) {
            if let Some(raw) = node.attr(current) {
                let mime = node.attr("type");
                let kind = mime.as_deref().and_then(mime_kind);
                if kind.is_some()
                    || page_link(&base, &raw).is_some_and(|u| direct_extension(u.path()))
                {
                    push(
                        &raw,
                        structured::media_name(&raw, mime.as_deref(), None, None),
                        kind,
                    );
                }
            }
        }
    }
    for node in doc.select("video[data-hls], video[data-dash], video[data-manifest], audio[data-hls], audio[data-dash], audio[data-manifest], video-js[data-hls], video-js[data-dash], video-js[data-manifest]")
        .nodes().iter().take(200)
    {
        for name in ["data-hls", "data-dash", "data-manifest"] {
            if let Some(url) = node.attr(name) {
                push(&url, None, Some(AssetKind::Playlist));
            }
        }
    }
    for (selectors, attribute, kind) in [
        (
            "video, video source, video-js, video-js source, amp-video, amp-video source, mux-player, mux-player source, media-player, media-player source",
            "src",
            Some(AssetKind::Video),
        ),
        (
            "audio, audio source, amp-audio, amp-audio source",
            "src",
            Some(AssetKind::Audio),
        ),
        ("img[src], img[data-src]", "src", Some(AssetKind::Image)),
        (
            "video[poster], video[data-poster], video-js[poster], video-js[data-poster], amp-video[poster], amp-video[data-poster], mux-player[poster], mux-player[data-poster], media-player[poster], media-player[data-poster]",
            "poster",
            Some(AssetKind::Image),
        ),
        (
            "track[src], track[data-src], track[data-lazy-src]",
            "src",
            Some(AssetKind::File),
        ),
    ] {
        for node in doc.select(selectors).nodes().iter().take(ASSETS_LIMIT) {
            if let Some(value) = node.attr(attribute) {
                let kind = node.attr("type").as_deref().and_then(mime_kind).or(kind);
                let name = node
                    .attr("type")
                    .and_then(|mime| structured::media_name(&value, Some(&mime), None, None));
                push(&value, name, kind);
            }
            let extras: &[&str] = match attribute {
                "poster" => &["data-poster"],
                "src" if node.node_name().as_deref() == Some("img") => &["data-src"],
                "src" => &["data-src", "data-lazy-src", "data-original"],
                _ => &[],
            };
            for key in extras {
                if let Some(value) = node.attr(key) {
                    push(
                        &value,
                        None,
                        node.attr("type").as_deref().and_then(mime_kind).or(kind),
                    );
                }
            }
        }
    }
    extras::extract(&doc, &base, &mut push);
    metadata::extract(&doc, &mut push);
    if official_only(&url).is_none() {
        players::scripts(&doc, &mut push);
    }
    let configs = [
        "data-setup",
        "data-jwplayer",
        "data-sources",
        "data-player-config",
        "data-plyr-config",
    ];
    let mut json_budget = PAGE_LIMIT;
    for node in doc
        .select("script[type], [data-setup], [data-jwplayer], [data-sources], [data-player-config], [data-plyr-config]")
        .nodes()
        .iter()
        .filter(|n| configs.iter().any(|key| n.attr(key).is_some()) ||
            n.attr("type").is_some_and(|t| t.to_ascii_lowercase().contains("json")))
        .take(48)
    {
        let ty = node.attr("type").unwrap_or_default();
        let mime = ty.split(';').next().unwrap_or_default().trim();
        let schema = mime.eq_ignore_ascii_case("application/ld+json");
        let script = node.node_name().as_deref() == Some("script")
            && (schema || mime.eq_ignore_ascii_case("application/json"));
        let inputs = configs.iter().filter_map(|key| node.attr(key).map(|text| (true, text)))
            .chain(script.then(|| (false, node.text())));
        let mut values = Vec::new();
        for (is_config, text) in inputs {
            if text.len() > json_budget || text.len() > 512 * 1024 { continue; }
            json_budget -= text.len();
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) {
                values.push((is_config, value));
            }
        }
        // Protections can be declared separately from the list of sources.
        if values.iter().any(|(_, value)| value.as_object().is_some_and(structured::blocked)) {
            continue;
        }
        for (is_config, value) in values {
            if is_config && (value.is_object() || value.is_array()) {
                let hint = match node.node_name().as_deref() {
                    Some("video" | "video-js" | "amp-video") => Some(AssetKind::Video),
                    Some("audio" | "amp-audio") => Some(AssetKind::Audio),
                    _ => None,
                };
                structured::player(&value, hint, &mut push);
            }
            structured::json(&value, !is_config && schema, &mut push);
            fields.json(&base, &value, &mut push);
        }
    }
    let mut text = String::new();
    for node in doc
        .select("h1, h2, h3, p, li, blockquote")
        .nodes()
        .iter()
        .take(450)
    {
        let part = node.text();
        let part = part.trim();
        if !part.is_empty() {
            text.push_str(&part.chars().take(800).collect::<String>());
            text.push_str("\n\n");
        }
    }
    let mut embedded = Vec::new();
    for node in doc
        .select("link[rel~=alternate][type][href], iframe[src], iframe[data-src]")
        .nodes()
        .iter()
        .take(100)
    {
        let declared_player = oembed
            || node.attr("allowfullscreen").is_some()
            || node.attr("allow").is_some_and(|s| {
                s.split(';')
                    .any(|v| v.split_whitespace().next() == Some("fullscreen"))
            });
        let raw = if node.attr("type").is_some_and(|t| {
            matches!(
                t.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "application/rss+xml"
                    | "application/atom+xml"
                    | "application/feed+json"
                    | "application/json+oembed"
                    | "application/oembed+json"
            )
        }) {
            node.attr("href")
        } else if let Some(src) = node.attr("data-src").or_else(|| node.attr("src"))
            && (declared_player
                || ["player", "embed", "audio", "video"]
                    .iter()
                    .any(|word| src.to_ascii_lowercase().contains(word)))
        {
            Some(src)
        } else {
            None
        };
        if let Some(next) = raw.and_then(|r| page_link(&base, &r))
            && !(node.node_name().as_deref() == Some("iframe")
                && direct_extension(next.path())
                && !effective_feed_path(&next)
                && !next.path().rsplit_once('.').is_some_and(|(_, ext)| {
                    ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("xml")
                }))
            && (next.origin() == url.origin()
                || (next.scheme() == "https"
                    && validate_url(&next, false).is_ok()
                    && (declared_player
                        || node
                            .attr("type")
                            .is_some_and(|t| t.to_ascii_lowercase().contains("oembed")))))
            && next != url
            && !embedded.contains(&next)
        {
            embedded.push(next);
            if embedded.len() == 3 {
                break;
            }
        }
    }
    if let Some(scripts) = external {
        scripts.collect(&doc, &base);
    }
    grouping::annotate(&doc, &base, &mut assets, rules, &url);
    let asset_urls = assets.iter().map(|asset| asset.url.clone()).collect();
    (
        CrawledPage {
            url,
            title,
            text,
            links,
            assets: asset_urls,
            snapshot: None,
        },
        assets,
        embedded,
    )
}

fn record_asset(
    base: &Url,
    assets: &mut Vec<Asset>,
    known: &mut HashSet<Url>,
    raw_url: &str,
    name: Option<String>,
    inferred: Option<AssetKind>,
) {
    if let Some(url) = page_link(base, raw_url)
        && official_page_handoff(&url).is_none()
    {
        if known.contains(&url) {
            if let Some(kind) = inferred
                && let Some(existing) = assets.iter_mut().find(|a| a.url == url)
                && (existing.kind == AssetKind::File
                    || kind == AssetKind::Playlist
                    || (kind == AssetKind::Audio && existing.kind == AssetKind::Video))
            {
                existing.kind = kind;
            }
            return;
        }
        let mut asset = asset(url, name.as_deref());
        if asset.kind == AssetKind::File
            || inferred == Some(AssetKind::Playlist)
            || (asset.kind == AssetKind::Video && inferred == Some(AssetKind::Audio))
        {
            asset.kind = inferred.unwrap_or(asset.kind);
        }
        if assets.len() == ASSETS_LIMIT {
            if matches!(
                asset.kind,
                AssetKind::Audio | AssetKind::Video | AssetKind::Playlist
            ) && let Some(i) = assets
                .iter()
                .rposition(|a: &Asset| matches!(a.kind, AssetKind::File | AssetKind::Image))
            {
                known.remove(&assets.swap_remove(i).url);
            } else {
                return;
            }
        }
        known.insert(asset.url.clone());
        assets.push(asset);
    }
}

pub(crate) fn document_base(doc: &Document, url: &Url) -> Url {
    doc.select("base[href]")
        .nodes()
        .first()
        .and_then(|node| node.attr("href"))
        .and_then(|href| page_link(url, &href))
        .unwrap_or_else(|| url.clone())
}

pub(crate) fn page_link(base: &Url, raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('#') || raw.len() > 8192 {
        return None;
    }
    let url = without_fragment(base.join(raw).ok()?);
    validate_url(&url, true).ok()?;
    if url.query().is_some() {
        let mut code = false;
        let mut state = false;
        for (key, _) in url.query_pairs() {
            match key.to_ascii_lowercase().as_str() {
                "access_token" | "id_token" | "refresh_token" | "oauth_verifier"
                | "samlresponse" | "password" | "authorization" => return None,
                "code" => code = true,
                "state" => state = true,
                _ => (),
            }
        }
        if code && state {
            return None;
        }
    }
    Some(url)
}

fn without_fragment(mut url: Url) -> Url {
    url.set_fragment(None);
    url
}

pub(crate) fn decoded_filename(value: &str) -> std::borrow::Cow<'_, str> {
    percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .unwrap_or(value.into())
}

pub(crate) fn asset(url: Url, name: Option<&str>) -> Asset {
    let tail = url
        .path_segments()
        .and_then(|mut parts| parts.next_back())
        .filter(|part| !part.is_empty())
        .map(decoded_filename);
    let hint = (name.is_none() && !tail.as_deref().is_some_and(direct_extension))
        .then(|| formats::query_filename(&url))
        .flatten();
    let title = safe_filename(
        name.or(hint.as_deref())
            .or(tail.as_deref())
            .unwrap_or_else(|| url.host_str().unwrap_or("download")),
    );
    let mut kind = path_kind(url.path());
    if kind == AssetKind::File {
        kind = path_kind(&title);
    }
    let mut found = Asset {
        title,
        url,
        kind,
        sha256: None,
        bytes: None,
        companion_audio: None,
        context: None,
    };
    formats::classify_file(&mut found);
    found
}

async fn platform(http: &Http, url: &Url) -> Result<Option<Discovery>> {
    if let Some(result) = bilibili_video(http, url).await {
        return Ok(Some(result));
    }
    let host = url.host_str().unwrap_or_default();
    let parts: Vec<_> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    if let Some(repository) = repository::discover(http, url, &parts).await? {
        return Ok(Some(repository));
    }
    if host == "drive.google.com"
        && let Some(id) = drive_file_id(url, &parts)
    {
        return Ok(Some(google_drive(http, &id).await?));
    }
    if let Some(service) = official_only(url)
        && service != "哔哩哔哩"
        && !direct_extension(url.path())
    {
        if service == "YouTube"
            && let Some(id) = youtube_video_id(url)
        {
            let (preview, streams) = tokio::join!(
                tokio::time::timeout(Duration::from_secs(6), youtube_preview(http, &id)),
                tokio::time::timeout(
                    Duration::from_secs(10),
                    crate::media_resolver::youtube_page(http, &id)
                )
            );
            let preview = preview.ok().and_then(Result::ok);
            if let Ok(Ok(mut streams)) = streams {
                if let Some(preview) = preview {
                    streams.assets.extend(preview.assets);
                }
                return Ok(Some(streams));
            }
            if let Some(preview) = preview {
                return Ok(Some(preview));
            }
        }
        return Ok(Some(official_handoff(service)));
    }
    Ok(None)
}

async fn bilibili_video(http: &Http, url: &Url) -> Option<Discovery> {
    let (key, id, page) = bilibili::video_id(url)?;
    tokio::time::timeout(
        Duration::from_secs(14),
        bilibili::resolve(http, key, id, page),
    )
    .await
    .ok()?
    .ok()
}

/// Recognizes a platform's playback or share page before opening a transfer.
pub fn official_page_handoff(url: &Url) -> Option<Discovery> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || direct_extension(url.path())
    {
        return None;
    }
    let service = official_only(url)?;
    let section = url.path().trim_start_matches('/').split('/').next()?;
    let is_page = match url.host_str()?.trim_end_matches('.') {
        "b23.tv" | "space.bilibili.com" | "youtu.be" => true,
        "player.bilibili.com" => section == "player.html",
        "bilibili.com" | "www.bilibili.com" | "m.bilibili.com" => matches!(
            section,
            "video" | "bangumi" | "audio" | "list" | "medialist" | "festival" | "opus" | "read"
        ),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            matches!(
                section,
                "watch" | "playlist" | "shorts" | "live" | "embed" | "clip"
            )
        }
        "pan.baidu.com" | "yun.baidu.com" | "pan.quark.cn" => {
            matches!(section, "s" | "share" | "wap" | "disk")
        }
        "alipan.com" | "www.alipan.com" | "aliyundrive.com" | "www.aliyundrive.com" => {
            matches!(section, "s" | "share" | "drive")
        }
        _ => false,
    };
    is_page.then(|| official_handoff(service))
}

const BILIBILI_PLAYBACK_NOTE: &str =
    "未找到可保存的原视频或音轨。可在已打开的网页用浏览器扩展再识别，或导入作者提供的文件。";
const YOUTUBE_PLAYBACK_NOTE: &str = "页面未提供可直接读取的媒体地址。可以启用扩展站点支持再查找，自己的投稿也可在 YouTube Studio 导出。";

fn official_handoff(service: &str) -> Discovery {
    Discovery {
        title: service.to_owned(),
        assets: Vec::new(),
        note: Some(
            match service {
                "哔哩哔哩" => BILIBILI_PLAYBACK_NOTE,
                "YouTube" => YOUTUBE_PLAYBACK_NOTE,
                _ => "这是分享页面。可以打开原网页查找下载或导出入口，再把文件链接粘贴到 UFD。",
            }
            .into(),
        ),
    }
}

fn youtube_video_id(url: &Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.');
    let mut parts = url.path_segments()?;
    let section = parts.next()?;
    let id = match (host, section) {
        ("youtu.be", id) => id.into(),
        ("youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com", "watch") => url
            .query_pairs()
            .find(|(key, _)| key == "v")?
            .1
            .into_owned(),
        ("youtube.com" | "www.youtube.com" | "m.youtube.com", "shorts" | "live" | "embed") => {
            parts.next()?.into()
        }
        _ => return None,
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)))
    .then_some(id)
}

#[derive(Deserialize)]
struct YoutubePreview {
    title: String,
    thumbnail_url: Url,
}

async fn youtube_preview(http: &Http, id: &str) -> Result<Discovery> {
    let mut url = Url::parse("https://www.youtube.com/oembed")?;
    url.query_pairs_mut()
        .append_pair("url", &format!("https://www.youtube.com/watch?v={id}"))
        .append_pair("format", "json");
    let response = checked(http.get(&url, false).await?)?;
    let data = decoded_body(response, 32 * 1024).await?;
    preview_discovery(serde_json::from_slice(&data)?)
}

fn preview_discovery(preview: YoutubePreview) -> Result<Discovery> {
    validate_url(&preview.thumbnail_url, false)?;
    ensure!(
        preview.thumbnail_url.scheme() == "https"
            && matches!(
                preview.thumbnail_url.host_str(),
                Some("i.ytimg.com" | "img.youtube.com")
            ),
        "unexpected YouTube preview host"
    );
    let title: String = preview.title.trim().chars().take(180).collect();
    let stem: String = title.chars().take(130).collect();
    let mut cover = asset(preview.thumbnail_url, Some(&format!("{stem} - 封面.jpg")));
    cover.kind = AssetKind::Image;
    Ok(Discovery {
        title,
        assets: vec![cover],
        note: Some(YOUTUBE_PLAYBACK_NOTE.into()),
    })
}

pub(crate) fn require_file_url(url: &Url) -> Result<()> {
    if let Some(page) = official_page_handoff(url) {
        bail!(
            "{}链接指向网页。请先识别链接，或提供授权文件直链。",
            page.title
        );
    }
    Ok(())
}

fn official_only(url: &Url) -> Option<&'static str> {
    let host = url.host_str()?.trim_end_matches('.');
    for (domains, name) in [
        (&["bilibili.com", "b23.tv"][..], "哔哩哔哩"),
        (&["youtube.com", "youtu.be"][..], "YouTube"),
        (&["pan.baidu.com", "yun.baidu.com"][..], "百度网盘"),
        (&["pan.quark.cn"][..], "夸克网盘"),
        (&["alipan.com", "aliyundrive.com"][..], "阿里云盘"),
    ] {
        if domains.iter().any(|domain| {
            host == *domain
                || host
                    .strip_suffix(domain)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        }) {
            return Some(name);
        }
    }
    None
}

fn drive_file_id(url: &Url, parts: &[&str]) -> Option<String> {
    let id = if parts.len() >= 3 && parts[0..2] == ["file", "d"] {
        parts[2].to_string()
    } else {
        url.query_pairs()
            .find(|(key, _)| key == "id")?
            .1
            .into_owned()
    };
    (!id.is_empty()
        && id.len() <= 180
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte)))
    .then_some(id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveFile {
    name: String,
    mime_type: String,
    capabilities: DriveCapabilities,
    sha256_checksum: Option<String>,
    size: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveCapabilities {
    can_download: bool,
}

async fn google_drive(http: &Http, id: &str) -> Result<Discovery> {
    let Some(token) = std::env::var_os("UFD_GOOGLE_DRIVE_TOKEN") else {
        return Ok(Discovery { title: "Google Drive".into(), assets: Vec::new(), note: Some("Google Drive requires an authorized UFD_GOOGLE_DRIVE_TOKEN or a permitted direct export URL.".into()) });
    };
    let token = token
        .into_string()
        .map_err(|_| anyhow::anyhow!("Google Drive token is not valid text"))?;
    let mut url = Url::parse(&format!("https://www.googleapis.com/drive/v3/files/{id}"))?;
    url.query_pairs_mut().append_pair(
        "fields",
        "name,mimeType,capabilities(canDownload),sha256Checksum,size",
    );
    let response = checked(
        send(
            http.client(&url, false)?
                .get(url.clone())
                .bearer_auth(token),
        )
        .await?,
    )?;
    let item: DriveFile = serde_json::from_slice(&bounded_body(response, PAGE_LIMIT).await?)?;
    ensure!(
        item.capabilities.can_download,
        "Google Drive does not allow this file to be downloaded"
    );
    url.set_query(None);
    let mut name = item.name;
    if item.mime_type.starts_with("application/vnd.google-apps.") {
        let (mime, ext) = match item.mime_type.as_str() {
            "application/vnd.google-apps.document" => ("application/pdf", "pdf"),
            "application/vnd.google-apps.presentation" => ("application/pdf", "pdf"),
            "application/vnd.google-apps.spreadsheet" => (
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                "xlsx",
            ),
            _ => bail!("there is no supported official export format for this Google resource"),
        };
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid Drive export URL"))?
            .push("export");
        url.query_pairs_mut().append_pair("mimeType", mime);
        name = format!("{name}.{ext}");
    } else {
        url.query_pairs_mut().append_pair("alt", "media");
    }
    let mut result = asset(url, Some(&name));
    result.sha256 = item.sha256_checksum;
    result.bytes = item.size.and_then(|value| value.parse().ok());
    Ok(Discovery {
        title: name,
        assets: vec![result],
        note: None,
    })
}

struct Robots {
    rules: Vec<(bool, String)>,
}

#[derive(Default)]
struct RobotGroup {
    agents: Vec<String>,
    rules: Vec<(bool, String)>,
}

async fn robots(http: &Http, root: &Url, allow_private: bool) -> Result<Robots> {
    let url = root.join("/robots.txt")?;
    let permit = http.admit(&url, Traffic::Interactive).await?;
    let origin = url.origin();
    let client = scoped_client(allow_private, move |target| target.origin() == origin)?;
    let response = send(client.get(url.clone()))
        .await
        .context("checking robots.txt")?;
    permit.observe(&response);
    if matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::GONE) {
        return Ok(Robots { rules: Vec::new() });
    }
    ensure!(
        response.status().is_success(),
        "cannot check robots.txt at {} (HTTP {})",
        source_label(&url),
        response.status().as_u16()
    );
    let body = bounded_body(response, 500 * 1024).await?;
    Ok(Robots::parse(&String::from_utf8_lossy(&body)))
}

impl Robots {
    fn parse(text: &str) -> Self {
        let mut groups = Vec::<RobotGroup>::new();
        let mut has_directives = false;
        for line in text.lines() {
            let Some((field, value)) = line.split('#').next().and_then(|line| line.split_once(':'))
            else {
                continue;
            };
            let field = field.trim().to_ascii_lowercase();
            let value = value.trim();
            if field == "user-agent" {
                if groups.is_empty() || has_directives {
                    groups.push(RobotGroup::default());
                }
                groups
                    .last_mut()
                    .unwrap()
                    .agents
                    .push(value.to_ascii_lowercase());
                has_directives = false;
            } else if matches!(field.as_str(), "allow" | "disallow")
                && let Some(group) = groups.last_mut()
            {
                has_directives = true;
                if value.starts_with('/') {
                    let pattern: String = value.chars().take(2048).collect();
                    group
                        .rules
                        .push((field == "allow", normalized_robots_path(&pattern)));
                }
            }
        }
        let explicit = groups
            .iter()
            .any(|group| group.agents.iter().any(|agent| agent == "ufd"));
        let rule_agent = if explicit { "ufd" } else { "*" };
        let rules = groups
            .into_iter()
            .filter(|group| group.agents.iter().any(|agent| agent == rule_agent))
            .flat_map(|group| group.rules)
            .collect();
        Self { rules }
    }

    fn allows(&self, url: &Url) -> bool {
        let path = url.query().map_or_else(
            || url.path().to_owned(),
            |query| format!("{}?{query}", url.path()),
        );
        let path = normalized_robots_path(&path);
        self.rules
            .iter()
            .filter(|(_, pattern)| matches_pattern(pattern, &path))
            .max_by_key(|(allow, pattern)| {
                (
                    pattern
                        .bytes()
                        .filter(|byte| *byte != b'*' && *byte != b'$')
                        .count(),
                    *allow,
                )
            })
            .is_none_or(|(allow, _)| *allow)
    }
}

fn normalized_robots_path(value: &str) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(value.len());
    let data = value.as_bytes();
    let mut index = 0;
    while index < data.len() {
        let byte = data[index];
        if byte == b'%'
            && let Some(escaped) = value.get(index + 1..index + 3)
            && let Ok(decoded) = u8::from_str_radix(escaped, 16)
        {
            if decoded.is_ascii_alphanumeric() || b"-._~".contains(&decoded) {
                output.push(decoded as char);
            } else {
                let _ = write!(output, "%{decoded:02X}");
            }
            index += 3;
        } else {
            if byte.is_ascii() {
                output.push(byte as char);
            } else {
                let _ = write!(output, "%{byte:02X}");
            }
            index += 1;
        }
    }
    output
}

fn matches_pattern(pattern: &str, path: &str) -> bool {
    let exact = pattern.ends_with('$');
    let pattern = pattern.strip_suffix('$').unwrap_or(pattern);
    if !pattern.contains('*') {
        return if exact {
            path == pattern
        } else {
            path.starts_with(pattern)
        };
    }
    let parts: Vec<_> = pattern.split('*').collect();
    let Some(mut remaining) = path.strip_prefix(parts[0]) else {
        return false;
    };
    for (index, part) in parts.iter().enumerate().skip(1) {
        if exact && index == parts.len() - 1 {
            return remaining.ends_with(part);
        }
        let Some((_, rest)) = remaining.split_once(part) else {
            return false;
        };
        remaining = rest;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_extensionless_attachments_and_player_manifests_are_typed() -> Result<()> {
        let (_, assets, _) = parse_page(
            Url::parse("https://example.org/presentation")?,
            br#"<a rel="nofollow Attachment" href="/export?id=12">Handout</a>
                <a type="application/pdf" href="/notes">Notes</a>
                <video data-hls="/streams/current"></video>
                <audio><source src="/streams/music" type="application/dash+xml"></audio>"#,
        );
        assert_eq!(assets.len(), 4);
        for (path, kind) in [
            ("/export", AssetKind::File),
            ("/notes", AssetKind::File),
            ("/streams/current", AssetKind::Playlist),
            ("/streams/music", AssetKind::Playlist),
        ] {
            assert!(
                assets
                    .iter()
                    .any(|item| item.url.path() == path && item.kind == kind)
            );
        }
        Ok(())
    }

    #[test]
    fn playback_page_exposes_cover_and_explicit_file_but_not_embedded_player() -> Result<()> {
        let url = Url::parse("https://www.bilibili.com/video/BV13YpH66ELf/")?;
        let (page, assets, _) = parse_page(
            url,
            br#"
            <title>Site fallback</title>
            <meta property="og:title" content="Class presentation">
            <meta property="og:image" content="//i0.hdslb.com/bfs/archive/cover.webp">
            <meta property="og:video:url" content="https://player.bilibili.com/player.html?bvid=BV13YpH66ELf">
            <a download="theme.mp3" href="https://example.org/creator-export">Download</a>
            <link rel="preload" as="video" href="https://example.org/intro">
            <object type="application/pdf" data="https://example.org/handout"></object>
        "#,
        );
        assert_eq!(page.title, "Class presentation");
        assert_eq!(assets.len(), 4);
        assert_eq!(assets[0].kind, AssetKind::Image);
        assert!(assets[0].title.ends_with("封面.webp"));
        assert_eq!(assets[1].kind, AssetKind::Audio);
        assert_eq!(assets[2].kind, AssetKind::Video);
        assert_eq!(assets[3].kind, AssetKind::File);
        Ok(())
    }

    #[test]
    fn structured_media_survives_full_image_gallery_and_ignores_player_urls() -> Result<()> {
        let mut html = (0..ASSETS_LIMIT)
            .map(|i| format!(r#"<img src="/{i}.jpg">"#))
            .collect::<String>();
        html.push_str(r#"<script type="application/ld+json">{"itemListElement":[{"item":{"@type":["Thing","AudioObject"],"contentUrl":"/song","embedUrl":"/not-an-asset"}}]}</script>
        <div data-setup='{"sources":[{"file":"film.mp4"},{"file":"private.mp4","drm":true}]}'></div>
        <iframe src="https://other.example/player"></iframe><iframe src="/embed/42"></iframe>"#);
        let (_, assets, embedded) =
            parse_page(Url::parse("https://example.org/school")?, html.as_bytes());
        assert_eq!(assets.len(), ASSETS_LIMIT);
        assert!(
            assets
                .iter()
                .any(|a| a.kind == AssetKind::Audio && a.url.path() == "/song")
        );
        assert!(
            assets
                .iter()
                .any(|a| a.kind == AssetKind::Video && a.url.path() == "/film.mp4")
        );
        assert!(
            !assets
                .iter()
                .any(|a| matches!(a.url.path(), "/not-an-asset" | "/private.mp4"))
        );
        assert_eq!(embedded, [Url::parse("https://example.org/embed/42")?]);
        Ok(())
    }

    #[test]
    fn lazy_sources_and_feed_discovery_preserve_media_types() -> Result<()> {
        let root = Url::parse("https://example.org/class/")?;
        let html = br#"<a download href="play">save</a>
            <video><source data-src="play" type="Application/Vnd.Apple.MpegURL; charset=UTF-8"></video>
            <audio src="theme.webm"></audio>
            <iframe src="about:blank" data-src="player/123" allowfullscreen></iframe>
            <link rel="alternate" type="application/feed+json" href="episodes.json">"#;
        let (_, assets, embeds) = parse_page(root.clone(), html);
        assert_eq!(
            assets
                .iter()
                .filter(|a| a.url.path() == "/class/play")
                .count(),
            1
        );
        assert!(
            assets
                .iter()
                .any(|a| a.url.path() == "/class/play" && a.kind == AssetKind::Playlist)
        );
        assert!(
            assets
                .iter()
                .any(|a| a.url.path() == "/class/theme.webm" && a.kind == AssetKind::Audio)
        );
        assert_eq!(
            embeds,
            vec![root.join("player/123")?, root.join("episodes.json")?]
        );
        let feed = br#"{"version":"https://jsonfeed.org/version/1.1","title":"Music","items":[
            {"title":"Theme","url":"ignored","attachments":[{"url":"media/12","mime_type":"audio/mp4","size_in_bytes":84},
            {"url":"media/12","mime_type":"audio/mp4"},{"url":"file:///ignore"}]}]}"#;
        let found = structured::feed(&root, feed).unwrap();
        assert_eq!(found.title, "Music");
        assert_eq!(found.assets.len(), 1);
        let a = &found.assets[0];
        assert_eq!(
            (&a.title, a.kind, a.bytes),
            (&"Theme.m4a".to_owned(), AssetKind::Audio, Some(84))
        );
        assert_eq!(a.url, root.join("media/12")?);
        assert!(structured::feed(&root, br#"{"items":[],"title":"Other JSON"}"#).is_none());
        Ok(())
    }

    #[test]
    fn feeds_offer_photos_podcast_transcripts_and_typed_atom_content() -> Result<()> {
        let base = Url::parse("https://school.example/feed")?;
        let photo=br#"{"version":"1.0","type":"photo","url":"/photo","thumbnail_url":"/thumb","title":"Art"}"#;
        let (page, pictures, _) = parse_syndication(base.clone(), photo, &[]).unwrap();
        assert_eq!(page.assets.len(), 2);
        assert_eq!(page.title, "Art");
        assert!(pictures.iter().all(|a| a.kind == AssetKind::Image));
        let rss=br#"<rss xmlns:podcast="https://podcastindex.org/namespace/1.0"><channel><item><enclosure url="/song.mp3"/><podcast:transcript url="subtitles" type="text/vtt" language="fr"/></item></channel></rss>"#;
        let feed = structured::feed(&base, rss).unwrap();
        assert_eq!(feed.assets.len(), 2);
        assert_eq!(
            feed.assets[1].context.as_ref().unwrap().role,
            crate::AssetRole::Subtitles
        );
        let atom=br#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><content type="audio/ogg" src="podcast"/><content type="text/html" src="article"/></entry></feed>"#;
        let feed = structured::feed(&base, atom).unwrap();
        assert_eq!(feed.assets.len(), 1);
        assert_eq!(feed.assets[0].kind, AssetKind::Audio);
        Ok(())
    }

    #[test]
    fn embedded_media_is_scoped_to_declared_public_players() -> Result<()> {
        let root = Url::parse("https://school.example/post")?;
        let html = br#"<iframe allow="fullscreen 'self'" src="https://cdn.example/42"></iframe>
            <iframe src="https://other.example/player"></iframe>
            <iframe allowfullscreen src="http://cdn.example/player"></iframe>
            <iframe allowfullscreen src="https://127.0.0.1/player"></iframe>"#;
        let (_, _, links) = parse_page(root.clone(), html);
        assert_eq!(links, [Url::parse("https://cdn.example/42")?]);
        let provider = br#"{"version":"1.0","type":"video","html":"<iframe src='https://cdn.example/widget'></iframe>"}"#;
        let (_, _, links) = parse_syndication(root, provider, &[]).unwrap();
        assert_eq!(links, [Url::parse("https://cdn.example/widget")?]);
        Ok(())
    }

    #[test]
    fn script_config_requires_static_values_and_honors_byte_budget() -> Result<()> {
        let root = Url::parse("https://school.example/page")?;
        let mut html = String::from(
            "<script>let old = '/old.mp4'; old = derive(); video.src = old; video.src = lookup();</script><script>",
        );
        html.push_str(&" ".repeat(200 * 1024));
        html.push_str("new Audio('/oversized.mp3');</script><video-js><source type='video/mp4' src='intro'></video-js><a type='audio/mpeg' href='song'>Music</a>");
        let (_, assets, _) = parse_page(root, html.as_bytes());
        assert_eq!(assets.len(), 2);
        assert!(
            assets
                .iter()
                .any(|a| a.title == "intro.mp4" && a.kind == AssetKind::Video)
        );
        assert!(
            assets
                .iter()
                .any(|a| a.title == "song.mp3" && a.kind == AssetKind::Audio)
        );
        Ok(())
    }

    #[test]
    fn youtube_previews_use_video_id_and_return_only_the_supplied_cover() -> Result<()> {
        for input in [
            "https://www.youtube.com/watch?v=jNQXAC9IVRw&t=15&tracking=one",
            "https://youtu.be/jNQXAC9IVRw?si=two",
            "https://www.youtube.com/shorts/jNQXAC9IVRw",
        ] {
            assert_eq!(
                youtube_video_id(&Url::parse(input)?).as_deref(),
                Some("jNQXAC9IVRw")
            );
        }
        assert!(
            youtube_video_id(&Url::parse(
                "https://youtube.com.example.org/watch?v=jNQXAC9IVRw"
            )?)
            .is_none()
        );
        let preview = preview_discovery(serde_json::from_str(
            r#"{
            "title": "Test video", "thumbnail_url": "https://i.ytimg.com/vi/jNQXAC9IVRw/hqdefault.jpg"
        }"#,
        )?)?;
        assert_eq!(preview.title, "Test video");
        assert_eq!(preview.assets.len(), 1);
        assert_eq!(preview.assets[0].kind, AssetKind::Image);
        assert!(
            preview_discovery(YoutubePreview {
                title: "Invalid host".into(),
                thumbnail_url: Url::parse("https://i.ytimg.com.example.org/file.jpg")?,
            })
            .is_err()
        );
        Ok(())
    }
}
