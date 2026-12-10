use super::Engine;
use crate::{
    CrawlOptions, DownloadRequest, MediaAction, Phase, ProgressHandler, cancel::operation,
    destination_for, discovery, mirror, net::source_label, security, storage::sha256,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Debug, Serialize)]
pub struct MirrorResult {
    pub index: PathBuf,
    pub pages: usize,
    pub saved: usize,
    pub failed: usize,
}

impl Engine {
    pub async fn mirror(
        &self,
        root: &Url,
        output: &Path,
        options: CrawlOptions,
        cancel: CancellationToken,
        handler: ProgressHandler,
    ) -> Result<MirrorResult> {
        self.store.require_consent()?;
        let (result, scope) = operation(
            &cancel,
            discovery::crawl_with_snapshots(&self.http, root, options),
        )
        .await??;
        self.save_snapshot(
            result,
            scope,
            output,
            options.allow_private,
            cancel,
            handler,
        )
        .await
    }

    /// Archive a supplied, already-rendered HTML document without rerunning its scripts.
    pub async fn mirror_rendered(
        &self,
        url: Url,
        html: Vec<u8>,
        output: &Path,
        allow_private: bool,
        cancel: CancellationToken,
        handler: ProgressHandler,
    ) -> Result<MirrorResult> {
        self.store.require_consent()?;
        let (result, scope) = operation(
            &cancel,
            discovery::rendered_snapshot(&self.http, url, html, allow_private),
        )
        .await??;
        self.save_snapshot(result, scope, output, allow_private, cancel, handler)
            .await
    }

    async fn save_snapshot(
        &self,
        result: crate::CrawlResult,
        scope: crate::net::UrlScope,
        output: &Path,
        allow_private: bool,
        cancel: CancellationToken,
        handler: ProgressHandler,
    ) -> Result<MirrorResult> {
        ensure!(!result.pages.is_empty(), "no HTML pages were collected");
        let origin = result.pages[0].url.origin();
        let output = self.store.expand_path(output);
        let index = self.output_path(&output.join("index.html"))?;
        let key = index.to_string_lossy();
        #[cfg(windows)]
        let key = key.to_lowercase();
        let _mirror_lock = self
            .store
            .task_lock(&sha256(format!("UFD mirror\n{key}").as_bytes()))
            .context("another mirror is using this directory")?;
        ensure!(!index.exists(), "choose a new mirror directory");
        let parent = index.parent().context("missing mirror directory")?;
        let settings = self.store.settings()?;
        let mut scoped_engine = self.clone();
        scoped_engine.http = self.http.within(scope)?;
        scoped_engine.transfer = self.transfer.within(scoped_engine.http.clone());
        let mut local_assets = HashMap::new();
        let mut failed = 0;
        let mut saves = tokio::task::JoinSet::new();
        let mut next = result.assets.iter();
        loop {
            while saves.len() < 4 && !cancel.is_cancelled() {
                let Some(asset) = next.next() else {
                    break;
                };
                let identity = sha256(asset.url.as_str().as_bytes());
                let name = format!("{}-{}", &identity[..24], asset.title);
                let path = destination_for(&self.store, &asset.url, &name, &MediaAction::Original)?;
                let name = path
                    .file_name()
                    .context("invalid mirror filename")?
                    .to_string_lossy();
                let relative = format!("assets/{name}");
                let mut request = DownloadRequest::new(asset.url.clone(), parent.join(&relative));
                request.allow_private = allow_private && asset.url.origin() == origin;
                request.security = settings.security;
                request.performance = settings.performance;
                request.max_bytes = Some(256 * 1024 * 1024);
                let engine = scoped_engine.clone();
                let cancel = cancel.clone();
                let handler = handler.clone();
                saves.spawn(async move {
                    let url = request.source.clone();
                    let result = engine.download(request, cancel, handler).await;
                    (url, relative, result)
                });
            }
            let Some(done) = saves.join_next().await else {
                break;
            };
            let (url, relative, result) = done?;
            match result {
                Ok(job) if job.phase == Phase::Complete => {
                    local_assets.insert(url, relative);
                }
                _ => failed += 1,
            }
        }
        ensure!(!cancel.is_cancelled(), "mirror paused");
        let pages: HashMap<_, _> = result
            .pages
            .iter()
            .map(|page| {
                let identity = sha256(page.url.as_str().as_bytes());
                (page.url.clone(), format!("page-{}.html", &identity[..24]))
            })
            .collect();
        for page in &result.pages {
            ensure!(!cancel.is_cancelled(), "mirror paused");
            if let Some(content) = crate::mirror::render(page, &pages, &local_assets, parent) {
                document(&parent.join(&pages[&page.url]), &page.title, &content)?;
                continue;
            }
            let mut content = format!(
                "<p><a href='index.html'>Index</a></p><h1>{}</h1><p>{}</p>",
                mirror::escape(&page.title),
                mirror::escape(&source_label(&page.url))
            );
            for paragraph in page.text.split("\n\n") {
                content.push_str(&format!("<p>{}</p>", mirror::escape(paragraph)));
            }
            content.push_str("<ul>");
            for link in &page.links {
                if let Some(path) = pages.get(link) {
                    content.push_str(&format!(
                        "<li><a href='{}'>{}</a></li>",
                        mirror::escape(path),
                        mirror::escape(&source_label(link))
                    ));
                }
            }
            for asset in &page.assets {
                if let Some(path) = local_assets.get(asset) {
                    let href = path
                        .split('/')
                        .map(|part| {
                            url::form_urlencoded::byte_serialize(part.as_bytes())
                                .collect::<String>()
                                .replace('+', "%20")
                        })
                        .collect::<Vec<_>>()
                        .join("/");
                    content.push_str(&format!(
                        "<li><a href='{}'>{}</a></li>",
                        mirror::escape(&href),
                        mirror::escape(path)
                    ));
                }
            }
            content.push_str("</ul>");
            document(&parent.join(&pages[&page.url]), &page.title, &content)?;
        }
        let mut contents = String::from("<h1>Offline mirror</h1><ul>");
        for page in &result.pages {
            contents.push_str(&format!(
                "<li><a href='{}'>{}</a></li>",
                pages[&page.url],
                mirror::escape(&page.title)
            ));
        }
        contents.push_str("</ul>");
        ensure!(!cancel.is_cancelled(), "mirror paused");
        document(&index, "Offline mirror", &contents)?;
        Ok(MirrorResult {
            index,
            pages: pages.len(),
            saved: local_assets.len(),
            failed,
        })
    }
}

fn document(path: &Path, title: &str, content: &str) -> Result<()> {
    let contents = format!(
        "<!doctype html><html lang='en'><meta charset='utf-8'><meta http-equiv='Content-Security-Policy' content=\"{}\"><title>{}</title><style>body{{margin:1rem;font:1rem/1.5 system-ui}}nav:first-of-type{{margin-bottom:1rem}}</style>{content}</html>",
        crate::mirror::POLICY,
        mirror::escape(title)
    );
    let parent = path.parent().context("missing mirror directory")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(contents.as_bytes())?;
    security::mark_download(temporary.path())?;
    temporary.as_file().sync_all()?;
    if let Err(error) = temporary.persist_noclobber(path) {
        if error.error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error).context("publishing the mirror document");
        }
        let existing = crate::storage::read_bounded(path, contents.len() as u64)?;
        ensure!(
            existing == contents.as_bytes(),
            "existing mirror document differs from this snapshot"
        );
        security::mark_download(path)?;
    }
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}
