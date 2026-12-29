use super::{
    FocusFormat, Store, add_input, captions, checked_output, executable, media_args, push, quiet,
};
use crate::{cancel::operation, storage::ensure_regular_file};
use anyhow::{Context, Result, ensure};
use std::{path::Path, time::Duration};
use tokio_util::sync::CancellationToken;

pub(super) async fn export(
    store: &Store,
    input: &Path,
    audio: Option<(&Path, f64)>,
    output: &Path,
    (start, end, format): (f64, f64, FocusFormat),
    cancel: &CancellationToken,
) -> Result<()> {
    ensure!(
        start.is_finite() && end.is_finite() && start >= 0. && end > start,
        "invalid clip start/end time"
    );
    if format == FocusFormat::Subtitles {
        return operation(cancel, captions::export(store, input, output, start, end)).await?;
    }
    let ffmpeg = executable(store, "ffmpeg")
        .await
        .context("这种媒体处理需要在设置中启用「转码与剪辑」")?;
    let mut args = media_args();
    // Some muxers can write a valid-looking header even when seeking past EOF.
    push(&mut args, ["-abort_on", "empty_output+empty_output_stream"]);
    push(
        &mut args,
        ["-filter_threads", "2", "-filter_complex_threads", "2"],
    );
    for (track, seek) in std::iter::once((input, start)).chain(audio) {
        ensure_regular_file(track)?;
        args.extend([
            "-threads".into(),
            "2".into(),
            "-ss".into(),
            format!("{seek:.6}").into(),
        ]);
        add_input(&mut args, track);
    }
    args.extend(["-t".into(), format!("{:.6}", end - start).into()]);
    push(
        &mut args,
        [
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-threads",
            "3",
        ],
    );
    match format {
        FocusFormat::Audio => push(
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
        FocusFormat::Video => push(
            &mut args,
            [
                "-map",
                "0:V:0",
                "-map",
                if audio.is_some() { "1:a:0" } else { "0:a:0?" },
                "-c:v",
                "libx264",
                "-crf",
                "19",
                "-preset",
                "fast",
                "-vf",
                "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ],
        ),
        FocusFormat::Frame => push(
            &mut args,
            [
                "-map",
                "0:V:0",
                "-frames:v",
                "1",
                "-c:v",
                "png",
                "-update",
                "1",
                "-f",
                "image2",
            ],
        ),
        FocusFormat::Gif => {
            ensure!(end - start <= 60., "GIF 片段最长为 60 秒");
            // One palette per frame avoids buffering the entire clip for palette analysis.
            push(
                &mut args,
                [
                    "-map",
                    "0:V:0",
                    "-an",
                    "-vf",
                    "fps=12,scale='min(640,iw)':'min(640,ih)':force_original_aspect_ratio=decrease:flags=lanczos,split[x][y];[x]palettegen=stats_mode=single[p];[y][p]paletteuse=new=1:dither=bayer",
                    "-loop",
                    "0",
                    "-f",
                    "gif",
                ],
            );
        }
        FocusFormat::Subtitles => unreachable!(),
    }
    checked_output(&mut args, output)?;
    quiet(&ffmpeg, &args, cancel, Duration::from_secs(6 * 3600)).await?;
    ensure!(
        tokio::fs::metadata(output).await?.len() > 0,
        "media export is empty"
    );
    Ok(())
}

use super::{MediaPreview, PREVIEW_TOOLS, capture, command};

impl MediaPreview {
    pub fn timeline_duration(&self) -> f64 {
        self.window.total.unwrap_or(self.duration).min(86400.)
    }
    pub fn available_start(&self) -> f64 {
        self.window.offset
    }
    pub fn available_end(&self) -> f64 {
        self.window
            .until
            .unwrap_or(self.duration)
            .min(self.timeline_duration())
    }
    pub fn position(&self, t: f64) -> Result<f64> {
        ensure!(
            t.is_finite() && t >= self.available_start() && t <= self.available_end(),
            "预览时间无效"
        );
        let last =
            (self.available_end() - self.available_start() - 1. / self.fps.unwrap_or(25.)).max(0.);
        Ok((t - self.available_start()).min(last))
    }

    async fn sample<const N: usize>(
        &self,
        start: f64,
        end: f64,
        args: [&str; N],
        limit: u64,
    ) -> Result<Vec<u8>> {
        ensure!(
            end.is_finite()
                && start < end
                && end <= self.available_end() + 0.001
                && end - start <= 31.,
            "预览时间无效"
        );
        let _permit = PREVIEW_TOOLS.acquire().await?;
        let ffmpeg = executable(&self.store, "ffmpeg").await?;
        self.check_input()?;
        let mut cmd = media_args();
        push(&mut cmd, ["-threads", "1", "-filter_threads", "1", "-ss"]);
        cmd.push(format!("{:.6}", self.position(start)?).into());
        cmd.extend(["-t".into(), format!("{:.6}", end - start).into()]);
        add_input(&mut cmd, self.input.path());
        push(&mut cmd, args);
        let output = tokio::time::timeout(
            Duration::from_secs(30),
            capture(command(&ffmpeg).args(cmd), limit),
        )
        .await??;
        self.check_input()?;
        ensure!(
            output.status.success() && !output.stdout.is_empty(),
            "此处没有可用的预览数据"
        );
        Ok(output.stdout)
    }

    /// Eight real thumbnails per strip, or a short, bounded sequence for looping.
    pub async fn film(&self, start: f64, end: f64, playing: bool) -> Result<Vec<Vec<u8>>> {
        ensure!(
            self.has_video && (!playing || end - start <= 3.001),
            "预览时间无效"
        );
        // A non-integral keyframe offset plus fps=round=up can add a
        // thirteenth frame to a one-second packet. Limit the output itself.
        let frame_limit = ((end - start) * 12.).ceil().clamp(1., 36.).to_string();
        let (width, height, count, rate) = if playing {
            (416, 234, frame_limit.as_str(), 12.)
        } else {
            (176, 99, "8", (8. / (end - start)).min(120.))
        };
        let filter = format!(
            "fps=fps={rate:.6}:start_time=0:round=up,scale={width}:{height}:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1"
        );
        let jpg = self
            .sample(
                start,
                end,
                [
                    "-map",
                    "0:V:0",
                    "-an",
                    "-frames:v",
                    count,
                    "-vf",
                    &filter,
                    "-q:v",
                    "5",
                    "-c:v",
                    "mjpeg",
                    "-threads",
                    "1",
                    "-f",
                    "image2pipe",
                    "pipe:1",
                ],
                4 * 1024 * 1024,
            )
            .await?;
        // The elementary MJPEG stream is produced here, never taken directly from a site.
        let mut frames = Vec::new();
        let mut from = 0;
        for (at, bytes) in jpg.windows(2).enumerate() {
            if bytes == [0xff, 0xd9] {
                let frame = &jpg[from..at + 2];
                ensure!(
                    frame.starts_with(&[0xff, 0xd8]) && frames.len() < 36,
                    "invalid frame sequence"
                );
                frames.push(frame.to_vec());
                from = at + 2;
            }
        }
        ensure!(
            !frames.is_empty() && from == jpg.len(),
            "invalid frame sequence"
        );
        Ok(frames)
    }

    pub async fn waveform(&self, start: f64, end: f64) -> Result<Vec<u8>> {
        ensure!(self.has_audio, "未找到音轨");
        let pcm = self
            .sample(
                start,
                end,
                [
                    "-map",
                    "0:a:0",
                    "-vn",
                    "-ac",
                    "1",
                    "-ar",
                    "8000",
                    "-c:a",
                    "pcm_s16le",
                    "-f",
                    "s16le",
                    "pipe:1",
                ],
                512 * 1024,
            )
            .await?;
        let mut peaks = vec![0_u8; 256];
        let expected = ((end - start) * 8000.).ceil().max(1.) as usize;
        for (i, &pair) in pcm.as_chunks::<2>().0.iter().take(expected).enumerate() {
            let bin = i * peaks.len() / expected;
            let magnitude = i16::from_le_bytes(pair).unsigned_abs();
            peaks[bin] = peaks[bin].max((magnitude / 128).min(255) as u8);
        }
        Ok(peaks)
    }
}
