//! Verify central and local ZIP metadata before probing bounded member prefixes.
use super::{
    Risk, archive_extension, directional_name, disguised_payload, expected_family,
    suspicious_double_extension,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Seek, SeekFrom},
};
use zip::read::ZipFileEntry;

pub(super) const ENTRIES_LIMIT: usize = 8192;
const ZIP_DIRECTORY_LIMIT: u64 = 16 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 8 * 1024 * 1024 * 1024;
pub(super) const PROBES: usize = 128;
pub(super) const PROBE_INPUT: u64 = 8192;
pub(super) const PROBE_OUTPUT: usize = 64;

// Bound the parser's actual reads as well as the numbers declared in the
// footer. Seeking back to an earlier record must not refill this budget.
struct IndexReader {
    file: File,
    remaining: u64,
}

impl Read for IndexReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 && !buffer.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "ZIP metadata read limit",
            ));
        }
        let limit = buffer.len().min(self.remaining as usize);
        let n = self.file.read(&mut buffer[..limit])?;
        self.remaining -= n as u64;
        Ok(n)
    }
}

impl Seek for IndexReader {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(position)
    }
}

pub(super) fn inspect_zip(mut file: File, risk: &mut Risk) -> Result<()> {
    let (entries, offset) = match zip_directory_entries(&mut file) {
        Ok(directory) => directory,
        Err(error) if error.downcast_ref::<std::io::Error>().is_some() => return Err(error),
        Err(error) => {
            risk.issues.push(error.to_string());
            return Ok(());
        }
    };
    file.seek(SeekFrom::Start(0))?;
    let config = zip::read::Config {
        archive_offset: zip::read::ArchiveOffset::Known(0),
    };
    // Allow the declared central-directory ceiling plus the ZIP64 footer,
    // comment and a small amount of read-ahead by the parser.
    let reader = IndexReader {
        file,
        remaining: ZIP_DIRECTORY_LIMIT + 256 * 1024,
    };
    let Ok(archive) = zip::ZipArchive::with_config(config, reader) else {
        risk.issues
            .push("archive directory failed validation".to_owned());
        return Ok(());
    };
    if archive.len() != entries
        || archive.central_directory_start() != offset
        || archive.has_duplicate_names()
    {
        risk.issues
            .push("archive entry count differs from its directory".to_owned());
        return Ok(());
    }
    let metadata = archive.metadata();
    let mut file = archive.into_inner().file;
    let mut order = (0..entries)
        .map(|i| metadata.entry(i).map(|e| (e.header_start(), i)))
        .collect::<zip::result::ZipResult<Vec<_>>>()?;
    order.sort_unstable();
    let mut audit = Audit::default();
    for (start, index) in order {
        let entry = metadata.entry(index)?;
        if let Err(reason) = audit.visit(&mut file, &entry, start, offset) {
            // Transient I/O faults must not be labelled as malicious content.
            if reason.downcast_ref::<std::io::Error>().is_some() {
                return Err(reason);
            }
            risk.issues.push(reason.to_string());
            break;
        }
    }
    risk.archive = crate::ArchiveInspection {
        zip_entries: Some(entries),
        sampled_entries: audit.probes,
        limited: audit.limited,
    };
    Ok(())
}

#[derive(Default)]
struct Audit {
    previous_end: u64,
    expanded: u64,
    probes: usize,
    limited: bool,
    names: HashSet<[u8; 32]>,
    scratch: Vec<u8>,
    extra_read: u64,
}

impl Audit {
    fn visit(
        &mut self,
        file: &mut File,
        entry: &ZipFileEntry<'_>,
        start: u64,
        directory: u64,
    ) -> Result<()> {
        ensure!(entry.enclosed_name().is_some(), "unsafe archive entry path");
        ensure!(
            !entry.is_symlink()
                && !entry
                    .unix_mode()
                    .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o040000 | 0o100000)),
            "压缩包包含链接或特殊文件"
        );
        let name = entry.name()?;
        let normalized = portable_name(&name)?;
        ensure!(
            self.names
                .insert(Sha256::digest(normalized.as_bytes()).into()),
            "压缩包包含指向同一位置的文件名"
        );
        self.expanded = self.expanded.saturating_add(entry.size());
        ensure!(
            self.expanded <= EXPANDED_LIMIT
                && !(entry.size() > 32 * 1024 * 1024
                    && entry.size() > entry.compressed_size().max(1).saturating_mul(1200)),
            "archive expansion exceeds safety limits"
        );

        let (data, method) = self.local_header(file, entry, start, directory)?;
        let end = data + entry.compressed_size();
        self.previous_end = if entry.flags().is_using_data_descriptor() {
            end + descriptor_len(file, entry, end, directory)?
        } else {
            end
        };

        if entry.is_dir() {
            return Ok(());
        }
        let leaf = normalized.rsplit('/').next().unwrap_or_default();
        let ext = leaf.rsplit_once('.').map_or("", |(_, ext)| ext);
        if entry.encrypted() || archive_extension(ext) || !matches!(method, 0 | 8) {
            self.limited = true;
        } else if entry.size() >= 4
            && (expected_family(ext).is_some()
                || matches!(ext, "txt" | "csv" | "rtf" | "doc" | "xls" | "ppt"))
        {
            self.probe(file, entry, data, method)?;
        }
        Ok(())
    }

    fn local_header(
        &mut self,
        file: &mut File,
        entry: &ZipFileEntry<'_>,
        start: u64,
        directory: u64,
    ) -> Result<(u64, u16)> {
        ensure!(
            start >= self.previous_end && start <= directory.saturating_sub(30) && directory >= 30,
            "压缩包条目重叠或超出数据区"
        );
        file.seek(SeekFrom::Start(start))?;
        let mut local = [0; 30];
        file.read_exact(&mut local)?;
        let flags = u16::from_le_bytes([local[6], local[7]]);
        let method = u16::from_le_bytes([local[8], local[9]]);
        let name_len = u16::from_le_bytes([local[26], local[27]]) as usize;
        let extra = u16::from_le_bytes([local[28], local[29]]) as u64;
        let raw = entry.name_raw();
        // Compare encryption and descriptor flags, but allow different UTF-8
        // flags for a central record with a non-ASCII comment.
        ensure!(
            local.starts_with(b"PK\x03\x04")
                && name_len == raw.len()
                && (flags ^ entry.flags().as_u16()) & 0x2049 == 0,
            "压缩包本地文件头与目录不一致"
        );
        let data = start + 30 + name_len as u64 + extra;
        ensure!(
            data <= directory && entry.compressed_size() <= directory - data,
            "压缩包文件名或数据边界不一致"
        );
        self.scratch.resize(name_len, 0);
        file.read_exact(&mut self.scratch)?;
        ensure!(self.scratch == raw, "压缩包文件名或数据边界不一致");

        if !entry.encrypted() {
            let compatible = match entry.compression() {
                zip::CompressionMethod::Stored => {
                    method == 0 && entry.size() == entry.compressed_size()
                }
                zip::CompressionMethod::Deflated => method == 8,
                _ => !matches!(method, 0 | 8),
            };
            ensure!(compatible, "压缩包本地文件头与目录不一致");
            if !entry.flags().is_using_data_descriptor() {
                let compressed = u32::from_le_bytes(local[18..22].try_into()?);
                let size = u32::from_le_bytes(local[22..26].try_into()?);
                ensure!(
                    local[14..18] == entry.crc32().to_le_bytes()
                        && (compressed == u32::MAX
                            || u64::from(compressed) == entry.compressed_size())
                        && (size == u32::MAX || u64::from(size) == entry.size()),
                    "压缩包本地文件头与目录不一致"
                );
                if size == u32::MAX || compressed == u32::MAX {
                    self.extra_read += extra;
                    ensure!(
                        self.extra_read <= ZIP_DIRECTORY_LIMIT,
                        "archive directory exceeds its bounds"
                    );
                    self.scratch.resize(extra as usize, 0);
                    file.read_exact(&mut self.scratch)?;
                    ensure!(
                        zip64_matches(
                            &self.scratch,
                            entry,
                            size == u32::MAX,
                            compressed == u32::MAX
                        ),
                        "压缩包本地文件头与目录不一致"
                    );
                }
            }
        }
        Ok((data, method))
    }

    fn probe(
        &mut self,
        file: &mut File,
        entry: &ZipFileEntry<'_>,
        data: u64,
        method: u16,
    ) -> Result<()> {
        if self.probes == PROBES {
            self.limited = true;
            return Ok(());
        }
        self.probes += 1;
        file.seek(SeekFrom::Start(data))?;
        let mut input = file.take(entry.compressed_size().min(PROBE_INPUT));
        let mut prefix = [0; PROBE_OUTPUT];
        let bytes = &mut prefix[..entry.size().min(PROBE_OUTPUT as u64) as usize];
        let read = if method == 8 {
            flate2::read::DeflateDecoder::new(input).read_exact(bytes)
        } else {
            input.read_exact(bytes)
        };
        if read.is_err() {
            self.limited = true;
        } else {
            ensure!(
                !disguised_payload(bytes),
                "压缩包内的可执行内容伪装成文档或媒体"
            );
            self.limited |= super::zip_magic(bytes)
                || infer::get(bytes).is_some_and(|kind| archive_extension(kind.extension()));
        }
        Ok(())
    }
}

fn portable_name(name: &str) -> Result<String> {
    ensure!(
        !name.starts_with(['/', '\\']) && name.len() <= 4096,
        "unsafe archive entry path"
    );
    let mut normalized = String::with_capacity(name.len());
    for part in name
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
    {
        ensure!(
            !part.ends_with([' ', '.'])
                && !part.chars().any(char::is_control)
                && !part.contains(':')
                && !crate::storage::reserved_filename(part)
                && !directional_name(part)
                && !suspicious_double_extension(part),
            "压缩包条目含不安全路径或伪装后缀"
        );
        if !normalized.is_empty() {
            normalized.push('/');
        }
        normalized.extend(part.chars().flat_map(char::to_lowercase));
    }
    ensure!(
        !normalized.is_empty() || name == "./",
        "unsafe archive entry path"
    );
    Ok(normalized)
}

fn zip64_matches(
    mut fields: &[u8],
    entry: &ZipFileEntry<'_>,
    size: bool,
    compressed: bool,
) -> bool {
    while let Some(header) = fields.get(..4) {
        let len = u16::from_le_bytes([header[2], header[3]]) as usize;
        let Some(data) = fields.get(4..4 + len) else {
            return false;
        };
        if header[..2] == [1, 0] {
            let mut values = data
                .as_chunks::<8>()
                .0
                .iter()
                .copied()
                .map(u64::from_le_bytes);
            return (!size || values.next() == Some(entry.size()))
                && (!compressed || values.next() == Some(entry.compressed_size()));
        }
        fields = &fields[4 + len..];
    }
    false
}

// Streaming writers place CRC and sizes after the member. Both the signature
// and the wider ZIP64 size fields are optional. Account for the whole range.
fn descriptor_len(
    file: &mut File,
    entry: &ZipFileEntry<'_>,
    end: u64,
    directory: u64,
) -> Result<u64> {
    file.seek(SeekFrom::Start(end))?;
    let mut buf = [0u8; 24];
    let bytes = &mut buf[..(directory - end).min(24) as usize];
    file.read_exact(bytes)?;
    for prefix in [4usize, 0] {
        if prefix != 0 && !bytes.starts_with(b"PK\x07\x08") {
            continue;
        }
        let data = &bytes[prefix..];
        if !data.starts_with(&entry.crc32().to_le_bytes()) {
            continue;
        }
        if data.len() >= 20
            && data[4..12] == entry.compressed_size().to_le_bytes()
            && data[12..20] == entry.size().to_le_bytes()
        {
            return Ok((prefix + 20) as u64);
        }
        if data.len() >= 12
            && u32::from_le_bytes(data[4..8].try_into()?) as u64 == entry.compressed_size()
            && u32::from_le_bytes(data[8..12].try_into()?) as u64 == entry.size()
        {
            return Ok((prefix + 12) as u64);
        }
    }
    anyhow::bail!("压缩包数据描述与目录不一致")
}

pub(super) fn zip_directory_entries(file: &mut File) -> Result<(usize, u64)> {
    let length = file.metadata()?.len();
    let tail_size = length.min(65_557) as usize;
    let mut tail = vec![0; tail_size];
    file.seek(SeekFrom::End(-(tail_size as i64)))?;
    file.read_exact(&mut tail)?;
    let (index, footer) = tail
        .windows(22)
        .enumerate()
        .rev()
        .find(|(index, footer)| {
            footer.starts_with(b"PK\x05\x06")
                && index + 22 + u16::from_le_bytes([footer[20], footer[21]]) as usize == tail_size
        })
        .context("archive directory is missing or truncated")?;
    ensure!(
        footer[4..8] == [0; 4] && footer[8..10] == footer[10..12],
        "multi-disk archive cannot be inspected"
    );
    let footer_start = length - tail_size as u64 + index as u64;
    let mut entries = u16::from_le_bytes(footer[10..12].try_into()?) as u64;
    let mut size = u32::from_le_bytes(footer[12..16].try_into()?) as u64;
    let mut offset = u32::from_le_bytes(footer[16..20].try_into()?) as u64;
    let mut directory_end = footer_start;
    if let Some(locator_offset) = footer_start.checked_sub(20) {
        let mut locator = [0; 20];
        file.seek(SeekFrom::Start(locator_offset))?;
        file.read_exact(&mut locator)?;
        if locator.starts_with(b"PK\x06\x07") {
            ensure!(
                locator[4..8] == [0; 4] && locator[16..20] == [1, 0, 0, 0],
                "multi-disk ZIP64 archive cannot be inspected"
            );
            let record_offset = u64::from_le_bytes(locator[8..16].try_into()?);
            ensure!(
                record_offset
                    .checked_add(56)
                    .is_some_and(|end| end <= locator_offset),
                "invalid ZIP64 directory boundary"
            );
            file.seek(SeekFrom::Start(record_offset))?;
            let mut record = [0; 56];
            file.read_exact(&mut record)?;
            let record_size = u64::from_le_bytes(record[4..12].try_into()?);
            ensure!(
                record.starts_with(b"PK\x06\x06")
                    && (44..=65536).contains(&record_size)
                    && record_offset.checked_add(12 + record_size) == Some(locator_offset),
                "invalid ZIP64 directory record"
            );
            ensure!(
                record[16..24] == [0; 8] && record[24..32] == record[32..40],
                "multi-disk ZIP64 archive cannot be inspected"
            );
            entries = u64::from_le_bytes(record[32..40].try_into()?);
            size = u64::from_le_bytes(record[40..48].try_into()?);
            offset = u64::from_le_bytes(record[48..56].try_into()?);
            directory_end = record_offset;
        }
    }
    ensure!(
        entries <= ENTRIES_LIMIT as u64,
        "archive contains too many entries to inspect"
    );
    ensure!(
        size <= ZIP_DIRECTORY_LIMIT
            && size >= entries * 46
            && offset
                .checked_add(size)
                .is_some_and(|end| end <= directory_end),
        "archive directory exceeds its bounds"
    );
    Ok((entries as usize, offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn stored(names: &[&str], large: bool) -> Result<Vec<u8>> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &name in names {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .large_file(large);
            z.start_file(name, options)?;
            z.write_all(b"notes")?;
        }
        Ok(z.finish()?.into_inner())
    }

    fn problems(bytes: &[u8]) -> Result<Vec<String>> {
        let mut f = tempfile::tempfile()?;
        f.write_all(bytes)?;
        let mut risk = Risk::default();
        inspect_zip(f, &mut risk)?;
        Ok(risk.issues)
    }

    #[test]
    fn index_budget_does_not_reset_when_seeking() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        file.write_all(b"12345678")?;
        let mut reader = IndexReader { file, remaining: 6 };
        reader.rewind()?;
        reader.read_exact(&mut [0; 4])?;
        reader.rewind()?;
        assert_eq!(reader.read(&mut [0; 4])?, 2);
        reader.rewind()?;
        assert!(reader.read(&mut [0]).is_err());
        Ok(())
    }

    #[test]
    fn portable_names_collisions_and_legitimate_numbered_files() -> Result<()> {
        for name in [
            "../notes",
            "dir/../file",
            "dir/Con.txt",
            "abc:stream",
            "/notes",
            "COM¹.wav",
            "name. ",
            "lecture.pdf (2).lnk",
            "photo.jp\u{200b}g.cmd",
            "a\\NUL.txt",
        ] {
            assert!(portable_name(name).is_err(), "{name:?}");
        }
        assert!(
            problems(&stored(
                &["notes.txt", "notes (2).txt", "lecture.v2.pdf"],
                false
            )?)?
            .is_empty()
        );
        for names in [
            ["A/readme.txt", "a/README.txt"],
            ["dir/n.txt", "dir/./n.txt"],
        ] {
            assert!(!problems(&stored(&names, false)?)?.is_empty(), "{names:?}");
        }
        Ok(())
    }

    #[test]
    fn signed_unsigned_and_wide_stream_descriptors_must_match_the_directory() -> Result<()> {
        for signed in [false, true] {
            for wide in [false, true] {
                let mut bytes = stored(&["notes.txt"], false)?;
                let dir = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
                bytes[6] |= 8;
                bytes[dir + 8] |= 8;
                let mut descriptor = Vec::new();
                if signed {
                    descriptor.extend_from_slice(b"PK\x07\x08");
                }
                descriptor.extend_from_slice(&bytes[14..18]);
                for pair in [&bytes[18..22], &bytes[22..26]] {
                    descriptor.extend_from_slice(pair);
                    if wide {
                        descriptor.extend_from_slice(&[0; 4]);
                    }
                }
                bytes[14..26].fill(0);
                let offset = bytes.len() - 6;
                bytes[offset..offset + 4]
                    .copy_from_slice(&((dir + descriptor.len()) as u32).to_le_bytes());
                bytes.splice(dir..dir, descriptor);
                assert!(problems(&bytes)?.is_empty(), "{signed} {wide}");
                bytes[dir + usize::from(signed) * 4] ^= 1;
                assert!(!problems(&bytes)?.is_empty(), "{signed} {wide}");
            }
        }
        Ok(())
    }

    #[test]
    fn zip64_local_sizes_must_match_and_flags_must_agree() -> Result<()> {
        let bytes = stored(&["notes.txt"], true)?;
        assert!(problems(&bytes)?.is_empty());
        assert_eq!(&bytes[18..26], &[255; 8]);
        let extra = 30 + "notes.txt".len();
        for i in [6, extra, extra + 4, extra + 12] {
            let mut bad = bytes.clone();
            bad[i] ^= 1;
            assert!(!problems(&bad)?.is_empty(), "modified byte {i}");
        }
        Ok(())
    }
}
