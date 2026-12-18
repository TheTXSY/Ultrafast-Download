//! The non-temporal In Focus editor. Only inspected sources enter this module.
//! An editor keeps one bounded snapshot, never paths supplied by an archive.
//! The queue stores coordinates and a source digest, not selected text or pixels.
mod book;
#[cfg(windows)]
mod pdf;
mod picture;
#[cfg(windows)]
mod system;
#[cfg(test)]
mod tests;
mod vector;

use crate::{
    Asset, DownloadRequest, Excerpt, MediaAction, ScanPolicy, Store, cancel::operation, security,
    storage,
};
use anyhow::{Context, Result, bail, ensure};
use std::{io::Read, path::Path, sync::Arc};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use unicode_segmentation::UnicodeSegmentation;
use url::Url;

pub(crate) const LIMIT: u64 = 32 * 1024 * 1024;
const TEXT_LIMIT: usize = 4 * 1024 * 1024;
const PAGE_CHARS: usize = 32_768;
const MAX_PARTS: usize = 2048;
const UNSUPPORTED: &str = "不支持预览这种素材";
const BAD_CHOICE: &str = "选区已失效，请重新选择。";

fn category(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?;
    include_str!("formats.txt").lines().find_map(|line| {
        let mut fields = line.split_ascii_whitespace();
        let name = fields.next()?;
        let class = match name.strip_prefix("win-") {
            Some(_) if !cfg!(windows) => return None,
            Some(class) => class,
            _ => name,
        };
        fields.any(|s| s.eq_ignore_ascii_case(ext)).then_some(class)
    })
}

pub(crate) fn supports_path(path: &Path) -> bool {
    category(path).is_some()
}

// Serialize the expensive decodes, even when a visit is cancelled while a
// synchronous codec is still running. No idle worker or persistent cache.
async fn work<T: Send + 'static>(
    cancel: &CancellationToken,
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    static SLOT: Semaphore = Semaphore::const_new(1);
    let permit = operation(cancel, SLOT.acquire()).await??;
    let token = cancel.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        ensure!(!token.is_cancelled(), "编辑器已切换");
        let result = f()?;
        ensure!(!token.is_cancelled(), "编辑器已切换");
        Ok(result)
    })
    .await?
}

pub struct FocusDocument {
    source: Url,
    digest: String,
    store: Store,
    policy: ScanPolicy,
    catalog: Arc<Catalog>,
}

pub enum FocusPage {
    Picture {
        png: Vec<u8>,
        width: u32,
        height: u32,
    },
    Text {
        text: String,
        pages: u32,
    },
}

struct Catalog {
    bytes: Vec<u8>,
    parts: Vec<(String, Part)>,
}

enum Part {
    Image,
    Vector,
    Font(u32),
    Plain(String),
    Member(usize, book::Kind),
    #[cfg(windows)]
    Pdf(u32),
}

enum Content {
    Picture(image::DynamicImage),
    Text(String),
}

impl FocusDocument {
    pub(crate) async fn open(
        store: Store,
        guard: security::InputGuard,
        directory: Option<tempfile::TempDir>,
        asset: &Asset,
        policy: ScanPolicy,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        let mut source = asset.url.clone();
        source.set_fragment(None);
        let expected = asset.sha256.clone();
        work(cancel, move || {
            // Cancellation may drop the launching future while this worker
            // still owns a Windows handle that prevents directory removal.
            let _directory = directory;
            let input = guard;
            let mut data = Vec::new();
            input.reader()?.take(LIMIT + 1).read_to_end(&mut data)?;
            input.check()?;
            drop(input);
            ensure!(
                data.len() as u64 <= LIMIT,
                "素材超过 32 MiB，请保存原文件。"
            );
            let digest = storage::sha256(&data);
            ensure!(
                expected.is_none_or(|s| s.eq_ignore_ascii_case(&digest)),
                "预览内容与 SHA-256 不一致"
            );
            security::check_policy(&store, policy)?;
            let catalog = Catalog::read(data)?;
            Ok(Self {
                source,
                digest,
                store,
                policy,
                catalog: Arc::new(catalog),
            })
        })
        .await
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn parts(&self) -> Vec<&str> {
        self.catalog
            .parts
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub async fn page(
        self: &Arc<Self>,
        part: u32,
        text_page: u32,
        cancel: &CancellationToken,
    ) -> Result<FocusPage> {
        self.store.require_consent()?;
        security::check_policy(&self.store, self.policy)?;
        let page = self
            .catalog
            .render(&self.store, part, cancel, move |content| {
                content.preview(text_page)
            })
            .await?;
        security::check_policy(&self.store, self.policy)?;
        Ok(page)
    }

    pub(crate) fn matches(&self, request: &DownloadRequest) -> bool {
        matches!(request.media, MediaAction::Excerpt { .. })
            && matches!(request.source.scheme(), "http" | "https")
            && self.source == request.source
            && request.expected_sha256.as_deref() == Some(&self.digest)
            && request
                .max_bytes
                .is_none_or(|limit| self.catalog.bytes.len() as u64 <= limit)
    }

    pub(crate) async fn stage(
        self: &Arc<Self>,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<u64> {
        let document = self.clone();
        let path = path.to_owned();
        work(cancel, move || {
            security::check_policy(&document.store, document.policy)?;
            let bytes = &document.catalog.bytes;
            storage::atomic_write(&path, bytes)?;
            Ok(bytes.len() as u64)
        })
        .await
    }
}

impl Catalog {
    fn read(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            !bytes.is_empty() && bytes.len() as u64 <= LIMIT,
            UNSUPPORTED
        );
        let parts = if bytes.starts_with(b"PK\x03\x04") {
            book::index(&bytes)?
        } else if bytes.starts_with(b"%PDF-") {
            #[cfg(windows)]
            {
                pdf::index(&bytes)?
            }
            #[cfg(not(windows))]
            {
                bail!(UNSUPPORTED)
            }
        } else if vector::is_font(&bytes) {
            vector::faces(&bytes)?
        } else if vector::is_svg(&bytes) {
            vec![(String::new(), Part::Vector)]
        } else if picture::is_raster(&bytes) {
            vec![(String::new(), Part::Image)]
        } else {
            let text = plain(&bytes)?;
            ensure!(!text.is_empty(), UNSUPPORTED);
            text_pages(&text)?
                .into_iter()
                .map(|page| (String::new(), Part::Plain(page.to_owned())))
                .collect()
        };
        ensure!(!parts.is_empty(), "没有找到可预览的图片或文字。");
        Ok(Self { bytes, parts })
    }

    async fn render<T: Send + 'static>(
        self: &Arc<Self>,
        store: &Store,
        part: u32,
        cancel: &CancellationToken,
        finish: impl FnOnce(Content) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let catalog = self.clone();
        // Keep decoding and rendering under one permit. A missing system
        // decoder is the only path that leaves the worker to run a tool.
        let remaining = work(cancel, move || match catalog.content(part) {
            Err(_) if part == 0 && picture::is_heif(&catalog.bytes) => Ok(Err(finish)),
            result => finish(result?).map(Ok),
        })
        .await?;
        let finish = match remaining {
            Ok(value) => return Ok(value),
            Err(finish) => finish,
        };
        let frame = picture::compatible_frame(store, &self.bytes, cancel).await?;
        work(cancel, move || {
            finish(Content::Picture(picture::decode(&frame)?))
        })
        .await
    }

    fn content(&self, part: u32) -> Result<Content> {
        match &self.parts.get(part as usize).context(BAD_CHOICE)?.1 {
            Part::Image => picture::decode(&self.bytes).map(Content::Picture),
            Part::Vector => vector::svg(&self.bytes).map(Content::Picture),
            Part::Font(index) => vector::font(&self.bytes, *index).map(Content::Picture),
            Part::Plain(text) => Ok(Content::Text(text.clone())),
            Part::Member(index, kind) => book::read(&self.bytes, *index, *kind),
            #[cfg(windows)]
            Part::Pdf(page) => pdf::render(&self.bytes, *page).map(Content::Picture),
        }
    }
}

fn plain(bytes: &[u8]) -> Result<String> {
    ensure!(bytes.len() <= TEXT_LIMIT, "文字过长，请保存原文件。");
    ensure!(
        !bytes.starts_with(b"MZ") && !bytes.starts_with(b"\x7fELF"),
        UNSUPPORTED
    );
    let (encoding, skip) = encoding_rs::Encoding::for_bom(bytes).unwrap_or((encoding_rs::UTF_8, 0));
    let text = encoding
        .decode_without_bom_handling_and_without_replacement(&bytes[skip..])
        .or_else(|| {
            (skip == 0)
                .then(|| {
                    encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes)
                })
                .flatten()
        })
        .context(UNSUPPORTED)?;
    ensure!(
        !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0c')),
        UNSUPPORTED
    );
    Ok(text.replace("\r\n", "\n").replace(['\r', '\x0c'], "\n"))
}

// Use the same page boundaries in the reader and exporter. Keep a combining
// mark or joined emoji sequence together even at the edge of a page.
fn text_pages(text: &str) -> Result<Vec<&str>> {
    const TOO_LONG: &str = "文字过长，请保存原文件。";
    let mut pages = Vec::new();
    let (mut start, mut count, mut lines) = (0, 0, 0);
    for (index, cluster) in text.grapheme_indices(true) {
        let size = cluster.chars().count();
        ensure!(size <= PAGE_CHARS, TOO_LONG);
        if count + size > PAGE_CHARS || lines == 512 {
            pages.push(&text[start..index]);
            ensure!(pages.len() < MAX_PARTS, TOO_LONG);
            (start, count, lines) = (index, 0, 0);
        }
        count += size;
        lines += usize::from(cluster.ends_with('\n'));
    }
    pages.push(&text[start..]);
    Ok(pages)
}

impl Content {
    fn preview(self, page: u32) -> Result<FocusPage> {
        match self {
            Self::Picture(image) => {
                ensure!(page == 0, BAD_CHOICE);
                picture::preview(image)
            }
            Self::Text(text) => {
                let pages = text_pages(&text)?;
                let selected = *pages.get(page as usize).context(BAD_CHOICE)?;
                Ok(FocusPage::Text {
                    text: selected.to_owned(),
                    pages: pages.len() as u32,
                })
            }
        }
    }

    fn excerpt(self, selection: Excerpt) -> Result<Vec<u8>> {
        match (self, selection) {
            (
                Self::Picture(image),
                Excerpt::Picture {
                    x,
                    y,
                    width,
                    height,
                },
            ) => {
                ensure!(
                    width > 0
                        && height > 0
                        && width <= image.width()
                        && height <= image.height()
                        && x <= image.width() - width
                        && y <= image.height() - height,
                    BAD_CHOICE
                );
                let region = image.crop_imm(x, y, width, height);
                drop(image);
                picture::png(region)
            }
            (Self::Text(text), Excerpt::Text { page, start, end }) => {
                let pages = text_pages(&text)?;
                let utf16: Vec<_> = pages
                    .get(page as usize)
                    .context(BAD_CHOICE)?
                    .encode_utf16()
                    .collect();
                ensure!(start < end, BAD_CHOICE);
                let slice = utf16
                    .get(start as usize..end as usize)
                    .context(BAD_CHOICE)?;
                Ok(String::from_utf16(slice).context(BAD_CHOICE)?.into_bytes())
            }
            _ => bail!(BAD_CHOICE),
        }
    }
}

pub(crate) async fn export(
    store: &Store,
    input: &security::InputGuard,
    output: &Path,
    part: u32,
    selection: Excerpt,
    cancel: &CancellationToken,
) -> Result<()> {
    let input = input.reader()?;
    let output = output.to_owned();
    let token = cancel.clone();
    let catalog = work(cancel, move || {
        let mut data = Vec::new();
        input.take(LIMIT + 1).read_to_end(&mut data)?;
        Catalog::read(data).map(Arc::new)
    })
    .await?;
    catalog
        .render(store, part, cancel, move |content| {
            let result = content.excerpt(selection)?;
            ensure!(!token.is_cancelled(), "download paused");
            storage::atomic_write(&output, &result)
        })
        .await
}
