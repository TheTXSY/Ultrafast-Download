//! Plain text only. No HTML renderer, font attachments or user-supplied filter expressions.
use super::{
    MediaPreview, PREVIEW_TOOLS, add_input, capture, command, executable, media_args, push,
};
use anyhow::{Context, Result, ensure};
use std::{fmt::Write, path::Path, time::Duration};

mod text_tracks;

const LIMIT: usize = 2 * 1024 * 1024;
const MAX_CUES: usize = 20_000;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Caption {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn timestamp(value: &str) -> Option<u64> {
    let (hms, fraction) = value.split_once(['.', ','])?;
    let mut parts = hms.rsplit(':');
    let mut next = || {
        let s = parts.next()?;
        (s.len() <= 2 && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse::<u64>().ok())?
    };
    let seconds = next()?;
    let minutes = next()?;
    let hours = if hms.matches(':').count() == 1 {
        0
    } else {
        next()?
    };
    if parts.next().is_some()
        || seconds >= 60
        || minutes >= 60
        || !(1..=3).contains(&fraction.len())
        || !fraction.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let ms = fraction.parse::<u64>().ok()? * 10_u64.pow(3 - fraction.len() as u32);
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + ms)
}

fn cue(start: u64, end: u64, text: String, cues: &mut Vec<Caption>) -> Result<()> {
    if start < end && start < 86_400_000 && !text.is_empty() {
        ensure!(cues.len() < MAX_CUES, "字幕条目过多");
        cues.push(Caption {
            start: start as f64 / 1000.,
            end: end.min(86_400_000) as f64 / 1000.,
            text,
        });
    }
    Ok(())
}

fn plain(chars: impl Iterator<Item = char>, ass: bool) -> String {
    let mut text = String::new();
    let mut close = None;
    for ch in chars {
        if text.len() >= 4096 {
            break;
        }
        match ch {
            _ if Some(ch) == close => close = None,
            _ if close.is_some() => (),
            '<' => close = Some('>'),
            '{' if ass => close = Some('}'),
            _ if ch == '\n' || !ch.is_control() => text.push(ch),
            _ => (),
        }
    }
    let text = text.trim().replace("&nbsp;", " ").replace("&amp;", "&");
    if ass {
        text.replace("\\N", "\n")
            .replace("\\n", "\n")
            .replace("\\h", " ")
    } else {
        text
    }
}

fn parse(data: &[u8]) -> Result<Vec<Caption>> {
    ensure!(data.len() <= LIMIT, "字幕文件过大");
    let (encoding, skip) = encoding_rs::Encoding::for_bom(data).unwrap_or((encoding_rs::UTF_8, 0));
    let decoded = encoding
        .decode_without_bom_handling_and_without_replacement(&data[skip..])
        .context("字幕编码不受支持")?;
    let input = decoded.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    if input.trim_start().starts_with(['<', '{'])
        || !input.contains("-->") && !input.starts_with("WEBVTT")
    {
        text_tracks::read(&input, &mut cues)?;
        cues.sort_by(|a, b| a.start.total_cmp(&b.start));
        return Ok(cues);
    }
    for block in input.split("\n\n") {
        let mut lines = block.trim().lines();
        let Some(first) = lines.next() else { continue };
        if first.starts_with("NOTE ") || matches!(first, "NOTE" | "STYLE" | "REGION") {
            continue;
        }
        let timing = if first.contains("-->") {
            first
        } else {
            lines.next().unwrap_or("")
        };
        let Some((from, to)) = timing.split_once("-->") else {
            continue;
        };
        let Some(start) = timestamp(from.trim()) else {
            continue;
        };
        let Some(end) = timestamp(to.split_whitespace().next().unwrap_or("")) else {
            continue;
        };
        let chars = lines.flat_map(|line| line.chars().chain(std::iter::once('\n')));
        cue(start, end, plain(chars, false), &mut cues)?;
    }
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(cues)
}

fn stamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn trim(cues: &[Caption], start: f64, end: f64) -> Result<String> {
    let mut out = String::new();
    let mut count = 0;
    for cue in cues {
        if cue.start >= end {
            break;
        }
        if cue.end <= start {
            continue;
        }
        let begin = ((cue.start.max(start) - start) * 1000.).round() as u64;
        let finish = ((cue.end.min(end) - start) * 1000.).round() as u64;
        if begin >= finish {
            continue;
        }
        count += 1;
        writeln!(
            out,
            "{count}\n{} --> {}\n{}\n",
            stamp(begin),
            stamp(finish),
            cue.text
        )?;
    }
    ensure!(count > 0, "所选片段中没有字幕");
    Ok(out)
}

async fn sidecar(path: &Path) -> Result<Option<Vec<Caption>>> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await?.take(LIMIT as u64 + 1);
    let mut first = [0; 512];
    let count = file.read(&mut first).await?;
    if first[..count].contains(&0) && encoding_rs::Encoding::for_bom(&first[..count]).is_none() {
        return Ok(None);
    }
    let mut bytes = first[..count].to_vec();
    file.read_to_end(&mut bytes).await?;
    Ok(Some(parse(&bytes)?))
}

pub(super) async fn export(
    store: &crate::Store,
    path: &Path,
    output: &Path,
    start: f64,
    end: f64,
) -> Result<()> {
    let cues = match sidecar(path).await? {
        Some(cues) => cues,
        None => embedded(store, path).await?,
    };
    let out = trim(&cues, start, end)?;
    if output.exists() {
        crate::storage::ensure_regular_file(output)?;
    }
    tokio::fs::write(output, out).await?;
    Ok(())
}

async fn embedded(store: &crate::Store, path: &Path) -> Result<Vec<Caption>> {
    let ffmpeg = executable(store, "ffmpeg").await?;
    let mut args = media_args();
    add_input(&mut args, path);
    push(
        &mut args,
        ["-map", "0:s:0", "-c:s", "srt", "-f", "srt", "pipe:1"],
    );
    let output = tokio::time::timeout(
        Duration::from_secs(25),
        capture(command(&ffmpeg).args(args), LIMIT as u64),
    )
    .await??;
    ensure!(output.status.success(), "未找到可读取的文字字幕");
    parse(&output.stdout)
}

pub(crate) async fn read_sidecar(path: &Path) -> Result<Vec<Caption>> {
    let cues = sidecar(path).await?.context("请选择受支持的文字字幕文件")?;
    ensure!(!cues.is_empty(), "未找到可读取的文字字幕");
    Ok(cues)
}

impl MediaPreview {
    pub async fn captions(&self) -> Result<Vec<Caption>> {
        let _permit = PREVIEW_TOOLS.acquire().await?;
        self.check_input()?;
        let result = embedded(&self.store, self.input.path()).await?;
        self.check_input()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_webvtt_srt_clamps_and_retimes_overlaps() -> Result<()> {
        let cues = parse("\u{feff}WEBVTT\r\n\r\nNOTE ignore\r\n00:01.000 --> 00:10.000\r\nbad\r\n\r\na\r\n00:01.200 --> 00:03.500 align:start\r\n<i>一</i>\r\n二\r\n\r\n3\r\n00:00:03,200 --> 00:00:08,000\r\nFin\r\n".as_bytes())?;
        assert_eq!(
            trim(&cues, 2., 4.)?,
            "1\n00:00:00,000 --> 00:00:01,500\n一\n二\n\n2\n00:00:01,200 --> 00:00:02,000\nFin\n\n"
        );
        assert!(trim(&cues, 8., 9.).is_err());
        assert!(timestamp("00:01:60.000").is_none());
        assert!(timestamp("1:2:3:4.00").is_none());
        assert!(parse(b"00:00.999 --> 00:00.999\nbad").unwrap().is_empty());
        Ok(())
    }
}
