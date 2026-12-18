use crate::{AssetKind, Discovery, Store, discovery::asset};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinHandle,
};
use url::Url;

pub const BROWSER_PORT: u16 = 47321;

#[derive(Debug)]
pub enum BrowserImport {
    Link(String),
    Download(Url),
    Page {
        url: Url,
        discovery: Discovery,
    },
    VisualPage {
        url: Url,
        discovery: Discovery,
        visual: VisualPage,
    },
    Snapshot {
        url: Url,
        html: String,
    },
}

/// Starts an explicitly paired loopback import endpoint for this app session.
pub struct BrowserBridge {
    pub address: SocketAddr,
    pub token: String,
    task: JoinHandle<()>,
}

impl BrowserBridge {
    pub async fn start(store: &Store, port: u16, output: mpsc::Sender<String>) -> Result<Self> {
        Self::listen(store, port, move |import| match import {
            BrowserImport::Link(url) => {
                output.try_send(url).context("browser import queue is full")
            }
            BrowserImport::Download(_)
            | BrowserImport::Page { .. }
            | BrowserImport::VisualPage { .. }
            | BrowserImport::Snapshot { .. } => {
                anyhow::bail!("this receiver only accepts pasted links")
            }
        })
        .await
    }

    pub async fn start_with_assets(
        store: &Store,
        port: u16,
        output: mpsc::Sender<BrowserImport>,
    ) -> Result<Self> {
        Self::listen(store, port, move |import| {
            output
                .try_send(import)
                .context("browser import queue is full")
        })
        .await
    }

    async fn listen(
        store: &Store,
        port: u16,
        output: impl Fn(BrowserImport) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Self> {
        store.require_consent()?;
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .context("binding browser import port")?;
        let address = listener.local_addr()?;
        let token = uuid::Uuid::new_v4().simple().to_string();
        let server_token = token.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut connection, peer)) = listener.accept().await {
                if !peer.ip().is_loopback() {
                    continue;
                }
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    accept(&mut connection, address, &server_token, &output),
                )
                .await;
            }
        });
        Ok(Self {
            address,
            token,
            task,
        })
    }
}

impl Drop for BrowserBridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept(
    connection: &mut TcpStream,
    address: SocketAddr,
    token: &str,
    output: &impl Fn(BrowserImport) -> Result<()>,
) -> Result<()> {
    let result = read_import(connection, address, token)
        .await
        .and_then(output);
    let status = if result.is_ok() {
        "202 Accepted"
    } else {
        "400 Bad Request"
    };
    connection
        .write_all(
            format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    result
}

async fn read_import(
    stream: &mut TcpStream,
    address: SocketAddr,
    token: &str,
) -> Result<BrowserImport> {
    let mut data = Vec::new();
    let mut buffer = [0; 1024];
    let headers_end = loop {
        let count = stream.read(&mut buffer).await?;
        ensure!(count > 0, "empty import request");
        data.extend_from_slice(&buffer[..count]);
        ensure!(data.len() <= 20 * 1024, "import request too large");
        if let Some(end) = data.windows(4).position(|value| value == b"\r\n\r\n") {
            break end;
        }
    };
    let headers = std::str::from_utf8(&data[..headers_end])?;
    let mut lines = headers.split("\r\n");
    let route = match lines.next() {
        Some("POST /v1/import HTTP/1.1") => "import",
        Some("POST /v1/download HTTP/1.1") => "download",
        Some("POST /v1/page-assets HTTP/1.1") => "page-assets",
        Some("POST /v1/visual-page HTTP/1.1") => "visual-page",
        Some("POST /v1/snapshot HTTP/1.1") => "snapshot",
        _ => anyhow::bail!("unknown browser import route"),
    };
    let mut host = None;
    let mut content_length = None;
    let mut authorization = None;
    for line in lines {
        let (name, value) = line.split_once(':').context("invalid import header")?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "host" => ensure!(host.replace(value).is_none(), "duplicate Host"),
            "content-length" => ensure!(
                content_length.replace(value.parse::<usize>()?).is_none(),
                "duplicate length"
            ),
            "x-ufd-token" => ensure!(authorization.replace(value).is_none(), "duplicate token"),
            "transfer-encoding" => anyhow::bail!("chunked imports are unsupported"),
            "origin" => ensure!(
                value.starts_with("chrome-extension://") || value.starts_with("moz-extension://"),
                "only browser extensions can import links"
            ),
            _ => (),
        }
    }
    ensure!(
        host == Some(address.to_string().as_str()) && authorization == Some(token),
        "browser pairing rejected"
    );
    let length = content_length.context("missing import body")?;
    let limit = match route {
        "snapshot" | "visual-page" => 2 * 1024 * 1024,
        "page-assets" => 64 * 1024,
        _ => 8192,
    };
    ensure!((1..=limit).contains(&length), "invalid import length");
    let body_start = headers_end + 4;
    ensure!(
        data.len() <= body_start + length,
        "extra payload after import"
    );
    if data.len() < body_start + length {
        let old = data.len();
        data.resize(body_start + length, 0);
        stream.read_exact(&mut data[old..]).await?;
    }
    let text = std::str::from_utf8(&data[body_start..])?.trim();
    if route == "snapshot" {
        #[derive(Deserialize)]
        struct Snapshot {
            url: Url,
            html: String,
        }
        let Snapshot { mut url, html } = serde_json::from_str(text)?;
        ensure!(
            browser_asset_url(&mut url) && !html.trim().is_empty(),
            "invalid browser snapshot"
        );
        return Ok(BrowserImport::Snapshot { url, html });
    }
    if route == "page-assets" {
        let (url, discovery, _) = capture_page(serde_json::from_str(text)?)?;
        return Ok(BrowserImport::Page { url, discovery });
    }
    if route == "visual-page" {
        return capture_visual(serde_json::from_str(text)?);
    }
    let url = Url::parse(text)?;
    ensure!(
        matches!(url.scheme(), "http" | "https" | "magnet" | "ipfs"),
        "invalid browser import URL"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "browser import does not accept credentials"
    );
    Ok(if route == "download" {
        BrowserImport::Download(url)
    } else {
        BrowserImport::Link(url.into())
    })
}

#[derive(Deserialize)]
struct CapturedPage {
    url: Url,
    title: String,
    assets: Vec<CapturedAsset>,
}

#[derive(Deserialize)]
struct CapturedAsset {
    url: Url,
    kind: AssetKind,
    name: Option<String>,
    context: Option<crate::AssetContext>,
}

fn capture_page(mut page: CapturedPage) -> Result<(Url, Discovery, Vec<Option<usize>>)> {
    ensure!(page.assets.len() <= 96, "too many browser assets");
    ensure!(browser_asset_url(&mut page.url), "invalid browser page URL");
    let mut seen = HashMap::new();
    let mut assets = Vec::new();
    let mut indices = Vec::with_capacity(page.assets.len());
    for mut item in page.assets {
        if !browser_asset_url(&mut item.url) {
            indices.push(None);
            continue;
        }
        let index = *seen.entry(item.url.clone()).or_insert_with(|| {
            let name = item.name.as_deref().filter(|name| !name.trim().is_empty());
            let mut asset = asset(item.url, name);
            if let Some(mut ctx) = item.context {
                ctx.detail = ctx
                    .detail
                    .map(|s| s.chars().filter(|c| !c.is_control()).take(48).collect());
                asset.context = Some(Box::new(ctx));
            }
            if asset.kind == AssetKind::File
                || item.kind == AssetKind::Playlist
                || (item.kind == AssetKind::Audio && asset.kind == AssetKind::Video)
            {
                asset.kind = item.kind;
            }
            let index = assets.len();
            assets.push(asset);
            index
        });
        indices.push(Some(index));
    }
    let mut title: String = page.title.trim().chars().take(180).collect();
    if title.is_empty() {
        title = page.url.host_str().unwrap_or("浏览器网页").to_owned();
    }
    let note = assets
        .is_empty()
        .then(|| "这个页面当前没有可保存的素材地址。".to_owned());
    Ok((
        page.url,
        Discovery {
            title,
            assets,
            note,
        },
        indices,
    ))
}

pub fn discover_rendered_page(page: serde_json::Value) -> Result<Discovery> {
    Ok(discover_rendered_page_indexed(page)?.0)
}

/// Maps each input index to the validated catalog entry, including duplicates.
pub fn discover_rendered_page_indexed(
    page: serde_json::Value,
) -> Result<(Discovery, Vec<Option<usize>>)> {
    let (_, discovery, indices) = capture_page(serde_json::from_value(page)?)?;
    Ok((discovery, indices))
}

#[derive(Debug, Deserialize, Serialize)]
struct VisualRegion {
    index: usize,
    #[serde(flatten)]
    bounds: VisualBounds,
}

#[derive(Debug, Deserialize, Serialize)]
struct VisualBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl VisualBounds {
    fn valid(&self) -> bool {
        (0.0..1.0).contains(&self.x)
            && (0.0..1.0).contains(&self.y)
            && self.width > 0.0
            && self.height > 0.0
            && self.x + self.width <= 1.0 + f64::EPSILON
            && self.y + self.height <= 1.0 + f64::EPSILON
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct VisualPage {
    image: String,
    width: u16,
    height: u16,
    regions: Vec<VisualRegion>,
    selected: Vec<usize>,
    #[serde(default)]
    formats: Vec<VisualFormat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    area: Option<VisualBounds>,
}

#[derive(Debug, Deserialize, Serialize)]
struct VisualFormat {
    index: usize,
    kind: VisualFormatKind,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum VisualFormatKind {
    OriginalAudio,
    Clip,
}

#[derive(Deserialize)]
struct CapturedVisual {
    page: CapturedPage,
    #[serde(flatten)]
    visual: VisualPage,
}

fn capture_visual(captured: CapturedVisual) -> Result<BrowserImport> {
    let CapturedVisual { page, mut visual } = captured;
    let count = page.assets.len();
    let (url, discovery, _) = capture_page(page)?;
    ensure!(
        count == discovery.assets.len(),
        "invalid or duplicate visual assets"
    );
    ensure!(
        visual.regions.len() <= 240 && visual.selected.len() <= count,
        "too many visual selections"
    );
    for region in &visual.regions {
        ensure!(
            region.index < count && region.bounds.valid(),
            "invalid browser asset region"
        );
    }
    ensure!(
        visual.area.as_ref().is_none_or(VisualBounds::valid),
        "invalid browser crop"
    );
    ensure!(
        visual.selected.iter().all(|&i| i < count),
        "invalid browser selection"
    );
    visual.selected.sort_unstable();
    visual.selected.dedup();
    let mut formatted = HashSet::new();
    ensure!(
        visual.formats.len() <= visual.selected.len()
            && visual.formats.iter().all(|format| {
                visual.selected.binary_search(&format.index).is_ok()
                    && formatted.insert(format.index)
                    && matches!(
                        discovery.assets[format.index].kind,
                        AssetKind::Video | AssetKind::Playlist
                    )
            }),
        "invalid browser video format selection"
    );
    const MAX_JPEG: usize = 1024 * 1024;
    ensure!(
        (1..=1440).contains(&visual.width)
            && (1..=1000).contains(&visual.height)
            && visual.image.len() <= MAX_JPEG.div_ceil(3) * 4,
        "browser preview is too large"
    );
    let image = STANDARD.decode(&visual.image)?;
    ensure!(
        image.len() <= MAX_JPEG && jpeg_dimensions(&image) == Some((visual.width, visual.height)),
        "invalid browser preview image"
    );
    Ok(BrowserImport::VisualPage {
        url,
        discovery,
        visual,
    })
}

// The extension sends a JPEG encoded by Chromium. Check its frame dimensions
// before the desktop renderer allocates an image buffer.
fn jpeg_dimensions(image: &[u8]) -> Option<(u16, u16)> {
    let mut segments = image.strip_prefix(&[0xff, 0xd8])?;
    if !segments.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    while let Some(marker) = segments.strip_prefix(&[0xff]) {
        let (&kind, rest) = marker.split_first()?;
        if kind == 0xff {
            segments = marker;
            continue;
        }
        if kind == 0xda || kind == 0xd9 {
            break;
        }
        let size = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?) as usize;
        if size < 2 {
            return None;
        }
        let (segment, next) = rest.split_at_checked(size)?;
        if matches!(kind, 0xc0 | 0xc2) {
            let height = u16::from_be_bytes(segment.get(3..5)?.try_into().ok()?);
            let width = u16::from_be_bytes(segment.get(5..7)?.try_into().ok()?);
            return Some((width, height));
        }
        segments = next;
    }
    None
}

fn browser_asset_url(url: &mut Url) -> bool {
    url.set_fragment(None);
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.as_str().len() <= 8192
}
