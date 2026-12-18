//! In an fMP4 initialization segment an empty lead-in may be followed by an
//! open-ended media edit. A flat MP4 must give that last edit a real duration.
//! Only finalize this specific pair on our private mux output. Never modify
//! source data, move boxes or change a sample's position or timestamp.
use super::{
    MAX_METADATA, ensure_regular_file,
    index::{fields, long, one},
    number, span,
};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

fn word_size(data: &[u8]) -> Result<usize> {
    match data.first() {
        Some(0) => Ok(4),
        Some(1) => Ok(8),
        _ => anyhow::bail!("unsupported MP4 timing version"),
    }
}

fn ticks(data: &[u8], pos: usize, size: usize) -> Result<u64> {
    if size == 8 {
        long(data, pos)
    } else {
        number(data, pos).map(u64::from)
    }
}

fn set_ticks(data: &mut [u8], pos: usize, size: usize, value: u64) -> Result<()> {
    let out = data
        .get_mut(pos..pos + size)
        .context("truncated MP4 timing field")?;
    if size == 8 {
        out.copy_from_slice(&value.to_be_bytes());
    } else {
        out.copy_from_slice(&u32::try_from(value)?.to_be_bytes());
    }
    Ok(())
}

pub(super) struct Tail {
    delay: u64,
    trim: u64,
    offset: usize,
    size: usize,
}

pub(super) fn open_tail(list: &[u8]) -> Result<Option<Tail>> {
    if number(list, 4)? != 2 {
        return Ok(None);
    }
    let size = word_size(list)?;
    let offset = 8 + 2 * size + 4;
    let delay = ticks(list, 8, size)?;
    let trim = ticks(list, offset + size, size)?;
    let empty = if size == 8 {
        u64::MAX
    } else {
        u64::from(u32::MAX)
    };
    if ticks(list, 8 + size, size)? != empty
        || trim > empty / 2
        || ticks(list, offset, size)? != 0
        || number(list, offset - 4)? != 0x10000
        || number(list, offset + size * 2)? != 0x10000
    {
        return Ok(None);
    }
    Ok(Some(Tail {
        delay,
        trim,
        offset,
        size,
    }))
}

fn field<'a>(data: &'a mut [u8], tag: &[u8; 4]) -> Result<&'a mut [u8]> {
    let mut positions = fields(data, tag)?;
    ensure!(positions.len() == 1, "missing or ambiguous timing field");
    Ok(&mut data[positions.pop().unwrap()])
}

fn clock(data: &[u8]) -> Result<(u64, u64)> {
    let size = word_size(data)?;
    let rate = u64::from(number(data, 4 + size * 2)?);
    ensure!(rate > 0, "invalid movie clock");
    Ok((rate, ticks(data, 8 + size * 2, size)?))
}

fn finalize_edits(movie: &mut [u8]) -> Result<bool> {
    let (rate, mut total) = clock(one(movie, b"mvhd")?)?;
    let mut changed = false;
    for range in fields(movie, b"trak")? {
        let track = &mut movie[range];
        if fields(track, b"edts")?.is_empty() {
            continue;
        }
        let (scale, duration) = clock(one(one(track, b"mdia")?, b"mdhd")?)?;
        let edit = field(field(track, b"edts")?, b"elst")?;
        let Some(tail) = open_tail(edit)? else {
            continue;
        };
        let media = duration
            .checked_sub(tail.trim)
            .context("MP4 edit beyond track end")?;
        let length = u64::try_from(
            (u128::from(media) * u128::from(rate) + u128::from(scale / 2)) / u128::from(scale),
        )?;
        ensure!(length > 0, "empty media edit");
        set_ticks(edit, tail.offset, tail.size, length)?;
        let end = length
            .checked_add(tail.delay)
            .context("movie length overflow")?;
        let header = field(track, b"tkhd")?;
        let size = word_size(header)?;
        set_ticks(header, 12 + 2 * size, size, end)?;
        total = total.max(end);
        changed = true;
    }
    if changed {
        let header = field(movie, b"mvhd")?;
        let size = word_size(header)?;
        set_ticks(header, 8 + 2 * size, size, total)?;
    }
    Ok(changed)
}

pub(super) fn finalize(path: &Path) -> Result<()> {
    ensure_regular_file(path)?;
    let mut file = File::options().read(true).write(true).open(path)?;
    let end = file.metadata()?.len();
    let mut pos = 0;
    for _ in 0..64 {
        let mut header = [0; 16];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut header[..8])?;
        if number(&header, 0)? == 1 {
            file.read_exact(&mut header[8..])?;
        }
        let (len, head) = span(&header, end - pos)?;
        if &header[4..8] == b"moov" {
            ensure!(len <= MAX_METADATA, "MP4 metadata exceeds limit");
            let mut movie = vec![0; len as usize - head];
            file.read_exact(&mut movie)?;
            if finalize_edits(&mut movie)? {
                file.seek(SeekFrom::Start(pos + head as u64))?;
                file.write_all(&movie)?;
                file.flush()?;
            }
            return Ok(());
        }
        pos += len;
    }
    anyhow::bail!("mux output missing movie header")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [&((data.len() + 8) as u32).to_be_bytes()[..], name, data].concat()
    }

    #[test]
    fn open_edits_keep_lead_and_use_movie_units_exactly_once() -> Result<()> {
        for size in [4, 8] {
            let header = |len: usize| {
                let mut bytes = vec![0; len];
                bytes[0] = u8::from(size == 8);
                bytes
            };
            let mut movie = header(8 + 3 * size);
            let mut media = movie.clone();
            set_ticks(&mut movie, 4 + size * 2, 4, 1_000)?;
            set_ticks(&mut media, 4 + size * 2, 4, 48_000)?;
            set_ticks(&mut media, 8 + size * 2, size, 48_000 * 5 + 1024)?;
            let offset = 12 + 2 * size;
            let mut edit = header(offset + size * 2 + 4);
            set_ticks(&mut edit, 4, 4, 2)?;
            set_ticks(&mut edit, 8, size, 30)?;
            edit[8 + size..8 + 2 * size].fill(255);
            set_ticks(&mut edit, offset - 4, 4, 0x10000)?;
            set_ticks(&mut edit, offset + size, size, 1024)?;
            set_ticks(&mut edit, offset + size * 2, 4, 0x10000)?;
            let track = [
                atom(b"tkhd", &header(12 + 3 * size)),
                atom(b"edts", &atom(b"elst", &edit)),
                atom(b"mdia", &atom(b"mdhd", &media)),
            ]
            .concat();
            let mut buf = [atom(b"mvhd", &movie), atom(b"trak", &track)].concat();
            let before = buf.len();
            assert!(finalize_edits(&mut buf)?);
            assert_eq!(buf.len(), before);
            assert_eq!(clock(one(&buf, b"mvhd")?)?, (1000, 5030));
            let fixed = one(&buf, b"trak")?;
            assert_eq!(ticks(one(fixed, b"tkhd")?, 12 + size * 2, size)?, 5030);
            set_ticks(&mut edit, offset, size, 5000)?;
            assert_eq!(one(one(fixed, b"edts")?, b"elst")?, edit);
            assert!(!finalize_edits(&mut buf)?);
        }
        Ok(())
    }
}
