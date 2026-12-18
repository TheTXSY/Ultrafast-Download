use super::{FocusPage, UNSUPPORTED};
use anyhow::{Context, Result, ensure};
use image::{
    DynamicImage, ImageDecoder, ImageReader, Limits,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::io::Cursor;

pub(super) fn is_heif(data: &[u8]) -> bool {
    data.get(4..8) == Some(b"ftyp")
        && matches!(
            data.get(8..12),
            Some(b"avif" | b"avis" | b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1")
        )
}

pub(super) fn is_raster(bytes: &[u8]) -> bool {
    #[cfg(not(windows))]
    if is_heif(bytes) {
        return true;
    }
    #[cfg(windows)]
    if super::system::is_picture(bytes) {
        return true;
    }
    use image::ImageFormat;
    match image::guess_format(bytes) {
        // The signatures "BM" and "P1"–"P7" alone are common in text.
        Ok(format @ (ImageFormat::Bmp | ImageFormat::Pnm)) => {
            ImageReader::with_format(Cursor::new(bytes), format)
                .into_dimensions()
                .is_ok()
        }
        Ok(format) => format.reading_enabled(),
        Err(_) => false,
    }
}

const TOO_LARGE: &str = "图片尺寸过大，请保存原文件查看。";
pub(super) fn check_size(w: u32, h: u32) -> Result<()> {
    ensure!(
        (1..=16384).contains(&w)
            && (1..=16384).contains(&h)
            && u64::from(w) * u64::from(h) <= 24_000_000,
        TOO_LARGE
    );
    Ok(())
}

pub(super) fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    #[cfg(windows)]
    if super::system::is_picture(bytes) {
        return super::system::raster(bytes);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 << 20);
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    reader.limits(limits);
    let mut decoder = reader.into_decoder().context(UNSUPPORTED)?;
    let (w, h) = decoder.dimensions();
    check_size(w, h)?;
    ensure!(decoder.total_bytes() <= 96 << 20, TOO_LARGE);
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut result = DynamicImage::from_decoder(decoder).context(UNSUPPORTED)?;
    result.apply_orientation(orientation);
    Ok(result)
}

// Last resort only for a top-level HEIF-family still. Pipe the checked bytes
// directly. No filename, external data references, file or network protocols.
pub(super) async fn compatible_frame(
    store: &crate::Store,
    data: &[u8],
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Vec<u8>> {
    use crate::{cancel::operation, components, security};
    use std::{process::Stdio, time::Duration};
    use tokio::io::AsyncWriteExt;
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _permit = operation(cancel, SLOT.acquire()).await??;
    let tool = components::optional_executable(store, "ffmpeg")
        .await?
        .context("系统无法解码这张图片。可启用“转码与剪辑”后重试。")?;
    let mut process = security::command(&tool);
    process
        .args([
            "-nostdin",
            "-v",
            "error",
            "-threads",
            "1",
            "-max_pixels",
            "24000000",
            "-max_alloc",
            "100663296",
            "-protocol_whitelist",
            "pipe",
            "-format_whitelist",
            "mov",
            "-enable_drefs",
            "0",
            "-use_absolute_path",
            "0",
            "-f",
            "mov",
            "-i",
            "pipe:0",
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-threads",
            "1",
            "-pix_fmt",
            "rgba",
            "-c:v",
            "png",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = process.spawn()?;
    let mut input = child.stdin.take().context(UNSUPPORTED)?;
    let capture = async {
        // A sequence decoder can legitimately close stdin after one frame.
        let send = async move {
            if let Err(error) = input.write_all(data).await
                && error.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(error.into());
            }
            Ok::<_, anyhow::Error>(())
        };
        let (_, output) = tokio::try_join!(send, components::read_output(&mut child, 100 << 20))?;
        ensure!(
            output.status.success() && output.stdout.starts_with(b"\x89PNG\r\n\x1a\n"),
            UNSUPPORTED
        );
        Ok::<_, anyhow::Error>(output.stdout)
    };
    operation(
        cancel,
        tokio::time::timeout(Duration::from_secs(15), capture),
    )
    .await?
    .context("获取预览超时，请稍后重试")?
}

pub(super) fn preview(image: DynamicImage) -> Result<FocusPage> {
    let (width, height) = (image.width(), image.height());
    let scaled = if width.max(height) > 1440 {
        image.thumbnail(1440, 1440)
    } else {
        image
    };
    Ok(FocusPage::Picture {
        png: png(scaled)?,
        width,
        height,
    })
}

pub(super) fn png(image: DynamicImage) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Adaptive);
    image.write_with_encoder(encoder)?;
    Ok(bytes)
}
