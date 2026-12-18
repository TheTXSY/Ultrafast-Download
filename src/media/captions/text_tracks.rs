//! Read timed text, never ASS drawing commands, external fonts or XML entities.
use super::{Caption, LIMIT, MAX_CUES, cue, plain, timestamp};
use anyhow::{Result, ensure};

fn clock(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    if raw.contains(':') {
        return if raw.contains(['.', ',']) {
            timestamp(raw)
        } else {
            timestamp(&format!("{raw}.000"))
        };
    }
    let (num, factor) = if let Some(n) = raw.strip_suffix("ms") {
        (n, 1.)
    } else {
        (raw.strip_suffix('s')?, 1000.)
    };
    let n = num.parse::<f64>().ok()? * factor;
    (n.is_finite() && (0.0..=86_400_000.).contains(&n)).then(|| n.round() as u64)
}

fn ttml(input: &str, cues: &mut Vec<Caption>) -> Result<()> {
    let xml = roxmltree::Document::parse_with_options(
        input,
        roxmltree::ParsingOptions {
            nodes_limit: 60_000,
            allow_dtd: false,
            ..Default::default()
        },
    )?;
    if !xml.root_element().has_tag_name("tt") {
        return Ok(());
    }
    for block in xml.descendants().filter(|node| node.has_tag_name("p")) {
        // Relative containers and frame-count clocks need a timing model of
        // their own. Omitting them is preferable to fabricating an offset.
        if block.ancestors().skip(1).take(128).any(|n| {
            n.has_attribute("begin")
                || n.has_tag_name("p")
                || n.attribute("timeContainer") == Some("seq")
        }) || block.ancestors().nth(128).is_some()
        {
            continue;
        }
        let Some(begin) = block.attribute("begin").and_then(clock) else {
            continue;
        };
        let Some(end) = block.attribute("end").and_then(clock).or_else(|| {
            block
                .attribute("dur")
                .and_then(clock)
                .and_then(|t| begin.checked_add(t))
        }) else {
            continue;
        };
        let text = block
            .descendants()
            .filter_map(|node| {
                if node.is_text() {
                    node.text()
                } else if node.has_tag_name("br") {
                    Some("\n")
                } else {
                    None
                }
            })
            .flat_map(str::chars);
        cue(begin, end, plain(text, false), cues)?;
    }
    Ok(())
}

fn lyrics(input: &str, cues: &mut Vec<Caption>) -> Result<()> {
    let mut rows = Vec::new();
    let mut budget = LIMIT;
    for line in input.lines() {
        let mut times = Vec::new();
        let mut rest = line.trim_start();
        while let Some((key, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            if let Some(stamp) = clock(key).filter(|_| key.contains(':')) {
                ensure!(times.len() < 32, "字幕条目过多");
                times.push(stamp);
            }
            rest = tail;
        }
        if times.is_empty() {
            continue;
        }
        let text = plain(rest.chars(), false);
        for at in times {
            ensure!(
                rows.len() < MAX_CUES && text.len() <= budget,
                "字幕条目过多"
            );
            budget -= text.len();
            rows.push((at, text.clone()));
        }
    }
    rows.sort_by_key(|row| row.0);
    // Empty lines still end the previous lyric. Use a short default for the last line.
    let mut next = None;
    let mut previous = None;
    for (begin, line) in rows.into_iter().rev() {
        if previous.is_some_and(|at| at != begin) {
            next = previous;
        }
        cue(begin, next.unwrap_or(begin + 5000), line, cues)?;
        previous = Some(begin);
    }
    Ok(())
}

// Only read known timed-text fields. Ordinary JSON attachments stay data files,
// and links or extra fields in the transcript never trigger network activity.
fn transcript(input: &str, cues: &mut Vec<Caption>) -> Result<()> {
    use serde::Deserialize;
    #[derive(Deserialize)]
    struct Track {
        #[serde(default, alias = "segments")]
        body: Vec<Line>,
        #[serde(default)]
        events: Vec<Event>,
    }
    #[derive(Deserialize)]
    struct Line {
        #[serde(alias = "start")]
        from: f64,
        #[serde(alias = "end")]
        to: f64,
        #[serde(alias = "text")]
        content: String,
    }
    #[derive(Deserialize)]
    struct Event {
        #[serde(rename = "tStartMs")]
        at: Option<u64>,
        #[serde(rename = "dDurationMs")]
        duration: Option<u64>,
        #[serde(default)]
        segs: Vec<Word>,
    }
    #[derive(Deserialize)]
    struct Word {
        #[serde(default)]
        utf8: String,
    }
    ensure!(input.matches('{').count() <= MAX_CUES * 6, "字幕条目过多");
    let track: Track = serde_json::from_str(input)?;
    ensure!(
        track.events.len() + track.body.len() <= MAX_CUES,
        "字幕条目过多"
    );
    for line in track.body {
        if line.from >= 0. && line.to > line.from && line.to <= 86400. {
            cue(
                (line.from * 1000.).round() as u64,
                (line.to * 1000.).round() as u64,
                plain(line.content.chars(), false),
                cues,
            )?;
        }
    }
    for event in track.events {
        if let (Some(at), Some(duration)) = (event.at, event.duration)
            && let Some(end) = at.checked_add(duration)
        {
            let chars = event.segs.iter().flat_map(|word| word.utf8.chars());
            cue(at, end, plain(chars, false), cues)?;
        }
    }
    Ok(())
}

pub(super) fn read(input: &str, cues: &mut Vec<Caption>) -> Result<()> {
    if input.trim_start().starts_with('{') {
        return transcript(input, cues);
    }
    if input.trim_start().starts_with('<') {
        return ttml(input, cues);
    }
    if input
        .lines()
        .any(|s| s.trim_start().starts_with("Dialogue:"))
    {
        for line in input.lines() {
            let Some(row) = line.trim_start().strip_prefix("Dialogue:") else {
                continue;
            };
            let fields: Vec<_> = row.splitn(10, ',').collect();
            if fields.len() != 10 || fields[9].contains(r"\p1") {
                continue;
            }
            let (Some(start), Some(end)) = (clock(fields[1]), clock(fields[2])) else {
                continue;
            };
            cue(start, end, plain(fields[9].chars(), true), cues)?;
        }
    } else if input.trim_start().starts_with('[') {
        lyrics(input, cues)?;
    } else {
        for part in input.split("\n\n") {
            let mut lines = part.trim().lines();
            let Some((a, b)) = lines.next().and_then(|s| s.split_once(',')) else {
                continue;
            };
            let (Some(start), Some(end)) = (clock(a), clock(b)) else {
                continue;
            };
            let chars = lines.flat_map(|line| line.chars().chain(std::iter::once('\n')));
            cue(start, end, plain(chars, false), cues)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{parse, trim};
    #[test]
    fn timed_text_without_a_renderer() {
        for fixture in [
            r#"{"body":[{"from":8.0,"to":10.0,"content":"<b>mer</b>"}]}"#,
            r#"{"segments":[{"start":8,"end":10,"text":"mer"}]}"#,
            r#"{"events":[{},{"tStartMs":8000,"dDurationMs":2000,"segs":[{"utf8":"me"},{"utf8":"r"}]}]}"#,
            "0:00:08.000,0:00:10.000\nmer\n",
            "[Events]\nDialogue: 0,0:00:08.00,0:00:10.00,Default,,0,0,0,,{\\b1}mer",
            "[00:08.00]mer\n[00:10.000]\n",
            "<tt xmlns='http://www.w3.org/ns/ttml'><body><p begin='8000ms' dur='2s'><span>mer</span></p></body></tt>",
        ] {
            let cues = parse(fixture.as_bytes()).unwrap();
            assert_eq!(
                trim(&cues, 9., 11.).unwrap(),
                "1\n00:00:00,000 --> 00:00:01,000\nmer\n\n"
            );
        }
        let wide: Vec<u8> = "\u{feff}[00:01.55]光\n[00:02.000]"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(parse(&wide).unwrap()[0].text, "光");
        assert!(parse(b"<!DOCTYPE tt [<!ENTITY ext 'external'>]><tt><p begin='1s' end='2s'>&ext;</p></tt>").is_err());
    }
}
