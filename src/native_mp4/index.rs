//! Bounded sample-table projection for ordinary, self-contained MP4 files.
//! The decoder only ever sees a compact file remuxed from validated sample ranges.
use super::{Profile, number, span};
use crate::media::Window;
use anyhow::{Context, Result, ensure};
use mp4forge::mux::{
    MuxFileConfig, MuxInterleavePolicy, MuxStagedMediaItem, MuxTrackConfig,
    plan_staged_media_items, write_mp4_mux,
};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Write},
    ops::Range,
    path::Path,
};

pub(crate) struct Selection {
    pub range: Range<u64>,
    scale: u32,
    pub window: Window,
    tracks: Vec<MuxTrackConfig>,
    samples: Vec<Sample>,
}

struct Sample {
    pos: u64,
    len: u32,
    track: u32,
    clock: u64,
    span: u32,
    composition: i32,
    sync: bool,
}

impl Selection {
    pub fn write(self, input: &Path, output: &Path) -> Result<Window> {
        let mut f = BufWriter::new(File::create_new(output)?);
        let mut source = [BufReader::new(File::open(input)?)];
        let items = self
            .samples
            .into_iter()
            .map(|s| {
                MuxStagedMediaItem::new(
                    0,
                    s.track,
                    s.clock,
                    s.span,
                    s.pos - self.range.start,
                    s.len,
                )
                .with_sync_sample(s.sync)
                .with_composition_time_offset(s.composition)
            })
            .collect();
        let plan = plan_staged_media_items(items, MuxInterleavePolicy::DecodeTime)?;
        write_mp4_mux(
            &mut source,
            &mut f,
            &MuxFileConfig::new(self.scale),
            &self.tracks,
            &plan,
        )?;
        f.flush()?;
        Ok(self.window)
    }
}

pub(super) fn fields(data: &[u8], name: &[u8; 4]) -> Result<Vec<Range<usize>>> {
    let mut matches = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        let rest = &data[pos..];
        let (size, n) = span(rest, rest.len() as u64)?;
        if &rest[4..8] == name {
            ensure!(matches.len() < 8, "too many matching MP4 boxes");
            matches.push(pos + n..pos + size as usize);
        }
        pos += size as usize;
    }
    Ok(matches)
}

fn children<'a>(data: &'a [u8], name: &[u8; 4]) -> Result<Vec<&'a [u8]>> {
    Ok(fields(data, name)?
        .into_iter()
        .map(|range| &data[range])
        .collect())
}

pub(super) fn one<'a>(data: &'a [u8], name: &[u8; 4]) -> Result<&'a [u8]> {
    optional(data, name)?.context("missing MP4 field")
}

fn optional<'a>(data: &'a [u8], name: &[u8; 4]) -> Result<Option<&'a [u8]>> {
    let mut fields = fields(data, name)?;
    ensure!(fields.len() <= 1, "duplicate MP4 field");
    Ok(fields.pop().map(|range| &data[range]))
}

pub(super) fn long(data: &[u8], pos: usize) -> Result<u64> {
    Ok(u64::from_be_bytes(
        data.get(pos..pos + 8)
            .context("truncated MP4 index")?
            .try_into()?,
    ))
}

fn field16(data: &[u8], pos: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(
        data.get(pos..pos + 2)
            .context("truncated MP4 field")?
            .try_into()?,
    ))
}

fn entries(data: &[u8], size: usize) -> Result<usize> {
    let n = number(data, 4)? as usize;
    ensure!(
        n > 0 && n <= super::MAX_SAMPLES as usize && data.len() == 8 + n * size,
        "invalid MP4 index length"
    );
    Ok(n)
}

// Iterate run-length tables directly rather than expanding hours of timestamps.
struct Runs<'a> {
    table: &'a [u8],
    left: u32,
    value: u32,
}
impl<'a> Runs<'a> {
    fn new(table: &'a [u8], samples: usize) -> Result<Self> {
        entries(table, 8)?;
        let mut remaining = samples;
        for row in table[8..].as_chunks::<8>().0 {
            let count = number(row, 0)? as usize;
            ensure!(count > 0 && count <= remaining, "invalid MP4 time run");
            remaining -= count;
        }
        ensure!(remaining == 0, "incomplete MP4 time table");
        Ok(Self {
            table: &table[8..],
            left: 0,
            value: 0,
        })
    }
    fn next(&mut self) -> Result<u32> {
        if self.left == 0 {
            self.left = number(self.table, 0)?;
            self.value = number(self.table, 4)?;
            self.table = &self.table[8..];
        }
        self.left -= 1;
        Ok(self.value)
    }
}

// Verify the whole run table before making a partial request. A broken rule
// past the requested interval must not make a truncated prefix look reliable.
fn chunk_rules(table: &[u8], chunks: usize, samples: usize) -> Result<&[u8]> {
    entries(table, 12)?;
    let rules = &table[8..];
    ensure!(number(rules, 0)? == 1, "missing initial chunk");
    let mut remaining = samples;
    for (index, row) in rules.as_chunks::<12>().0.iter().enumerate() {
        let start = number(row, 0)? as usize;
        let count = number(row, 4)? as usize;
        let at = (index + 1) * 12;
        let end = if at == rules.len() {
            chunks + 1
        } else {
            number(rules, at)? as usize
        };
        ensure!(
            end > start && end <= chunks + 1 && count > 0 && number(row, 8)? == 1,
            "invalid chunk rule"
        );
        let run = count
            .checked_mul(end - start)
            .context("chunk count overflow")?;
        remaining = remaining.checked_sub(run).context("invalid sample count")?;
    }
    ensure!(remaining == 0, "incomplete chunk table");
    Ok(rules)
}

fn edit(trak: &[u8]) -> Result<u64> {
    let edts = children(trak, b"edts")?;
    if edts.is_empty() {
        return Ok(0);
    }
    ensure!(edts.len() == 1, "multiple edits");
    let list = one(edts[0], b"elst")?;
    ensure!(number(list, 4)? == 1, "nonlinear timeline");
    let (offset, rate) = if list[0] == 1 {
        (long(list, 16)?, 24)
    } else {
        (u64::from(number(list, 12)?), 16)
    };
    ensure!(
        offset <= i32::MAX as u64 && number(list, rate)? == 0x10000,
        "unsupported MP4 edit"
    );
    Ok(offset)
}

struct Track<'a> {
    config: MuxTrackConfig,
    table: &'a [u8],
    scale: u32,
    edit: u64,
    video: bool,
}

impl<'a> Track<'a> {
    fn parse(trak: &'a [u8]) -> Result<Self> {
        let media = one(trak, b"mdia")?;
        let meta = one(media, b"mdhd")?;
        let scale = number(
            meta,
            if *meta.first().context("short mdhd")? == 1 {
                20
            } else {
                12
            },
        )?;
        let timing = edit(trak)?;
        ensure!(
            scale > 0 && timing <= u64::from(scale) * 5,
            "unsupported time base"
        );
        let table = one(one(media, b"minf")?, b"stbl")?;
        let description = one(table, b"stsd")?;
        ensure!(number(description, 4)? == 1, "multiple sample descriptions");
        let entry = &description[8..];
        ensure!(
            entry.len() <= 256 * 1024 && number(entry, 0)? as usize == entry.len(),
            "invalid sample entry"
        );
        let video = matches!(
            entry.get(4..8),
            Some(b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"av01" | b"vp09")
        );
        let config = if video {
            MuxTrackConfig::new_video(
                1,
                scale,
                field16(entry, 32)?,
                field16(entry, 34)?,
                entry.to_vec(),
            )
        } else {
            ensure!(entry.get(4..8) == Some(b"mp4a"), "unsupported audio");
            MuxTrackConfig::new_audio(2, scale, entry.to_vec())
        };
        Ok(Self {
            config,
            table,
            scale,
            edit: timing,
            video,
        })
    }

    fn append(self, selection: &mut Selection, mdat: &Range<u64>, stop: f64) -> Result<()> {
        let t = self.table;
        let table = one(t, b"stsz")?;
        let common = number(table, 4)?;
        let n = number(table, 8)? as usize;
        ensure!(
            n > 0
                && n <= super::MAX_SAMPLES as usize
                && table.len() == if common == 0 { 12 + 4 * n } else { 12 },
            "invalid sample sizes"
        );
        let (offsets, width) = match (optional(t, b"stco")?, optional(t, b"co64")?) {
            (Some(table), None) => (table, 4),
            (None, Some(table)) => (table, 8),
            _ => anyhow::bail!("ambiguous chunk offsets"),
        };
        let chunks = entries(offsets, width)?;
        let mut rules = chunk_rules(one(t, b"stsc")?, chunks, n)?;
        let mut delta = Runs::new(one(t, b"stts")?, n)?;
        let mut ct = optional(t, b"ctts")?.map(|s| Runs::new(s, n)).transpose()?;
        let mut keys = match optional(t, b"stss")? {
            Some(v) => {
                entries(v, 4)?;
                let mut prev = 0;
                for row in v[8..].as_chunks::<4>().0 {
                    let key = number(row, 0)? as usize;
                    ensure!(key > prev && key <= n, "invalid sync sample table");
                    prev = key;
                }
                Some(&v[8..])
            }
            None => None,
        };
        let mut index = 0;
        let mut dts = 0u64;
        let mut first = None;
        let mut previous = 0;
        let anchor = selection.window.offset;
        let scale = self.scale as f64;
        let factor = selection.scale / self.scale;
        let limit = (stop * scale).ceil() as u64 + self.edit;
        let mark = (anchor * scale).round() as u64 + self.edit;
        let base = selection.samples.len();
        'chunks: for chunk in 1..=chunks {
            if rules.len() > 12 && number(rules, 12)? as usize == chunk {
                rules = &rules[12..];
            }
            let count = number(rules, 4)? as usize;
            let at = 8 + (chunk - 1) * width;
            let mut pos = if width == 8 {
                long(offsets, at)?
            } else {
                number(offsets, at)? as u64
            };
            ensure!(
                pos >= mdat.start && pos >= previous,
                "invalid chunk position"
            );
            for _ in 0..count {
                if dts >= limit {
                    break 'chunks;
                }
                let len = if common == 0 {
                    number(table, 12 + 4 * index)?
                } else {
                    common
                };
                let end = pos
                    .checked_add(u64::from(len))
                    .context("invalid MP4 extent")?;
                ensure!(len > 0 && end <= mdat.end, "sample outside media data");
                index += 1;
                let key = if let Some(ref mut pending) = keys {
                    let k = !pending.is_empty() && number(pending, 0)? as usize == index;
                    if k {
                        *pending = &pending[4..];
                    }
                    k
                } else {
                    true
                };
                let step = delta.next()?;
                ensure!(step > 0, "invalid frame duration");
                let cts = ct.as_mut().map(Runs::next).transpose()?.unwrap_or(0);
                ensure!(
                    u64::from(cts) <= u64::from(self.scale) * 5 && cts <= i32::MAX as u32,
                    "invalid composition time"
                );
                let pts = dts + u64::from(cts);
                if key && dts <= mark && pts <= mark {
                    first = Some(dts);
                    // Retain a complete GOP, including preceding reference frames.
                    selection.samples.truncate(base);
                    if self.video || base == 0 {
                        selection.window.offset = pts.saturating_sub(self.edit) as f64 / scale;
                    }
                }
                if let Some(begin) = first {
                    ensure!(selection.samples.len() < 100_000, "selection is too large");
                    selection.samples.push(Sample {
                        pos,
                        len,
                        track: self.config.track_id(),
                        clock: (dts - begin)
                            .checked_mul(u64::from(factor))
                            .context("movie timestamp overflow")?,
                        span: step
                            .checked_mul(factor)
                            .context("sample duration overflow")?,
                        composition: (cts as i32)
                            .checked_mul(i32::try_from(factor)?)
                            .context("sample offset overflow")?,
                        sync: key,
                    });
                }
                dts += u64::from(step);
                pos = end;
            }
            previous = pos;
        }
        let first = first.context("no safe seek point")?;
        let edit = (selection.window.offset * scale).round() as u64 + self.edit;
        ensure!(
            dts > edit && edit >= first && dts >= limit.min(mark),
            "no samples at selection"
        );
        selection
            .tracks
            .push(self.config.with_edit_media_time(edit - first));
        Ok(())
    }
}

pub(crate) fn select(moov: &[u8], mdat: Range<u64>, start: f64, end: f64) -> Result<Selection> {
    let mut profile = Profile::default();
    profile.metadata(moov, 0)?;
    ensure!(
        children(moov, b"mvex")?.is_empty()
            && !profile.unsupported_codec
            && (profile.audio || profile.video),
        "unsupported MP4 type"
    );
    let header = one(moov, b"mvhd")?;
    let v1 = *header.first().context("missing movie header")? == 1;
    let scale = number(header, if v1 { 20 } else { 12 })?;
    let ticks = if v1 {
        long(header, 24)?
    } else {
        number(header, 16)? as u64
    };
    let total = ticks as f64 / scale as f64;
    ensure!(
        total.is_finite() && start < total && total <= 86400.,
        "unknown movie duration"
    );
    let stop = (end + 0.35).min(total);
    let mut tracks = children(moov, b"trak")?
        .into_iter()
        .map(Track::parse)
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        (1..=2).contains(&tracks.len())
            && (tracks.len() == 1 || tracks[0].video != tracks[1].video),
        "multiple alternate tracks"
    );
    tracks.sort_by_key(|t| !t.video);
    // The muxer's staging API expresses all times in the common movie clock.
    let mut movie_scale = 1u32;
    for t in &tracks {
        let (mut a, mut b) = (movie_scale, t.scale);
        while b > 0 {
            (a, b) = (b, a % b);
        }
        movie_scale = (movie_scale / a)
            .checked_mul(t.scale)
            .context("no exact movie clock")?;
    }
    let mut plan = Selection {
        scale: movie_scale,
        tracks: Vec::new(),
        samples: Vec::new(),
        range: 0..0,
        window: Window {
            offset: start,
            total: Some(total),
            until: Some(end.min(total)),
            dash_origins: None,
        },
    };
    for track in tracks {
        track.append(&mut plan, &mdat, stop)?;
    }
    plan.samples.sort_unstable_by_key(|s| s.pos);
    let first = plan.samples.first().context("no samples")?.pos;
    let mut last = first;
    for sample in &plan.samples {
        ensure!(sample.pos >= last, "overlapping MP4 samples");
        last = sample.pos + u64::from(sample.len);
    }
    ensure!(
        last > first
            && last - first <= 256 * 1024 * 1024
            && (last - first) * 10 < (mdat.end - mdat.start) * 9,
        "range not economical"
    );
    plan.range = first..last;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(entries: &[u32]) -> Vec<u8> {
        entries.iter().copied().flat_map(u32::to_be_bytes).collect()
    }

    #[test]
    fn timing_runs_never_invent_or_drop_samples() -> Result<()> {
        let times = words(&[0, 2, 2, 40, 1, 20]);
        let mut runs = Runs::new(&times, 3)?;
        assert_eq!([runs.next()?, runs.next()?, runs.next()?], [40, 40, 20]);
        assert!(runs.next().is_err());
        assert!(Runs::new(&times, 2).is_err());
        assert!(Runs::new(&times, 4).is_err());
        assert!(Runs::new(&words(&[0, 1, 0, 40]), 1).is_err());
        for end in 0..times.len() {
            assert!(Runs::new(&times[..end], 3).is_err());
        }
        Ok(())
    }

    #[test]
    fn malformed_chunks_and_duplicate_boxes_decline_indexing() -> Result<()> {
        let table = words(&[0, 2, 1, 3, 1, 3, 2, 1]);
        chunk_rules(&table, 3, 8)?;
        for (i, value) in [
            (2, 0),
            (2, 2),
            (3, u32::MAX),
            (4, 2),
            (5, 1),
            (5, 4),
            (6, 0),
        ] {
            let mut bad = table.clone();
            bad[i * 4..i * 4 + 4].copy_from_slice(&u32::to_be_bytes(value));
            assert!(chunk_rules(&bad, 3, 8).is_err());
        }
        assert!(chunk_rules(&table, 3, 7).is_err());
        assert!(chunk_rules(&table, 3, 9).is_err());
        assert!(optional(b"\0\0\0\x08ctts\0\0\0\x08ctts", b"ctts").is_err());
        assert!(one(b"\0\0\0\x09stts", b"stts").is_err());
        Ok(())
    }
}
