use crate::{
    DownloadRequest, FocusFormat, MediaAction, Performance, Store,
    cancel::operation,
    components::{capture, executable, quiet},
    net::{DOCUMENT_ENCODINGS, Http, Traffic, checked, decoded_body, retry_read, send},
    security::command,
    storage::ensure_regular_file,
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::header;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

mod nvidia;
use url::Url;

mod captions;
mod focus;
mod segments;
mod window;
pub use captions::Caption;
pub(crate) use captions::read_sidecar;
pub(crate) use window::Window;

const MAX_SEGMENTS: usize = 12_000;
const MANIFEST_LIMIT: usize = 2 * 1024 * 1024;
pub(crate) const OPENING_FRAME_UNAVAILABLE: &str =
    "开头的数据暂时无法生成预览，可在下载完成后从队列预览";
// Self-contained demuxers only. Playlists are resolved by the network layer.
const MEDIA_FORMATS: &str = concat!(
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,mpegts,mpeg,mp3,aac,flac,ogg,wav,avi,m4v,",
    "asf,flv,aiff,au,caf,amr,ape,tta,wv,mpc,mpc8,ac3,eac3,dts,dsf,oma,tak,voc,",
    "rm,mxf,dv,ivf,nut,yuv4mpegpipe,mpegvideo,h264,hevc"
);

#[derive(Clone, serde::Serialize)]
struct Segment {
    url: Url,
    range: Option<(u64, u64)>,
    // Keep the legacy segment checkpoint identity for whole-track transfers.
    #[serde(skip)]
    time: Option<(f64, f64)>,
    // Only a DASH timeline initialization carries the origin for its track.
    #[serde(skip)]
    dash_origin: Option<f64>,
}

pub(crate) fn is_manifest(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    path.ends_with(".m3u8") || path.ends_with(".mpd")
}

pub(crate) async fn collect_manifest(
    http: &Http,
    request: &DownloadRequest,
    path: &Path,
    cancel: &CancellationToken,
    mut progress: impl FnMut(u64, Option<u64>) + Send,
) -> Result<(Vec<PathBuf>, Window)> {
    ensure!(
        request.expected_sha256.is_none(),
        "a manifest contains several files; verify the final media separately"
    );
    let selection = match request.media {
        MediaAction::OriginalAudio
        | MediaAction::Audio
        | MediaAction::Clip { audio: true, .. }
        | MediaAction::Focus {
            format: FocusFormat::Audio,
            ..
        } => TrackSelection::Audio,
        MediaAction::Focus {
            format: FocusFormat::Gif | FocusFormat::Frame,
            ..
        } => TrackSelection::Opening,
        _ => TrackSelection::All,
    };
    let mut tracks = manifest_tracks(http, request, selection, cancel).await?;
    let window = window::select(&mut tracks, &request.media)?;
    let mut bytes = 0_u64;
    let mut paths = Vec::new();
    if request.performance == Performance::UltraFast && tracks.len() == 2 {
        let received = &Mutex::new([0, 0]);
        let reporting = &Mutex::new(([0u64, 0u64], &mut progress));
        let first_failure = &AtomicUsize::new(0);
        let cancel = &cancel.child_token();
        let transfer = |index: usize, parts, track: PathBuf| async move {
            let mut report = |bytes, _| {
                let mut state = reporting.lock().unwrap();
                state.0[index] = bytes;
                let combined = state.0[0] + state.0[1];
                state.1(combined, None);
            };
            let result = segments::write_track(
                http,
                request,
                parts,
                &track,
                segments::TrackBudget::Parallel { received, index },
                cancel,
                &mut report,
            )
            .await;
            if result.is_err()
                && first_failure
                    .compare_exchange(0, index + 1, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            {
                cancel.cancel();
            }
            result.map(|bytes| (track, bytes))
        };
        let mut tracks = tracks.into_iter();
        let video = path.with_extension("track-0.part");
        let audio = path.with_extension("track-1.part");
        for track in [&video, &audio] {
            if track.try_exists()? {
                ensure_regular_file(track)?;
            }
        }
        let (video, audio) = tokio::join!(
            transfer(0, tracks.next().unwrap(), video),
            transfer(1, tracks.next().unwrap(), audio),
        );
        return match (video, audio) {
            (Ok((video, v)), Ok((audio, a))) => {
                progress(v + a, Some(v + a));
                Ok((vec![video, audio], window))
            }
            (Err(_), Err(audio)) if first_failure.load(Ordering::Relaxed) == 2 => Err(audio),
            (Err(error), _) | (_, Err(error)) => Err(error),
        };
    }
    for (index, segments) in tracks.into_iter().enumerate() {
        let track = path.with_extension(format!("track-{index}.part"));
        if track.exists() {
            ensure_regular_file(&track)?;
        }
        bytes = segments::write_track(
            http,
            request,
            segments,
            &track,
            segments::TrackBudget::Serial(bytes),
            cancel,
            &mut progress,
        )
        .await?;
        paths.push(track);
    }
    progress(bytes, Some(bytes));
    Ok((paths, window))
}

#[derive(Clone, Copy, PartialEq)]
enum TrackSelection {
    All,
    Audio,
    Opening,
}

async fn manifest_tracks(
    http: &Http,
    request: &DownloadRequest,
    selection: TrackSelection,
    cancel: &CancellationToken,
) -> Result<Vec<Vec<Segment>>> {
    let (base, text) = manifest_text(http, &request.source, request.allow_private, cancel).await?;
    let tracks = if text.trim_start().starts_with("#EXTM3U") {
        hls(http, base, text, request, selection, cancel).await?
    } else {
        dash(&base, &text, request.performance.connections(), selection)?
    };
    let count = tracks.iter().map(Vec::len).sum::<usize>();
    ensure!(
        count > 0 && count <= MAX_SEGMENTS,
        "invalid manifest segment count"
    );
    Ok(tracks)
}

pub(crate) async fn preview_manifest(
    http: &Http,
    request: &DownloadRequest,
    path: &Path,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut track = manifest_tracks(http, request, TrackSelection::Opening, cancel)
        .await?
        .into_iter()
        .next()
        .context("no preview track")?;
    // Include the initialization segment when present and up to two media segments.
    track.truncate(3);
    segments::write_track(
        http,
        request,
        track,
        path,
        segments::TrackBudget::Serial(0),
        cancel,
        &mut |_, _| (),
    )
    .await?;
    Ok(())
}

pub(crate) async fn mux_manifest(
    store: &Store,
    inputs: Vec<crate::security::InputGuard>,
    path: &Path,
    window: Window,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut paths = Vec::with_capacity(inputs.len());
    for input in &inputs {
        input.check()?;
        paths.push(input.path().to_owned());
    }
    // A single fragmented MP4 already carries the source track offsets and edit lists.
    if let [track] = paths.as_slice()
        && crate::native_mp4::standalone_fragmented(track, cancel).await?
    {
        ensure!(!cancel.is_cancelled(), "合并已取消");
        if path.exists() {
            ensure_regular_file(path)?;
        }
        inputs[0].check()?;
        drop(inputs);
        tokio::fs::rename(track, path).await?;
        return Ok(());
    }
    if window.dash_origins.is_none()
        && crate::native_mp4::try_mux(&paths, path, false, cancel).await?
    {
        for input in &inputs {
            input.check()?;
        }
        return Ok(());
    }
    let ffmpeg = executable(store, "ffmpeg")
        .await
        .context("这种流媒体封装需要在设置中启用「转码与剪辑」")?;
    let mut args = media_args();
    // Separate DASH cuts can start in different fragments. Keep their original
    // decode clocks until both tracks have been mapped onto the same interval.
    if window.dash_origins.is_some() {
        ensure!(paths.len() == 2, "missing DASH track");
        args.push("-copyts".into());
    }
    for (i, input) in paths.iter().enumerate() {
        if let Some(origins) = window.dash_origins
            && origins[i] != 0.
        {
            args.extend(["-itsoffset".into(), format!("{:.9}", -origins[i]).into()]);
        }
        add_input(&mut args, input);
    }
    if window.dash_origins.is_some() {
        args.extend([
            "-output_ts_offset".into(),
            format!("{:.9}", -window.offset).into(),
        ]);
    }
    if paths.len() == 2 {
        push(&mut args, ["-map", "0:v:0", "-map", "1:a:0"]);
    }
    push(
        &mut args,
        ["-c", "copy", "-movflags", "+faststart", "-f", "mp4"],
    );
    checked_output(&mut args, path)?;
    quiet(&ffmpeg, &args, cancel, Duration::from_secs(1200)).await?;
    for input in &inputs {
        input.check()?;
    }
    Ok(())
}

pub(crate) async fn process_local(
    store: &Store,
    guard: &crate::security::InputGuard,
    audio: Option<(&Path, f64)>,
    output: &Path,
    action: &MediaAction,
    progress: &mut (dyn FnMut(f64, Option<u64>) + Send),
    cancel: &CancellationToken,
) -> Result<()> {
    if let MediaAction::Excerpt { part, selection } = action {
        return crate::asset_focus::export(store, guard, output, *part, *selection, cancel).await;
    }
    let input = guard.path();
    ensure_regular_file(input)?;
    if let Some((start, end, format)) = action.selection() {
        return focus::export(store, input, audio, output, (start, end, format), cancel).await;
    }
    let audio = audio.map(|(path, _)| path);
    if let MediaAction::NvidiaVsr {
        size,
        mode,
        model,
        quality,
    } = action
    {
        return nvidia::upscale(
            store,
            input,
            output,
            (*size, *mode, *model, *quality),
            progress,
            cancel,
        )
        .await;
    }
    if let MediaAction::Merge { .. } = action {
        let audio = audio.context("secondary audio is missing")?;
        if crate::native_mp4::try_mux(
            &[input.to_path_buf(), audio.to_path_buf()],
            output,
            false,
            cancel,
        )
        .await?
        {
            return Ok(());
        }
    }
    if matches!(action, MediaAction::OriginalAudio) {
        ensure!(
            crate::native_mp4::try_mux(&[input.to_owned()], output, true, cancel).await?,
            "此文件不支持原声 M4A，请选择原音轨或导出 MP3"
        );
        return Ok(());
    }
    let ffmpeg = executable(store, "ffmpeg")
        .await
        .context("这种媒体处理需要在设置中启用「转码与剪辑」")?;
    let mut args = media_args();
    add_input(&mut args, input);
    match action {
        MediaAction::Original | MediaAction::OriginalAudio | MediaAction::NvidiaVsr { .. } => {
            bail!("media processing requires an export action")
        }
        MediaAction::Audio => push(
            &mut args,
            [
                "-map",
                "0:a:0",
                "-c:a",
                "libmp3lame",
                "-q:a",
                "2",
                "-f",
                "mp3",
            ],
        ),
        MediaAction::Clip { .. } | MediaAction::Focus { .. } | MediaAction::Excerpt { .. } => {
            unreachable!()
        }
        MediaAction::Merge { .. } => {
            let audio = audio.context("secondary audio is missing")?;
            ensure_regular_file(audio)?;
            add_input(&mut args, audio);
            push(
                &mut args,
                [
                    "-map",
                    "0:v:0",
                    "-map",
                    "1:a:0",
                    "-c",
                    "copy",
                    "-movflags",
                    "+faststart",
                    "-f",
                    "mp4",
                ],
            );
        }
    }
    checked_output(&mut args, output)?;
    quiet(&ffmpeg, &args, cancel, Duration::from_secs(6 * 3600)).await?;
    ensure!(
        tokio::fs::metadata(output).await?.len() > 0,
        "media export is empty"
    );
    Ok(())
}

fn media_args() -> Vec<OsString> {
    [
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "error",
        "-y",
    ]
    .map(OsString::from)
    .to_vec()
}

fn add_input(args: &mut Vec<OsString>, path: &Path) {
    push(
        args,
        [
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            MEDIA_FORMATS,
            "-i",
        ],
    );
    args.push(path.as_os_str().into());
}

fn checked_output(args: &mut Vec<OsString>, path: &Path) -> Result<()> {
    if path.exists() {
        ensure_regular_file(path)?;
    }
    args.push(path.as_os_str().into());
    Ok(())
}

fn push<const N: usize>(args: &mut Vec<OsString>, values: [&str; N]) {
    args.extend(values.map(OsString::from));
}

async fn manifest_text(
    http: &Http,
    url: &Url,
    allow_private: bool,
    cancel: &CancellationToken,
) -> Result<(Url, String)> {
    let (base, body) = retry_read(cancel, || async {
        let permit = http.admit(url, Traffic::Interactive).await?;
        let request = http
            .client(url, allow_private)?
            .get(url.clone())
            .header(header::ACCEPT_ENCODING, DOCUMENT_ENCODINGS);
        let response = send(request).await?;
        permit.observe(&response);
        let response = checked(response)?;
        let base = response.url().clone();
        let body = decoded_body(response, MANIFEST_LIMIT).await?;
        Ok((base, body))
    })
    .await?;
    let mut text = String::from_utf8(body)?;
    if text.starts_with('\u{feff}') {
        text.drain(..3);
    }
    Ok((base, text))
}

async fn hls(
    http: &Http,
    base: Url,
    text: String,
    request: &DownloadRequest,
    selection: TrackSelection,
    cancel: &CancellationToken,
) -> Result<Vec<Vec<Segment>>> {
    let mut variants = Vec::new();
    let mut audio_groups = Vec::new();
    let mut next_variant = None;
    for line in text.lines().map(str::trim) {
        if let Some(data) = line.strip_prefix("#EXT-X-SESSION-KEY:") {
            ensure!(
                attribute(data, "METHOD") == Some("NONE"),
                "encrypted HLS requires an authorized unencrypted export"
            );
        } else if let Some(data) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            next_variant = Some((
                attribute(data, "BANDWIDTH")
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(0),
                attribute(data, "AUDIO").map(str::to_owned),
            ));
        } else if let Some(data) = line.strip_prefix("#EXT-X-MEDIA:") {
            if attribute(data, "TYPE") == Some("AUDIO")
                && let (Some(group), Some(uri)) =
                    (attribute(data, "GROUP-ID"), attribute(data, "URI"))
            {
                audio_groups.push((
                    group.to_owned(),
                    base.join(uri)?,
                    attribute(data, "DEFAULT") == Some("YES"),
                ));
            }
        } else if !line.is_empty()
            && !line.starts_with('#')
            && let Some((rate, audio)) = next_variant.take()
        {
            variants.push((rate, audio, base.join(line)?));
        }
    }
    if variants.is_empty() {
        return Ok(vec![hls_segments(&base, &text)?]);
    }
    variants.sort_by_key(|(rate, _, _)| *rate);
    let (_, group, url) = if request.performance.connections() <= 2 {
        &variants[0]
    } else {
        variants.last().unwrap()
    };
    let audio = group.as_ref().and_then(|group| {
        audio_groups
            .iter()
            .filter(|(id, _, _)| id == group)
            .max_by_key(|(_, _, default)| *default)
            .map(|(_, url, _)| url)
    });
    let load = async |url: &Url| {
        let (base, text) = manifest_text(http, url, request.allow_private, cancel).await?;
        hls_segments(&base, &text)
    };
    match (selection, audio) {
        (TrackSelection::Audio, Some(audio)) => Ok(vec![load(audio).await?]),
        (TrackSelection::All, Some(audio)) => {
            let (video, audio) = tokio::try_join!(load(url), load(audio))?;
            Ok(vec![video, audio])
        }
        _ => Ok(vec![load(url).await?]),
    }
}

fn hls_segments(base: &Url, text: &str) -> Result<Vec<Segment>> {
    ensure!(
        text.trim_start().starts_with("#EXTM3U")
            && text.lines().any(|line| line.trim() == "#EXT-X-ENDLIST"),
        "HLS requires a finite VOD playlist"
    );
    let mut segments = Vec::new();
    let mut pending_range = None;
    let mut clock = Some(0.0);
    let mut next_duration = None;
    let mut previous = None::<(Url, u64)>;
    for line in text.lines().map(str::trim) {
        if let Some(data) = line
            .strip_prefix("#EXT-X-KEY:")
            .or_else(|| line.strip_prefix("#EXT-X-SESSION-KEY:"))
        {
            ensure!(
                attribute(data, "METHOD") == Some("NONE"),
                "encrypted HLS requires an authorized unencrypted export"
            );
        } else if let Some(data) = line.strip_prefix("#EXT-X-MAP:") {
            let url = base.join(attribute(data, "URI").context("HLS map is missing its URI")?)?;
            let range = attribute(data, "BYTERANGE")
                .map(|range| hls_range(range, Some(0)))
                .transpose()?;
            segments.push(Segment {
                url,
                range,
                dash_origin: None,
                time: Some((0., 0.)),
            });
        } else if let Some(data) = line.strip_prefix("#EXTINF:") {
            next_duration = data
                .split(',')
                .next()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|d| d.is_finite() && *d > 0.);
        } else if line == "#EXT-X-DISCONTINUITY" || line == "#EXT-X-GAP" {
            clock = None;
        } else if let Some(data) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            pending_range = Some(data);
        } else if !line.is_empty() && !line.starts_with('#') {
            let url = base.join(line)?;
            let offset = previous
                .as_ref()
                .filter(|(prior, _)| prior == &url)
                .map(|(_, offset)| *offset);
            let range = pending_range
                .take()
                .map(|range| hls_range(range, offset))
                .transpose()?;
            previous = range.and_then(|(_, end)| Some((url.clone(), end.checked_add(1)?)));
            let time = clock
                .zip(next_duration.take())
                .map(|(start, span)| (start, start + span));
            clock = time.map(|(_, end)| end);
            segments.push(Segment {
                url,
                range,
                time,
                dash_origin: None,
            });
        }
        ensure!(segments.len() <= MAX_SEGMENTS, "too many HLS segments");
    }
    ensure!(!segments.is_empty(), "no downloadable HLS segment");
    Ok(segments)
}

fn hls_range(range: &str, offset: Option<u64>) -> Result<(u64, u64)> {
    let (size, start) = range
        .split_once('@')
        .map_or((range, None), |(size, start)| (size, Some(start)));
    let start = start
        .map(str::parse::<u64>)
        .transpose()?
        .or(offset)
        .context("missing HLS byte offset")?;
    let length: u64 = size.parse()?;
    let end = start
        .checked_add(length.checked_sub(1).context("empty HLS range")?)
        .context("HLS byte range overflow")?;
    Ok((start, end))
}

fn attribute<'a>(input: &'a str, key: &str) -> Option<&'a str> {
    let mut tail = input;
    while let Some((name, remaining)) = tail.split_once('=') {
        let remaining = remaining.trim_start();
        let (value, rest) = if let Some(quoted) = remaining.strip_prefix('"') {
            let (value, rest) = quoted.split_once('"')?;
            (value, rest.trim_start().trim_start_matches(','))
        } else {
            remaining.split_once(',').unwrap_or((remaining, ""))
        };
        if name.trim() == key {
            return Some(value.trim());
        }
        tail = rest;
    }
    None
}

fn dash(
    base: &Url,
    text: &str,
    connections: usize,
    selection: TrackSelection,
) -> Result<Vec<Vec<Segment>>> {
    let doc = roxmltree::Document::parse(text)?;
    let mpd = doc.root_element();
    ensure!(
        mpd.has_tag_name("MPD") && mpd.attribute("type") != Some("dynamic"),
        "DASH requires a static on-demand manifest"
    );
    ensure!(
        !mpd.descendants()
            .any(|node| node.has_tag_name("ContentProtection")),
        "protected DASH requires an authorized clear export"
    );
    let periods: Vec<_> = mpd
        .children()
        .filter(|node| node.has_tag_name("Period"))
        .collect();
    ensure!(
        periods.len() == 1,
        "this DASH profile requires exactly one period"
    );
    let period = periods[0];
    let duration = period
        .attribute("duration")
        .or_else(|| mpd.attribute("mediaPresentationDuration"))
        .and_then(iso_seconds);
    let mut video = None;
    let mut audio = None;
    for adaptation in period
        .children()
        .filter(|node| node.has_tag_name("AdaptationSet"))
    {
        let mut representations: Vec<_> = adaptation
            .children()
            .filter(|node| node.has_tag_name("Representation"))
            .collect();
        if representations.is_empty() {
            continue;
        }
        representations.sort_by_key(|node| {
            node.attribute("bandwidth")
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0)
        });
        let representation = if connections <= 2 {
            representations[0]
        } else {
            *representations.last().unwrap()
        };
        let kind = adaptation
            .attribute("contentType")
            .or_else(|| representation.attribute("contentType"))
            .or_else(|| representation.attribute("mimeType"))
            .or_else(|| adaptation.attribute("mimeType"))
            .unwrap_or_default();
        if kind.starts_with("audio") && audio.is_none() {
            audio = Some(representation);
        } else if (kind.starts_with("video") || kind.is_empty()) && video.is_none() {
            video = Some(representation);
        }
    }
    match selection {
        TrackSelection::Audio if audio.is_some() => video = None,
        TrackSelection::Opening if video.is_some() => audio = None,
        _ => (),
    }
    let tracks = video
        .into_iter()
        .chain(audio)
        .map(|track| dash_track(base, track, duration))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        !tracks.is_empty(),
        "DASH manifest contains no supported media representation"
    );
    Ok(tracks)
}

fn dash_track(
    base: &Url,
    representation: roxmltree::Node<'_, '_>,
    duration: Option<f64>,
) -> Result<Vec<Segment>> {
    let mut url = base.clone();
    let mut layers: Vec<_> = representation
        .ancestors()
        .filter(|node| node.is_element())
        .collect();
    layers.reverse();
    for node in &layers {
        if let Some(location) = node
            .children()
            .find(|child| child.has_tag_name("BaseURL"))
            .and_then(|child| child.text())
        {
            url = url.join(location.trim())?;
        }
    }
    let find = |name| {
        layers
            .iter()
            .rev()
            .flat_map(|node| node.children())
            .find(|node| node.has_tag_name(name))
    };
    let mut segments = Vec::new();
    if let Some(list) = find("SegmentList") {
        let span = list
            .attribute("duration")
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|d| *d > 0)
            .zip(
                list.attribute("timescale")
                    .unwrap_or("1")
                    .parse::<u64>()
                    .ok()
                    .filter(|s| *s > 0),
            )
            .map(|(d, s)| d as f64 / s as f64);
        let mut index = 0;
        for segment in list
            .children()
            .filter(|node| node.has_tag_name("Initialization") || node.has_tag_name("SegmentURL"))
        {
            let location = segment
                .attribute("sourceURL")
                .or_else(|| segment.attribute("media"))
                .unwrap_or_default();
            let range = segment
                .attribute("range")
                .or_else(|| segment.attribute("mediaRange"))
                .map(xml_range)
                .transpose()?;
            segments.push(Segment {
                url: url.join(location)?,
                range,
                dash_origin: None,
                time: if segment.has_tag_name("Initialization") {
                    Some((0., 0.))
                } else {
                    index += 1;
                    span.map(|d| ((index - 1) as f64 * d, index as f64 * d))
                },
            });
        }
    } else if let Some(template) = find("SegmentTemplate") {
        let attr = |name| {
            layers
                .iter()
                .rev()
                .flat_map(|node| node.children())
                .find_map(|node| {
                    node.has_tag_name("SegmentTemplate")
                        .then(|| node.attribute(name))
                        .flatten()
                })
        };
        let media = attr("media").context("DASH media template is missing")?;
        let id = representation.attribute("id").unwrap_or_default();
        let bandwidth = representation.attribute("bandwidth").unwrap_or_default();
        let timescale = attr("timescale")
            .map(str::parse::<u64>)
            .transpose()?
            .unwrap_or(1);
        ensure!(timescale > 0, "invalid DASH timescale");
        let mut number = attr("startNumber")
            .map(str::parse::<u64>)
            .transpose()?
            .unwrap_or(1);
        let end_number = attr("endNumber").map(str::parse::<u64>).transpose()?;
        let presentation_offset = attr("presentationTimeOffset")
            .map(str::parse::<u64>)
            .transpose()?
            .unwrap_or(0);
        if let Some(init) = attr("initialization") {
            segments.push(Segment {
                url: url.join(&expand_template(init, id, bandwidth, number, 0)?)?,
                range: None,
                dash_origin: Some(presentation_offset as f64 / timescale as f64),
                time: Some((0., 0.)),
            });
        }
        let init_count = segments.len();
        if let Some(timeline) = template
            .children()
            .find(|node| node.has_tag_name("SegmentTimeline"))
            .or_else(|| {
                layers
                    .iter()
                    .rev()
                    .flat_map(|node| node.children())
                    .find(|node| {
                        node.has_tag_name("SegmentTemplate")
                            && node
                                .children()
                                .any(|child| child.has_tag_name("SegmentTimeline"))
                    })
                    .and_then(|node| {
                        node.children()
                            .find(|child| child.has_tag_name("SegmentTimeline"))
                    })
            })
        {
            let mut time = 0_u64;
            let entries = timeline
                .children()
                .filter(|entry| entry.has_tag_name("S"))
                .collect::<Vec<_>>();
            for (index, entry) in entries.iter().enumerate() {
                time = entry
                    .attribute("t")
                    .map(str::parse)
                    .transpose()?
                    .unwrap_or(time);
                let step = entry
                    .attribute("d")
                    .context("DASH segment duration is missing")?
                    .parse::<u64>()?;
                ensure!(step > 0, "empty DASH segment");
                let repeat = entry
                    .attribute("r")
                    .map(str::parse::<i64>)
                    .transpose()?
                    .unwrap_or(0);
                ensure!(repeat >= -1, "invalid DASH repeat count");
                let count = if repeat >= 0 {
                    repeat as u64 + 1
                } else {
                    let end = entries
                        .get(index + 1)
                        .and_then(|next| next.attribute("t"))
                        .and_then(|value| value.parse::<u64>().ok())
                        .or_else(|| {
                            duration.and_then(|seconds| {
                                presentation_offset
                                    .checked_add((seconds * timescale as f64).ceil() as u64)
                            })
                        })
                        .context("unbounded DASH timeline")?;
                    end.saturating_sub(time).div_ceil(step)
                };
                ensure!(
                    count > 0 && count <= (MAX_SEGMENTS - segments.len()) as u64,
                    "DASH has too many segments"
                );
                for _ in 0..count {
                    segments.push(Segment {
                        url: url.join(&expand_template(media, id, bandwidth, number, time)?)?,
                        range: None,
                        dash_origin: None,
                        time: time.checked_sub(presentation_offset).map(|t| {
                            (
                                t as f64 / timescale as f64,
                                (t as f64 + step as f64) / timescale as f64,
                            )
                        }),
                    });
                    time = time.checked_add(step).context("DASH timeline overflow")?;
                    number = number.checked_add(1).context("DASH numbering overflow")?;
                }
            }
        } else {
            let step = attr("duration")
                .context("DASH requires a timeline or duration")?
                .parse::<u64>()?;
            ensure!(step > 0, "empty DASH segment");
            let count = if let Some(end) = end_number {
                end.checked_sub(number)
                    .and_then(|n| n.checked_add(1))
                    .context("invalid DASH end number")?
            } else {
                let seconds = duration.context("DASH presentation duration is missing")?;
                (seconds * timescale as f64 / step as f64).ceil() as u64
            };
            ensure!(
                count <= (MAX_SEGMENTS - segments.len()) as u64,
                "DASH has too many segments"
            );
            for index in 0..count {
                segments.push(Segment {
                    dash_origin: None,
                    url: url.join(&expand_template(
                        media,
                        id,
                        bandwidth,
                        number
                            .checked_add(index)
                            .context("DASH numbering overflow")?,
                        index.checked_mul(step).context("DASH duration overflow")?,
                    )?)?,
                    range: None,
                    time: Some((
                        index as f64 * step as f64 / timescale as f64,
                        (index + 1) as f64 * step as f64 / timescale as f64,
                    )),
                });
            }
        }
        ensure!(
            segments.len() > init_count,
            "DASH template contains no media"
        );
    } else if url != *base {
        segments.push(Segment {
            url,
            range: None,
            dash_origin: None,
            time: None,
        });
    }
    ensure!(
        !segments.is_empty() && segments.len() <= MAX_SEGMENTS,
        "DASH representation has an invalid number of segments"
    );
    Ok(segments)
}

fn xml_range(value: &str) -> Result<(u64, u64)> {
    let (start, end) = value.split_once('-').context("invalid media range")?;
    let (start, end) = (start.parse()?, end.parse()?);
    ensure!(end >= start && end < u64::MAX, "invalid media byte range");
    Ok((start, end))
}

fn expand_template(
    input: &str,
    representation: &str,
    bandwidth: &str,
    number: u64,
    time: u64,
) -> Result<String> {
    let mut result = String::new();
    let mut parts = input.split('$');
    result.push_str(parts.next().unwrap_or_default());
    while let Some(field) = parts.next() {
        let tail = parts.next().context("unclosed DASH template marker")?;
        match field
            .split_once('%')
            .map_or((field, None), |(name, format)| (name, Some(format)))
        {
            ("", _) => result.push('$'),
            ("RepresentationID", None) => result.push_str(representation),
            ("Bandwidth", None) => result.push_str(bandwidth),
            (name @ ("Number" | "Time"), format) => {
                let width = format
                    .and_then(|format| format.strip_suffix('d'))
                    .and_then(|width| width.parse::<usize>().ok())
                    .unwrap_or(0)
                    .min(20);
                let value = if name == "Number" { number } else { time };
                result.push_str(&format!("{value:0width$}"));
            }
            _ => bail!("unsupported DASH template field"),
        }
        result.push_str(tail);
    }
    Ok(result)
}

fn iso_seconds(value: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut number = String::new();
    for character in value.strip_prefix("PT")?.chars() {
        if character.is_ascii_digit() || character == '.' {
            number.push(character);
            continue;
        }
        let factor = match character {
            'H' => 3600.0,
            'M' => 60.0,
            'S' => 1.0,
            _ => return None,
        };
        total += number.parse::<f64>().ok()? * factor;
        number.clear();
    }
    (number.is_empty() && total > 0.0 && total.is_finite()).then_some(total)
}

pub(crate) fn default_extension(source: &Url) -> Option<&'static str> {
    if is_manifest(source) {
        Some("mp4")
    } else if crate::protocols::is_torrent(source) {
        Some("zip")
    } else {
        None
    }
}

pub fn destination_for(
    store: &Store,
    source: &Url,
    title: &str,
    action: &MediaAction,
) -> Result<PathBuf> {
    let title = if source.path_segments().and_then(|mut s| s.next_back()) == Some(title) {
        crate::discovery::decoded_filename(title)
    } else {
        title.into()
    };
    let clean = crate::safe_filename(&title);
    let filename = Path::new(&clean);
    let output_ext = action.extension().or_else(|| default_extension(source));
    let inferred = if output_ext.is_none() && filename.extension().is_none() {
        crate::discovery::suggested_extension(source.path())
    } else {
        None
    };
    let suffix = if let Some((start, end, _)) = action.selection() {
        let stamp = |seconds: f64| {
            let millis = (seconds * 1000.0).round() as u64;
            format!(
                "{}m{:02}s{:03}",
                millis / 60_000,
                millis / 1000 % 60,
                millis % 1000
            )
        };
        format!("-{}-{}", stamp(start), stamp(end))
    } else if let MediaAction::Excerpt { part, selection } = action {
        let mut suffix = format!("-focus-{:02}", u64::from(*part) + 1);
        if let crate::Excerpt::Text { page, .. } = selection
            && *page > 0
        {
            suffix.push_str(&format!("-{:02}", u64::from(*page) + 1));
        }
        suffix
    } else if matches!(action, MediaAction::Merge { .. }) {
        "-合并".to_owned()
    } else if matches!(action, MediaAction::NvidiaVsr { .. }) {
        "-NVIDIA超分".to_owned()
    } else {
        String::new()
    };
    if output_ext.is_none() && inferred.is_none() && clean.len() <= 255 {
        return Ok(store.output_directory()?.join(clean));
    }
    let original_ext = filename.extension().and_then(|s| s.to_str());
    let extension = output_ext.or(inferred.as_deref()).or(original_ext);
    let stem = filename
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&clean);
    let name = output_name(stem, &suffix, extension);
    Ok(store.output_directory()?.join(name))
}

// Reserve space for both timestamps and the extension. Trimming the finished
// string can silently give several cuts the same name or lose the file type.
fn output_name(stem: &str, suffix: &str, extension: Option<&str>) -> String {
    let mut tail = suffix.to_owned();
    if let Some(ext) = extension.filter(|e| !e.is_empty() && e.len() <= 64) {
        tail.push('.');
        tail.push_str(ext);
    }
    let mut stem: String = stem.chars().take(150 - tail.chars().count()).collect();
    while stem.len() + tail.len() > 255 {
        stem.pop();
    }
    crate::safe_filename(&format!("{stem}{tail}"))
}

#[cfg(test)]
#[test]
fn titled_assets_and_multiple_long_cuts_keep_their_extensions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path())?;
    let asset = |path: &str, title: &str, action: MediaAction| {
        destination_for(
            &store,
            &Url::parse(&format!("https://example.org/{path}"))?,
            title,
            &action,
        )
    };
    for (path, title, expected) in [
        ("movie.MP4?x=7", "片段", "片段.mp4"),
        ("a.jpeg", "海报", "海报.jpeg"),
        ("app.exe", "Setup", "Setup"),
        ("poster.jpg", "poster.jpg", "poster.jpg"),
        ("preview.webp", "poster.png", "poster.png"),
        ("a.mp4", "film.mp4", "film.mp4"),
    ] {
        assert!(asset(path, title, MediaAction::Original)?.ends_with(expected));
    }
    let clip = |end| {
        asset(
            "film.mp4",
            &"演示".repeat(130),
            MediaAction::Clip {
                start: 1.,
                end,
                audio: false,
            },
        )
    };
    let one = clip(12.)?;
    let two = clip(14.)?;
    assert_ne!(one, two);
    let file = one.file_name().unwrap().to_str().unwrap();
    assert!(file.len() <= 255 && file.ends_with("-0m01s000-0m12s000.mp4"));
    Ok(())
}

/// Local preview data is discarded when the last preview handle is dropped.
pub struct MediaPreview {
    pub scan_policy: crate::ScanPolicy,
    store: Store,
    // The read guard must close before TempDir cleans up on Windows.
    input: crate::security::InputGuard,
    _directory: Option<tempfile::TempDir>,
    pub duration: f64,
    pub partial: bool,
    pub fps: Option<f64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub has_captions: bool,
    pub(crate) window: Window,
}

// Two permits preserve side-by-side comparisons while bounding concurrent
// decoders across all preview windows in one core process.
static PREVIEW_TOOLS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

impl MediaPreview {
    pub(crate) async fn open(
        store: Store,
        directory: Option<tempfile::TempDir>,
        input: crate::security::InputGuard,
        scan_policy: crate::ScanPolicy,
        partial: bool,
    ) -> Result<Self> {
        let _permit = PREVIEW_TOOLS.acquire().await?;
        let ffprobe = executable(&store, "ffprobe").await?;
        input.check()?;
        crate::security::check_policy(&store, scan_policy)?;
        let mut process = command(&ffprobe);
        process
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                MEDIA_FORMATS,
                "-show_entries",
                "format=duration,start_time:stream=codec_type,avg_frame_rate:stream_disposition=attached_pic",
                "-of",
                "json",
            ])
            .arg(input.path());
        let output =
            tokio::time::timeout(Duration::from_secs(15), capture(&mut process, 128 * 1024))
                .await??;
        input.check()?;
        crate::security::check_policy(&store, scan_policy)?;
        ensure!(
            output.status.success(),
            "FFprobe did not recognize this media file"
        );
        let data: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        let streams = data["streams"]
            .as_array()
            .context("missing stream metadata")?;
        let video = streams
            .iter()
            .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1);
        let has_audio = streams.iter().any(|s| s["codec_type"] == "audio");
        let has_captions = streams.iter().any(|s| s["codec_type"] == "subtitle");
        let fps = video
            .and_then(|s| s["avg_frame_rate"].as_str())
            .and_then(|r| r.split_once('/'))
            .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?))
            .filter(|n| (0.1..=480.).contains(n));
        let duration = if partial {
            0.
        } else {
            data["format"]["duration"]
                .as_str()
                .context("media has no known duration")?
                .parse::<f64>()?
        };
        ensure!(
            duration.is_finite() && (partial || duration > 0.0),
            "media has no known duration"
        );
        Ok(Self {
            scan_policy,
            store,
            _directory: directory,
            input,
            duration,
            partial,
            fps,
            has_audio,
            has_video: video.is_some(),
            has_captions,
            window: Window::default(),
        })
    }

    pub async fn frame(&self, position: f64) -> Result<Vec<u8>> {
        ensure!(
            position.is_finite() && position >= 0.0 && position <= self.duration,
            "invalid preview position"
        );
        let _permit = PREVIEW_TOOLS.acquire().await?;
        let ffmpeg = executable(&self.store, "ffmpeg").await?;
        self.check_input()?;
        let mut process = command(&ffmpeg);
        let mut args = media_args();
        push(&mut args, ["-threads", "1", "-filter_threads", "1"]);
        args.extend(["-ss".into(), format!("{position:.3}").into()]);
        add_input(&mut args, self.input.path());
        push(
            &mut args,
            [
                "-map",
                "0:V:0",
                "-frames:v",
                "1",
                "-vf",
                "scale=w='max(1,min(960,round(540*dar)))':h='max(1,min(540,round(960/dar)))',setsar=1",
                "-f",
                "image2pipe",
                "-c:v",
                "png",
                "pipe:1",
            ],
        );
        let output = tokio::time::timeout(
            Duration::from_secs(15),
            capture(process.args(args), 2 * 1024 * 1024),
        )
        .await??;
        self.check_input()?;
        if !output.status.success()
            || output.stdout.is_empty()
            || output.stdout.len() >= 2 * 1024 * 1024
        {
            let reason = if self.partial {
                OPENING_FRAME_UNAVAILABLE
            } else {
                "no video frame available at this position"
            };
            bail!("{reason}");
        }
        Ok(output.stdout)
    }

    fn check_input(&self) -> Result<()> {
        self.input.check()?;
        crate::security::check_policy(&self.store, self.scan_policy)
    }

    pub async fn audition(&self, start: f64, end: f64, cancel: &CancellationToken) -> Result<()> {
        ensure!(
            start.is_finite() && end.is_finite() && start >= 0.0 && start < end,
            "invalid audition selection"
        );
        let _permit = operation(cancel, PREVIEW_TOOLS.acquire()).await??;
        let ffplay = executable(&self.store, "ffplay").await?;
        self.check_input()?;
        let duration = (end - start).min(12.0);
        let mut args = [
            "-hide_banner",
            "-loglevel",
            "error",
            "-autoexit",
            "-nodisp",
            "-vn",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            MEDIA_FORMATS,
            "-ss",
        ]
        .map(OsString::from)
        .to_vec();
        args.extend([
            format!("{start:.3}").into(),
            "-t".into(),
            format!("{duration:.3}").into(),
            self.input.path().as_os_str().into(),
        ]);
        quiet(&ffplay, &args, cancel, Duration::from_secs(20)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_ranges_and_templates() -> Result<()> {
        let base = Url::parse("https://example.com/media/index.m3u8")?;
        let playlist = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"5@0\"\n#EXT-X-BYTERANGE:12@5\nseg.mp4\n#EXT-X-BYTERANGE:7\nseg.mp4\n#EXT-X-ENDLIST\n";
        let segments = hls_segments(&base, playlist)?;
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].range, Some((0, 4)));
        assert_eq!(segments[2].range, Some((17, 23)));
        assert_eq!(
            expand_template(
                "seg-$RepresentationID$-$Number%05d$-$$.m4s",
                "vid",
                "42",
                3,
                7
            )?,
            "seg-vid-00003-$.m4s"
        );
        let protected =
            "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"key\"\nseg.ts\n#EXT-X-ENDLIST\n";
        assert!(hls_segments(&base, protected).is_err());
        Ok(())
    }

    #[test]
    fn dash_selects_only_requested_tracks_and_resolves_finite_templates() -> Result<()> {
        let base = Url::parse("https://example.com/v/main.mpd")?;
        let xml = r#"<MPD mediaPresentationDuration="PT4S"><Period>
          <AdaptationSet contentType="video"><Representation id="v">
            <SegmentTemplate timescale="10" presentationTimeOffset="500" media="v-$Time$.m4s">
              <SegmentTimeline><S t="500" d="10" r="-1"/></SegmentTimeline>
            </SegmentTemplate>
          </Representation></AdaptationSet>
          <AdaptationSet contentType="audio"><Representation id="a">
            <SegmentTemplate media="a-$Number%03d$.m4s" duration="2" startNumber="7" endNumber="8"/>
          </Representation></AdaptationSet>
        </Period></MPD>"#;
        let tracks = dash(&base, xml, 8, TrackSelection::All)?;
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].len(), 4);
        assert_eq!(tracks[0][3].url.path(), "/v/v-530.m4s");
        let audio = dash(
            &base,
            &xml.replace(" mediaPresentationDuration=\"PT4S\"", ""),
            8,
            TrackSelection::Audio,
        )?;
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0].len(), 2);
        assert_eq!(audio[0][1].url.path(), "/v/a-008.m4s");
        assert_eq!(dash(&base, xml, 8, TrackSelection::Opening)?.len(), 1);
        for invalid in [
            xml.replace("timescale=\"10\"", "timescale=\"0\""),
            xml.replace("endNumber=\"8\"", "endNumber=\"5\""),
            xml.replace("r=\"-1\"", "r=\"-2\""),
            xml.replace("<Period>", "<Period><ContentProtection/>"),
        ] {
            assert!(dash(&base, &invalid, 8, TrackSelection::All).is_err());
        }
        Ok(())
    }

    #[test]
    fn malformed_manifest_corpus() -> Result<()> {
        let base = Url::parse("https://example.com/manifest")?;
        let mut state = 42_u64;
        for case in 0..1024 {
            let input: String = (0..case % 128)
                .map(|_| {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (32 + ((state >> 30) % 95) as u8) as char
                })
                .collect();
            let playlist =
                format!("#EXTM3U\n#EXT-X-BYTERANGE:{input}\nsegment.ts\n#EXT-X-ENDLIST\n");
            let mpd = format!(
                "<MPD><Period><AdaptationSet contentType='video'><Representation><SegmentList><SegmentURL media='file.mp4' mediaRange='{input}'/></SegmentList></Representation></AdaptationSet></Period></MPD>"
            );
            let _ = hls_segments(&base, &playlist);
            let _ = dash(&base, &mpd, 8, TrackSelection::All);
            let _ = expand_template(&input, "v", "8", 0, 0);
        }
        Ok(())
    }
}
