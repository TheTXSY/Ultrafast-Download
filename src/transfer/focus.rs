//! Read a short part of an indexed MP4 without handing a remote URL to a decoder.
//! Only do this with an immutable representation and verifiable byte ranges.
use super::*;
use crate::{FocusFormat, media::Window, native_mp4};
use std::ops::Range;
const MAX_INDEX: u64 = 12 * 1024 * 1024;
static INDEX_SLOT: Semaphore = Semaphore::const_new(1);
pub(super) struct SourceView<'a> {
    http: &'a Http,
    pub(super) url: Url,
    private: bool,
    pub(super) etag: String,
    pub(super) total: u64,
    cancel: &'a CancellationToken,
}
impl SourceView<'_> {
    async fn open(&self, range: &Range<u64>) -> Result<(Response, Permit)> {
        retry_read(self.cancel, || async {
            let permit = self.http.admit(&self.url, Traffic::Interactive).await?;
            let client = self.http.client(&self.url, self.private)?;
            let response = send(
                identity_request(client, &self.url)
                    .header(
                        header::RANGE,
                        format!("bytes={}-{}", range.start, range.end - 1),
                    )
                    .header(header::IF_RANGE, &self.etag),
            )
            .await?;
            permit.observe(&response);
            let response = checked(response)?;
            ensure!(
                response.status() == StatusCode::PARTIAL_CONTENT
                    && response.url() == &self.url
                    && identity_encoded(response.headers())
                    && strong_etag(response.headers()) == Some(self.etag.as_str())
                    && ContentRange::read(&response)
                        == Some(ContentRange {
                            start: range.start,
                            end: range.end - 1,
                            total: Some(self.total)
                        })
                    && response
                        .content_length()
                        .is_none_or(|n| n == range.end - range.start),
                "the remote object changed while downloading"
            );
            Ok((response, permit))
        })
        .await
    }

    pub(super) async fn read(&self, range: Range<u64>) -> Result<Vec<u8>> {
        let size = range.end - range.start;
        ensure!(size <= MAX_INDEX, "MP4 index exceeds its byte limit");
        let (response, _permit) = self.open(&range).await?;
        let data = operation(
            self.cancel,
            crate::net::bounded_body(response, size as usize),
        )
        .await??;
        ensure!(data.len() == size as usize, "truncated MP4 index");
        Ok(data)
    }
}

enum IndexedSource<'a> {
    Remote(SourceView<'a>),
    Live(super::live::Reader),
}
impl IndexedSource<'_> {
    async fn read(&self, range: Range<u64>) -> Result<Vec<u8>> {
        match self {
            Self::Remote(view) => view.read(range).await,
            Self::Live(reader) => reader.read(range).await,
        }
    }
}

impl Transfer {
    pub(super) async fn indexed<'a>(
        &'a self,
        url: &Url,
        private: bool,
        cancel: &'a CancellationToken,
    ) -> Result<Option<(SourceView<'a>, Vec<u8>)>> {
        let (response, permit) = retry_read(cancel, || async {
            let permit = self.http.admit(url, Traffic::Interactive).await?;
            let response = send(
                identity_request(self.http.client(url, private)?, url)
                    .header(header::RANGE, "bytes=0-15"),
            )
            .await?;
            permit.observe(&response);
            if matches!(
                response.status(),
                StatusCode::BAD_REQUEST
                    | StatusCode::RANGE_NOT_SATISFIABLE
                    | StatusCode::METHOD_NOT_ALLOWED
                    | StatusCode::NOT_IMPLEMENTED
            ) {
                return Ok((response, permit));
            }
            Ok((checked(response)?, permit))
        })
        .await?;
        if response.status() != StatusCode::PARTIAL_CONTENT || !identity_encoded(response.headers())
        {
            return Ok(None);
        }
        let Some(ContentRange {
            start: 0,
            end: 15,
            total: Some(total),
        }) = ContentRange::read(&response)
        else {
            return Ok(None);
        };
        let Some(etag) = strong_etag(response.headers()) else {
            return Ok(None);
        };
        if !(64 * 1024..=256 * 1024 * 1024 * 1024).contains(&total) {
            return Ok(None);
        }
        let view = SourceView {
            http: &self.http,
            private,
            url: response.url().clone(),
            etag: etag.to_owned(),
            total,
            cancel,
        };
        let head = operation(cancel, crate::net::bounded_body(response, 16)).await??;
        drop(permit);
        Ok(Some((view, head)))
    }

    pub(crate) async fn focus_range(
        &self,
        request: &DownloadRequest,
        path: &Path,
        cancel: &CancellationToken,
        report: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<Option<Window>> {
        let Some((start, mut end, format)) = request.media.selection() else {
            return Ok(None);
        };
        if format == FocusFormat::Frame {
            end = end.min(start + 0.25);
        }
        // Signed playback routes often have no filename. A selection already
        // identifies a media request, so let ftyp and the sample tables decide.
        let path_hint = request.source.path();
        let extension = path_hint
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        if (crate::discovery::direct_extension(path_hint)
            && !matches!(
                extension.as_deref(),
                Some("mp4" | "m4a" | "m4v" | "m4b" | "mov" | "3gp" | "3g2" | "f4v" | "bin" | "dat")
            ))
            || format == FocusFormat::Subtitles
            || request.expected_sha256.is_some()
            || !request.bind_addresses.is_empty()
            || end - start > 300.
            || request.max_bytes.is_some_and(|n| n < 4096)
        {
            return Ok(None);
        }
        let end = if format == FocusFormat::Frame {
            start + 0.25
        } else {
            end
        };
        let Some((view, head)) = self
            .indexed(&request.source, request.allow_private, cancel)
            .await?
        else {
            return Ok(None);
        };
        self.build_window(
            IndexedSource::Remote(view),
            head,
            path,
            start..end,
            request.max_bytes.unwrap_or(super::DEFAULT_LIMIT),
            report,
        )
        .await
    }

    pub(crate) async fn live_window(
        &self,
        id: &str,
        path: &Path,
        start: f64,
    ) -> Result<(Window, crate::ScanPolicy)> {
        let reader = self
            .streams
            .reader(id)
            .context("实时预览已结束，请在任务列表重新打开。")?;
        let policy = reader.policy;
        let head = reader.read(0..16).await?;
        let window = self
            .build_window(
                IndexedSource::Live(reader),
                head,
                path,
                start..(start + 30.0).min(86400.),
                96 * 1024 * 1024,
                &mut |_, _| {},
            )
            .await?
            .context("暂不支持这个文件的实时预览，请在下载完成后打开。")?;
        Ok((window, policy))
    }
    async fn build_window(
        &self,
        view: IndexedSource<'_>,
        mut head: Vec<u8>,
        path: &Path,
        time: Range<f64>,
        budget: u64,
        report: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<Option<Window>> {
        let total = match &view {
            IndexedSource::Remote(v) => v.total,
            IndexedSource::Live(v) => v.total,
        };
        let Range { start, end } = time;
        if head.get(4..8) != Some(b"ftyp") {
            return Ok(None);
        }
        let mut pos = 0;
        let mut mdat = None;
        let mut moov = None;
        let mut used = 16;
        for _ in 0..12 {
            let Ok((len, header)) = native_mp4::span(&head, total - pos) else {
                return Ok(None);
            };
            let body = pos + header as u64..pos + len;
            match &head[4..8] {
                b"mdat" if mdat.is_none() => mdat = Some(body),
                b"moov" if moov.is_none() && len <= MAX_INDEX && len > header as u64 => {
                    moov = Some(body)
                }
                b"ftyp" | b"free" | b"wide" | b"skip" | b"uuid" => (),
                _ => return Ok(None),
            }
            pos += len;
            if pos == total {
                break;
            }
            if total - pos < 16 {
                return Ok(None);
            }
            head = view.read(pos..pos + 16).await?;
            used += 16;
        }
        let (Some(index), Some(data)) = (moov, mdat) else {
            return Ok(None);
        };
        used += index.end - index.start;
        if pos != total || used >= budget {
            return Ok(None);
        }
        let moov = view.read(index).await?;
        let slot = match &view {
            IndexedSource::Remote(v) => operation(v.cancel, INDEX_SLOT.acquire()).await??,
            IndexedSource::Live(_) => INDEX_SLOT.acquire().await?,
        };
        let plan = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            native_mp4::index::select(&moov, data, start, end)
        })
        .await?;
        let Ok(plan) = plan else { return Ok(None) };
        let need = used + plan.range.end - plan.range.start;
        ensure!(need <= budget, "the file exceeds the download byte limit");
        let work = tempfile::tempdir_in(path.parent().context("missing media staging folder")?)?;
        let partial = work.path().join("payload");
        let mut output = File::create_new(&partial).await?;
        if let IndexedSource::Remote(view) = &view {
            let cancel = view.cancel;
            let (mut response, permit) = view.open(&plan.range).await?;
            report(used, Some(need));
            while let Some(bytes) = next_chunk(cancel, &mut response).await? {
                used += bytes.len() as u64;
                ensure!(used <= need, "unexpected MP4 sample range length");
                write_chunk(&self.http, &mut output, &bytes, cancel).await?;
                report(used, Some(need));
            }
            ensure!(used == need, "truncated MP4 sample range");
            drop(permit);
        } else if let IndexedSource::Live(reader) = &view {
            reader.copy(plan.range.clone(), &mut output).await?;
        }
        output.flush().await?;
        drop(output);
        let (work, compact, window) = tokio::task::spawn_blocking(move || -> Result<_> {
            let compact = work.path().join("selection.mp4");
            let window = plan.write(&partial, &compact)?;
            Ok((work, compact, window))
        })
        .await??;
        if let IndexedSource::Remote(view) = &view {
            ensure!(!view.cancel.is_cancelled(), "operation paused");
        }
        if path.exists() {
            ensure_regular_file(path)?;
        }
        fs::rename(compact, path).await?;
        drop(work);
        Ok(Some(window))
    }
}
