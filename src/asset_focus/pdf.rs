//! The Windows page renderer receives an in-memory snapshot, never a URL or
//! a filesystem location. There is no viewer, link activation or shell launch.
use super::{MAX_PARTS, Part, picture};
use anyhow::{Context, Result, ensure};
use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Storage::Streams::{DataReader, InMemoryRandomAccessStream},
};

const UNREADABLE: &str = "无法读取 PDF，请检查文件是否损坏或受密码保护。";

fn with_pdf<T>(data: &[u8], run: impl FnOnce(&PdfDocument) -> Result<T>) -> Result<T> {
    super::system::with_stream(data, |stream| {
        let document = PdfDocument::LoadFromStreamAsync(stream)?
            .join()
            .context(UNREADABLE)?;
        ensure!(!document.IsPasswordProtected()?, UNREADABLE);
        run(&document)
    })
}

pub(super) fn index(bytes: &[u8]) -> Result<Vec<(String, Part)>> {
    with_pdf(bytes, |doc| {
        let count = doc.PageCount()?;
        ensure!(
            count > 0 && count as usize <= MAX_PARTS,
            "页数过多，请保存原文件。"
        );
        Ok((0..count).map(|i| (String::new(), Part::Pdf(i))).collect())
    })
}

pub(super) fn render(bytes: &[u8], index: u32) -> Result<image::DynamicImage> {
    with_pdf(bytes, |doc| {
        let page = doc.GetPage(index)?;
        let size = page.Size()?;
        let (w, h) = (size.Width, size.Height);
        ensure!(
            w.is_finite() && h.is_finite() && w > 0. && h > 0.,
            UNREADABLE
        );
        let scale = (3200.0 / w.max(h)).min(3.);
        let options = PdfPageRenderOptions::new()?;
        options.SetDestinationWidth((w * scale).round().max(1.) as u32)?;
        options.SetDestinationHeight((h * scale).round().max(1.) as u32)?;
        let stream = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)?
            .join()?;
        page.Close()?;
        let length = stream.Size()?;
        ensure!((1..=48 * 1024 * 1024).contains(&length), UNREADABLE);
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        ensure!(
            reader.LoadAsync(length as u32)?.join()? == length as u32,
            UNREADABLE
        );
        let mut png = vec![0; length as usize];
        reader.ReadBytes(&mut png)?;
        picture::decode(&png)
    })
}
