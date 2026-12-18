//! Use an indexed, continuous timeline or leave the original transfer untouched.
//! A zero-length entry is an initialization segment, never a media sample.
use super::{FocusFormat, MediaAction, Segment};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Window {
    pub offset: f64,
    pub total: Option<f64>,
    pub until: Option<f64>,
    pub(crate) dash_origins: Option<[f64; 2]>,
}

impl Window {
    pub(crate) fn local_action(&self, action: &MediaAction) -> MediaAction {
        let mut local = action.clone();
        if let MediaAction::Clip { start, end, .. } | MediaAction::Focus { start, end, .. } =
            &mut local
        {
            *start = (*start - self.offset).max(0.);
            *end -= self.offset;
        }
        local
    }
}

fn duration(track: &[Segment]) -> Option<f64> {
    let mut cursor = 0.;
    let mut init = false;
    for part in track {
        let (at, end) = part.time?;
        if (at, end) == (0., 0.) && !init && cursor == 0. {
            init = true;
            continue;
        }
        if !end.is_finite() || end <= at || (cursor - at).abs() > 0.0001 || end > 86460. {
            return None;
        }
        cursor = end;
    }
    (cursor > 0.).then_some(cursor)
}

pub(super) fn select(tracks: &mut [Vec<Segment>], action: &MediaAction) -> Result<Window> {
    let Some((start, mut end, kind)) = action.selection() else {
        return Ok(Window::default());
    };
    if kind == FocusFormat::Frame {
        end = (start + 0.25).min(end);
    }
    let Some(lengths) = tracks
        .iter()
        .map(|t| duration(t))
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(Window::default());
    };
    let Some(&total) = lengths.first() else {
        return Ok(Window::default());
    };
    ensure!(start < total, "选区起点超出媒体时长");
    // Pick the latest common decode boundary. Separate tracks can have different
    // segment lengths. Never independently rebase them to two unrelated clocks.
    let mut offset = 0.;
    for part in tracks[0].iter().rev() {
        let (at, to) = part.time.unwrap();
        if to <= at || at > start {
            continue;
        }
        if tracks[1..].iter().all(|other| {
            let i = other.partition_point(|s| s.time.unwrap().0 < at - 0.001);
            other
                .get(i)
                .is_some_and(|s| (s.time.unwrap().0 - at).abs() <= 0.001)
        }) {
            offset = at;
            break;
        }
    }
    let mut audio_offset = offset;
    let mut dash_origins = None;
    let boundary = |track: &[Segment], t: f64| {
        track.iter().rev().find_map(|s| {
            let (at, to) = s.time?;
            (at <= t && t < to).then_some(at)
        })
    };
    // SegmentTimeline assigns a presentation clock even when AAC frames
    // never land on a video segment boundary. Select the audio segment that
    // covers the video boundary, retaining its pre-roll for the final mux.
    if let [video, audio] = tracks
        && let (Some(v), Some(a)) = (video[0].dash_origin, audio[0].dash_origin)
        && let Some(video_start) = boundary(video, start)
        && video_start > offset + 0.001
        && let Some(audio_start) = boundary(audio, video_start)
    {
        offset = video_start;
        audio_offset = audio_start;
        dash_origins = Some([v, a]);
    }
    let mut until = total;
    if lengths.iter().any(|len| *len <= offset) {
        return Ok(Window::default());
    }
    for (i, track) in tracks.iter_mut().enumerate() {
        let from_clock = if i == 1 { audio_offset } else { offset };
        track.retain(|s| {
            let (from, to) = s.time.unwrap();
            to == 0. || (from >= from_clock - 0.001 && from < end - 0.000_001)
        });
        if let Some((_, stop)) = track.last().and_then(|s| s.time) {
            until = until.min(stop);
        }
    }
    Ok(Window {
        offset,
        total: Some(total),
        until: Some(until),
        dash_origins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::hls_segments;
    use url::Url;
    #[test]
    fn keeps_init_range_and_rebases_without_guessing() -> Result<()> {
        let url = Url::parse("https://example.org/list.m3u8")?;
        let data = "#EXTM3U\n#EXT-X-MAP:URI=\"init\"\n#EXTINF:2,\n0\n#EXTINF:1.5,\n1\n#EXTINF:1,\n2\n#EXTINF:1,\n3\n#EXT-X-ENDLIST\n";
        let action = MediaAction::Clip {
            start: 2.1,
            end: 4.5,
            audio: false,
        };
        let mut tracks = vec![hls_segments(&url, data)?];
        let window = select(&mut tracks, &action)?;
        assert_eq!(window.offset, 2.);
        assert_eq!(window.total, Some(5.5));
        assert_eq!(
            tracks[0].iter().map(|s| s.url.path()).collect::<Vec<_>>(),
            ["/init", "/1", "/2"]
        );
        for irregular in [
            data.replace("#EXTINF:2,", ""),
            data.replace("#EXTINF:2,", "#EXT-X-DISCONTINUITY\n#EXTINF:2,"),
        ] {
            let mut tracks = vec![hls_segments(&url, &irregular)?];
            assert_eq!(select(&mut tracks, &action)?.total, None);
            assert_eq!(tracks[0].len(), 5);
        }
        Ok(())
    }
}
