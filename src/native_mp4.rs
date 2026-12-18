use crate::{cancel::operation, storage::ensure_regular_file};
use anyhow::{Context, Result, bail, ensure};
use mp4forge::mux::{MuxMp4TrackSelector as Track, MuxRequest, MuxTrackSpec, mux_to_path_async};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

pub(crate) mod index;
mod timeline;
const MAX_METADATA: u64 = 48 * 1024 * 1024;
const MAX_SAMPLES: u64 = 1_500_000;

#[derive(Default)]
struct Profile {
    video: bool,
    audio: bool,
    aac: bool,
    unsupported_codec: bool,
    fragment_headers: usize,
    needs_fragment_remux: bool,
    standalone_fragments: bool,
    open_edit: bool,
    samples: u64,
    boxes: usize,
}

fn number(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        data.get(offset..offset + 4)
            .context("MP4 表截断")?
            .try_into()?,
    ))
}

pub(crate) fn span(header: &[u8], remaining: u64) -> Result<(u64, usize)> {
    let (size, head) = match number(header, 0)? {
        0 => (remaining, 8),
        1 => (
            u64::from_be_bytes(header.get(8..16).context("MP4 扩展头截断")?.try_into()?),
            16,
        ),
        n => (u64::from(n), 8),
    };
    ensure!(size >= head as u64 && size <= remaining, "MP4 边界无效");
    Ok((size, head))
}

impl Profile {
    // The muxer also supports external data references. UFD accepts only bytes in the
    // selected files and bounds sample-table expansion before handing them to the muxer.
    fn metadata(&mut self, mut data: &[u8], depth: usize) -> Result<()> {
        ensure!(depth < 10, "MP4 元数据嵌套过深");
        while !data.is_empty() {
            self.boxes += 1;
            ensure!(self.boxes <= 200_000, "MP4 元数据项过多");
            let (size, head) = span(data, data.len() as u64)?;
            let body = &data[head..size as usize];
            match &data[4..8] {
                b"trak" | b"edts" | b"mdia" | b"minf" | b"stbl" | b"dinf" | b"mvex" | b"traf" => {
                    self.metadata(body, depth + 1)?
                }
                b"elst" => self.open_edit |= timeline::open_tail(body)?.is_some(),
                b"dref" => {
                    // A full box containing exactly one self-contained 'url ' entry.
                    ensure!(
                        body == [
                            0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 12, b'u', b'r', b'l', b' ', 0, 0, 0, 1
                        ],
                        "MP4 使用了非本地媒体数据引用"
                    );
                }
                b"cmov" | b"rmra" | b"pssh" | b"senc" | b"saiz" | b"saio" => {
                    bail!("MP4 包含受保护或不支持的媒体结构")
                }
                b"stsd" => {
                    ensure!(number(body, 4)? == 1, "MP4 轨道的编码配置发生变化");
                    let entry = body.get(8..).context("MP4 缺少编码描述")?;
                    let (len, head) = span(entry, entry.len() as u64)?;
                    ensure!(
                        len == entry.len() as u64 && entry.get(head + 6..head + 8) == Some(&[0, 1]),
                        "MP4 样本引用无效"
                    );
                    match &entry[4..8] {
                        b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"av01" | b"vp09" => {
                            self.video = true
                        }
                        b"mp4a" => {
                            self.audio = true;
                            self.aac = true;
                        }
                        b"Opus" | b"alac" | b"ac-3" | b"ec-3" => self.audio = true,
                        b"encv" | b"enca" => bail!("受保护的音视频轨道"),
                        _ => self.unsupported_codec = true,
                    }
                }
                b"tfhd" => {
                    let flags = number(body, 0)?;
                    self.fragment_headers += 1;
                    // Portable concatenation requires offsets relative to this moof.
                    self.needs_fragment_remux |= flags & 0x020001 != 0x020000;
                }
                b"stsz" | b"stz2" | b"trun" => {
                    let off = if &data[4..8] == b"trun" { 4 } else { 8 };
                    self.samples += u64::from(number(body, off)?);
                    ensure!(self.samples <= MAX_SAMPLES, "MP4 样本数量超出原生合并范围");
                }
                b"stts" | b"ctts" => {
                    let count = number(body, 4)? as usize;
                    ensure!(
                        count <= MAX_SAMPLES as usize && body.len() == 8 + count * 8,
                        "MP4 时间表大小不符"
                    );
                    let mut sum = 0u64;
                    for entry in body[8..].as_chunks::<8>().0 {
                        sum += u64::from(number(entry, 0)?);
                    }
                    ensure!(sum <= MAX_SAMPLES, "MP4 时间表超出原生合并范围");
                }
                b"stco" | b"co64" | b"stsc" | b"stss" => {
                    ensure!(u64::from(number(body, 4)?) <= MAX_SAMPLES, "MP4 索引过大")
                }
                _ => (),
            }
            data = &data[size as usize..];
        }
        Ok(())
    }
}

fn profile(path: &Path, cancel: &CancellationToken) -> Result<Option<Profile>> {
    ensure_regular_file(path)?;
    let mut file = File::open(path)?;
    let end = file.metadata()?.len();
    let mut pos = 0;
    let mut budget = MAX_METADATA;
    let mut result = Profile::default();
    let mut has_movie = false;
    let mut top_count = 0;
    let mut awaiting_payload = false;
    let mut fragments = 0;
    while pos < end {
        ensure!(!cancel.is_cancelled(), "合并已取消");
        let mut header = [0u8; 16];
        if end - pos < 8 && pos == 0 {
            return Ok(None);
        }
        file.read_exact(&mut header[..8])?;
        let kind: [u8; 4] = header[4..8].try_into()?;
        if pos == 0
            && !matches!(
                &kind,
                b"ftyp" | b"styp" | b"moov" | b"free" | b"wide" | b"sidx"
            )
        {
            return Ok(None);
        }
        if number(&header, 0)? == 1 {
            file.read_exact(&mut header[8..])?;
        }
        let (len, head) = span(&header, end - pos)?;
        top_count += 1;
        ensure!(top_count <= 100_000, "MP4 分片过多");
        if (pos == 0 && &kind != b"ftyp") || (awaiting_payload && &kind != b"mdat") {
            result.needs_fragment_remux = true;
        }
        match &kind {
            b"moov" | b"moof" => {
                if &kind == b"moov" {
                    ensure!(!has_movie, "MP4 包含多个索引");
                    has_movie = true;
                }
                let bytes = len - head as u64;
                budget = budget.checked_sub(bytes).context("MP4 索引过大")?;
                let mut data = vec![0; bytes as usize];
                file.read_exact(&mut data)?;
                let headers = result.fragment_headers;
                result.metadata(&data, 0)?;
                if &kind == b"moof" {
                    fragments += 1;
                    awaiting_payload = true;
                    result.needs_fragment_remux |= !has_movie || headers == result.fragment_headers;
                }
            }
            b"mdat" => {
                result.needs_fragment_remux |= !awaiting_payload || len == head as u64;
                awaiting_payload = false;
                file.seek(SeekFrom::Start(pos + len))?;
            }
            b"pssh" => bail!("受保护的音视频轨道"),
            _ => {
                file.seek(SeekFrom::Start(pos + len))?;
            }
        }
        pos += len;
    }
    ensure!(has_movie, "MP4 缺少影片索引");
    result.standalone_fragments =
        fragments > 0 && !awaiting_payload && !result.needs_fragment_remux;
    Ok(Some(result))
}

pub(crate) async fn standalone_fragmented(path: &Path, cancel: &CancellationToken) -> Result<bool> {
    let path = path.to_owned();
    let token = cancel.clone();
    tokio::task::spawn_blocking(move || {
        Ok(profile(&path, &token)?.is_some_and(|p| {
            p.standalone_fragments && p.samples > 0 && !p.unsupported_codec && (p.video || p.audio)
        }))
    })
    .await?
}

pub(crate) async fn try_mux(
    inputs: &[PathBuf],
    output: &Path,
    audio_only: bool,
    cancel: &CancellationToken,
) -> Result<bool> {
    let files = inputs.to_vec();
    let token = cancel.clone();
    let specs =
        tokio::task::spawn_blocking(move || -> Result<Option<(Vec<MuxTrackSpec>, bool)>> {
            let mut specs = Vec::new();
            let mut open_edit = false;
            for (index, path) in files.iter().enumerate() {
                let Some(p) = profile(path, &token)? else {
                    if !audio_only
                        && inputs_without_container(path, &mut specs, index, files.len())?
                    {
                        continue;
                    }
                    return Ok(None);
                };
                if p.unsupported_codec {
                    return Ok(None);
                }
                open_edit |= p.open_edit && p.fragment_headers > 0;
                let video = !audio_only && (files.len() == 1 || index == 0);
                let audio = files.len() == 1 || index == 1;
                if audio_only && !p.aac {
                    bail!("所选文件没有兼容 AAC 音轨");
                }
                if files.len() == 2 && ((video && !p.video) || (audio && !p.audio)) {
                    return Ok(None);
                }
                if video && p.video {
                    specs.push(MuxTrackSpec::mp4(path, Track::Video));
                }
                if audio && p.audio {
                    specs.push(MuxTrackSpec::mp4(path, Track::Audio { occurrence: 1 }));
                }
            }
            Ok((!specs.is_empty()).then_some((specs, open_edit)))
        })
        .await??;
    let Some((specs, open_edit)) = specs else {
        return Ok(false);
    };
    let scratch = tempfile::tempdir_in(output.parent().context("缺少暂存目录")?)?;
    let candidate = scratch.path().join("mux.mp4");
    let request = MuxRequest::new(specs);
    let mux: std::pin::Pin<Box<dyn Future<Output = _> + Send + '_>> =
        Box::pin(mux_to_path_async(&request, &candidate));
    match operation(cancel, mux).await? {
        Ok(()) => (),
        Err(
            mp4forge::mux::MuxError::UnsupportedTrackImport { .. }
            | mp4forge::mux::MuxError::IncompatibleTrackTiming { .. },
        ) => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    ensure!(!cancel.is_cancelled(), "合并已取消");
    if open_edit {
        let file = candidate.clone();
        tokio::task::spawn_blocking(move || timeline::finalize(&file)).await??;
        ensure!(!cancel.is_cancelled(), "合并已取消");
    }
    let completed = tokio::fs::File::open(&candidate).await?;
    ensure!(completed.metadata().await?.len() > 0, "合并结果为空");
    drop(completed);
    if output.exists() {
        ensure_regular_file(output)?;
    }
    tokio::fs::rename(candidate, output).await?;
    Ok(true)
}

fn inputs_without_container(
    path: &Path,
    specs: &mut Vec<MuxTrackSpec>,
    index: usize,
    count: usize,
) -> Result<bool> {
    let mut file = File::open(path)?;
    if file.metadata()?.len() > 256 * 1024 * 1024 {
        return Ok(false);
    }
    let mut prefix = Vec::new();
    file.by_ref().take(512).read_to_end(&mut prefix)?;
    if prefix.len() >= 377 && [0, 188, 376].into_iter().all(|i| prefix[i] == 0x47) {
        if index == 0 {
            specs.push(MuxTrackSpec::selected(path, Track::Video));
        }
        if count == 1 || index == 1 {
            specs.push(MuxTrackSpec::selected(path, Track::Audio { occurrence: 1 }));
        }
        return Ok(true);
    }
    if index == 1
        && count == 2
        && prefix.starts_with(b"OggS")
        && prefix.windows(8).take(128).any(|part| part == b"OpusHead")
    {
        specs.push(MuxTrackSpec::path(path));
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_local_data_and_bounded_sample_tables() {
        let mut dref = [
            0, 0, 0, 28, b'd', b'r', b'e', b'f', 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 12, b'u', b'r',
            b'l', b' ', 0, 0, 0, 1,
        ];
        assert!(Profile::default().metadata(&dref, 0).is_ok());
        dref[27] = 0;
        assert!(Profile::default().metadata(&dref, 0).is_err());
        assert!(
            Profile::default()
                .metadata(b"\x00\x00\x00\x10trun\x00\x00\x00\x00\xff\xff\xff\xff", 0)
                .is_err()
        );
    }
}
