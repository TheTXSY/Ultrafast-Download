//! Read a bounded ZIP32 directory and only the chosen member. No archive
//! path ever becomes a filesystem path. Delivery still checks the actual file.
use super::{focus::SourceView, *};
use crate::{Asset, Engine, storage::safe_filename};
use serde_json::{Value, json};
use std::io::Read;

const UNSUPPORTED: &str = "无法按需读取这个 ZIP，请下载完整文件。";
const CHANGED: &str = "压缩包已变化，请重新选择文件。";
const LIMIT: u64 = 12 * 1024 * 1024;
static SLOT: Semaphore = Semaphore::const_new(1);
struct Member {
    key: String,
    name: String,
    offset: u64,
    packed: u64,
    size: u64,
    method: u16,
    flags: u16,
    crc: u32,
}

fn word(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}
fn dword(data: &[u8], offset: usize) -> u32 {
    u32::from(word(data, offset)) | (u32::from(word(data, offset + 2)) << 16)
}
fn directory(data: &[u8], count: usize, limit: u64, identity: &str) -> Result<Vec<Member>> {
    let mut cursor = data;
    let mut members = Vec::new();
    let mut names = std::collections::HashSet::new();
    for i in 0..count {
        ensure!(
            cursor.len() >= 46 && cursor.starts_with(b"PK\x01\x02"),
            UNSUPPORTED
        );
        let n = word(cursor, 28) as usize;
        let len = 46 + n + word(cursor, 30) as usize + word(cursor, 32) as usize;
        ensure!(len <= cursor.len() && word(cursor, 34) == 0, UNSUPPORTED);
        let record = &cursor[..len];
        cursor = &cursor[len..];
        let Ok(name) = std::str::from_utf8(&record[46..46 + n]) else {
            continue;
        };
        let packed = u64::from(dword(record, 20));
        let size = u64::from(dword(record, 24));
        let method = word(record, 10);
        let flags = word(record, 8);
        let offset = u64::from(dword(record, 42));
        let mode = dword(record, 38) >> 16;
        if n > 512
            || !matches!(method, 0 | 8)
            || flags & !0x080e != 0
            || !matches!(mode & 0xf000, 0 | 0x8000)
            || packed == 0
            || packed > LIMIT
            || size == 0
            || size > 32 * 1024 * 1024
            || size > packed * 128
            || offset + 30 + n as u64 + packed > limit
            || name
                .split('/')
                .any(|s| s.is_empty() || s != safe_filename(s))
            || name
                .chars()
                .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        {
            continue;
        }
        ensure!(names.insert(name), UNSUPPORTED);
        members.push(Member {
            name: name.into(),
            key: sha256(format!("{identity}:{i}").as_bytes()),
            offset,
            packed,
            size,
            method,
            flags,
            crc: dword(record, 16),
        });
    }
    ensure!(cursor.is_empty() && !members.is_empty(), UNSUPPORTED);
    Ok(members)
}

async fn catalog(view: &SourceView<'_>) -> Result<(Vec<Member>, u64)> {
    ensure!(view.total < u32::MAX as u64, UNSUPPORTED);
    let from = view.total.saturating_sub(65557);
    let tail = view.read(from..view.total).await?;
    let end = (0..=tail.len() - 22)
        .rev()
        .find(|&i| {
            tail[i..].starts_with(b"PK\x05\x06")
                && i + 22 + word(&tail, i + 20) as usize == tail.len()
        })
        .context(UNSUPPORTED)?;
    let e = &tail[end..];
    let count = word(e, 10);
    let size = u64::from(dword(e, 12));
    let pos = u64::from(dword(e, 16));
    ensure!(
        dword(e, 4) == 0
            && word(e, 8) == count
            && (1..=2048).contains(&count)
            && (46..=2 * 1024 * 1024).contains(&size)
            && pos + size == from + end as u64,
        UNSUPPORTED
    );
    let mut data = if pos < from {
        view.read(pos..from).await?
    } else {
        Vec::new()
    };
    data.extend_from_slice(&tail[pos.saturating_sub(from) as usize..end]);
    let id = sha256(
        format!(
            "{}\n{}\n{}\n{}",
            view.url,
            view.etag,
            view.total,
            sha256(&data)
        )
        .as_bytes(),
    );
    Ok((directory(&data, count as usize, pos, &id)?, pos))
}

impl Engine {
    pub async fn zip_list(
        &self,
        asset: &Asset,
        private: bool,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        self.store().require_consent()?;
        ensure!(
            asset.sha256.is_none()
                && matches!(asset.url.scheme(), "http" | "https")
                && matches!(asset.kind, crate::AssetKind::File),
            UNSUPPORTED
        );
        crate::net::validate_url(&asset.url, private)?;
        let _slot = operation(cancel, SLOT.acquire()).await??;
        let (view, _) = self
            .zip_transfer()
            .indexed(&asset.url, private, cancel)
            .await?
            .context(UNSUPPORTED)?;
        let (members, _) = catalog(&view).await?;
        Ok(Value::Array(
            members
                .iter()
                .map(|m| json!({"name":m.name,"key":m.key,"size":m.size}))
                .collect(),
        ))
    }
}

impl Transfer {
    pub(crate) async fn zip_extract(
        &self,
        request: &DownloadRequest,
        key: &str,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<u64> {
        let _slot = operation(cancel, SLOT.acquire()).await??;
        let (view, _) = self
            .indexed(&request.source, request.allow_private, cancel)
            .await?
            .context(UNSUPPORTED)?;
        let (members, directory) = catalog(&view).await?;
        let m = members
            .into_iter()
            .find(|entry| entry.key == key)
            .context(CHANGED)?;
        ensure!(
            request.max_bytes.is_none_or(|b| m.size <= b),
            "the file exceeds the download byte limit"
        );
        let leaf = m.name.rsplit('/').next().context(UNSUPPORTED)?;
        ensure!(
            request.destination.extension() == Path::new(leaf).extension(),
            CHANGED
        );
        let header = view.read(m.offset..m.offset + 30).await?;
        ensure!(
            header.starts_with(b"PK\x03\x04")
                && word(&header, 6) == m.flags
                && word(&header, 8) == m.method
                && word(&header, 26) as usize == m.name.len(),
            CHANGED
        );
        let start = m.offset + 30;
        let payload = start + m.name.len() as u64 + u64::from(word(&header, 28));
        ensure!(payload + m.packed <= directory, UNSUPPORTED);
        ensure!(
            view.read(start..start + m.name.len() as u64).await? == m.name.as_bytes(),
            CHANGED
        );
        let data = view.read(payload..payload + m.packed).await?;
        let bytes = tokio::task::spawn_blocking(move || -> Result<_> {
            let bytes = if m.method == 0 {
                data
            } else {
                let mut decoder = flate2::read::DeflateDecoder::new(&data[..]);
                let mut out = Vec::with_capacity(m.size as usize);
                decoder.by_ref().take(m.size + 1).read_to_end(&mut out)?;
                ensure!(decoder.total_in() == m.packed, CHANGED);
                out
            };
            let mut crc = flate2::Crc::new();
            crc.update(&bytes);
            ensure!(bytes.len() as u64 == m.size && crc.sum() == m.crc, CHANGED);
            Ok(bytes)
        })
        .await??;
        ensure!(!cancel.is_cancelled(), "download paused");
        let work = tempfile::tempdir_in(path.parent().context(UNSUPPORTED)?)?;
        let temp = work.path().join("member");
        fs::write(&temp, &bytes).await?;
        if path.exists() {
            ensure_regular_file(path)?;
        }
        fs::rename(&temp, path).await?;
        Ok(bytes.len() as u64)
    }
}
