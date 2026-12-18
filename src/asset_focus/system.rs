//! Windows codecs only see checked bytes. There is no shell viewer or file
//! association lookup. Request only the codec matching a recognized signature.
use super::{LIMIT, UNSUPPORTED, picture};
use anyhow::{Context, Result, ensure};
use image::{DynamicImage, RgbaImage};
use windows::{
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
    Win32::{
        Graphics::DirectWrite::{
            DWRITE_CONTAINER_TYPE_WOFF, DWRITE_CONTAINER_TYPE_WOFF2, DWRITE_FACTORY_TYPE_ISOLATED,
            DWriteCreateFactory, IDWriteFactory5,
        },
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: one matching successful initialization in with_stream on this thread.
        unsafe { RoUninitialize() }
    }
}

pub(super) fn with_stream<T>(
    data: &[u8],
    run: impl FnOnce(&InMemoryRandomAccessStream) -> Result<T>,
) -> Result<T> {
    // SAFETY: this entire call runs synchronously on a blocking worker. All
    // streams and WinRT objects are released before Apartment is dropped.
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let _apartment = Apartment;
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
    writer.WriteBytes(data)?;
    ensure!(
        writer.StoreAsync()?.join()? as usize == data.len(),
        UNSUPPORTED
    );
    writer.DetachStream()?;
    stream.Seek(0)?;
    run(&stream)
}

pub(super) fn is_picture(data: &[u8]) -> bool {
    data.starts_with(b"II\xbc\x01") || picture::is_heif(data)
}

pub(super) fn raster(data: &[u8]) -> Result<DynamicImage> {
    const CODEC: &str = "系统缺少对应的图像解码器，或图片已损坏。";
    with_stream(data, |stream| {
        let id = if data.starts_with(b"II\xbc\x01") {
            BitmapDecoder::JpegXRDecoderId()
        } else {
            BitmapDecoder::HeifDecoderId()
        }
        .context(CODEC)?;
        let decoder = BitmapDecoder::CreateWithIdAsync(id, stream)
            .and_then(|op| op.join())
            .context(CODEC)?;
        let (width, height) = (
            decoder.OrientedPixelWidth()?,
            decoder.OrientedPixelHeight()?,
        );
        picture::check_size(width, height)?;
        let transform = BitmapTransform::new()?;
        let pixels = decoder
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Rgba8,
                BitmapAlphaMode::Straight,
                &transform,
                ExifOrientationMode::RespectExifOrientation,
                ColorManagementMode::ColorManageToSRgb,
            )
            .and_then(|op| op.join())
            .context(CODEC)?
            .DetachPixelData()?;
        ensure!(pixels.len() == width as usize * height as usize * 4, CODEC);
        Ok(DynamicImage::ImageRgba8(
            RgbaImage::from_raw(width, height, pixels.to_vec()).context(CODEC)?,
        ))
    })
}

pub(super) fn is_webfont(data: &[u8]) -> bool {
    matches!(data.get(..4), Some(b"wOFF" | b"wOF2"))
}

// DirectWrite unpacks the container in memory. No font registration or drawing
// through Windows. The same checked outline path is used for all font formats.
pub(super) fn unpack_font(data: &[u8]) -> Result<Vec<u8>> {
    let fail = "无法读取这种网页字体。";
    ensure!(data.len() >= 44 && data.len() as u64 <= LIMIT, fail);
    let get = |n: usize| u32::from_be_bytes(data[n..n + 4].try_into().unwrap());
    let size = u64::from(get(16));
    ensure!(
        get(8) as usize == data.len() && (12..=LIMIT).contains(&size),
        fail
    );
    let format = if data.starts_with(b"wOFF") {
        DWRITE_CONTAINER_TYPE_WOFF
    } else {
        DWRITE_CONTAINER_TYPE_WOFF2
    };
    // SAFETY: data stays borrowed until the stream and factory are released.
    // On success DirectWrite keeps exactly len bytes at ptr valid until
    // ReleaseFileFragment. The checked limit keeps the slice below isize::MAX.
    unsafe {
        let factory: IDWriteFactory5 =
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED).context(fail)?;
        let stream = factory
            .UnpackFontFile(format, data.as_ptr().cast(), data.len() as u32)
            .context(fail)?;
        let len = stream.GetFileSize().context(fail)?;
        ensure!((12..=LIMIT).contains(&len), fail);
        let (mut ptr, mut key) = (std::ptr::null_mut(), std::ptr::null_mut());
        stream
            .ReadFileFragment(&mut ptr, 0, len, &mut key)
            .context(fail)?;
        let bytes = (!ptr.is_null())
            .then(|| std::slice::from_raw_parts(ptr.cast::<u8>(), len as usize).to_vec());
        stream.ReleaseFileFragment(key);
        bytes.context(fail)
    }
}
