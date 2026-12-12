use crate::{
    NvidiaMode, NvidiaModel, NvidiaQuality, NvidiaSize, Store, cancel::operation,
    components::executable, security::command, storage::ensure_regular_file,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, sync::Semaphore, time::timeout};
use tokio_util::sync::CancellationToken;

static RTX_ENCODER: Semaphore = Semaphore::const_new(1);

#[derive(Deserialize)]
struct Probe {
    streams: Vec<Video>,
    format: Format,
}

#[derive(Deserialize)]
struct Format {
    format_name: String,
    #[serde(default)]
    duration: String,
}

#[derive(Deserialize)]
struct Video {
    width: u32,
    height: u32,
    #[serde(default)]
    codec_name: String,
    #[serde(default)]
    sample_aspect_ratio: String,
    #[serde(default)]
    color_transfer: String,
    #[serde(default)]
    nb_frames: String,
    #[serde(default)]
    avg_frame_rate: String,
    #[serde(default)]
    duration: String,
}

impl Probe {
    fn frame_count(&self) -> Option<u64> {
        let video = self.streams.first()?;
        if let Ok(frames) = video.nb_frames.parse::<u64>() {
            return (frames > 0).then_some(frames);
        }
        let duration = video
            .duration
            .parse::<f64>()
            .or_else(|_| self.format.duration.parse())
            .ok()?;
        let (rate, base) = video.avg_frame_rate.split_once('/')?;
        let frames = duration * rate.parse::<f64>().ok()? / base.parse::<f64>().ok()?;
        (frames.is_finite() && frames >= 1.0).then(|| frames.round() as u64)
    }
}

async fn probe(store: &Store, path: &Path, cancel: &CancellationToken) -> Result<Probe> {
    let ffprobe = executable(store, "ffprobe")
        .await
        .context("请启用「转码与剪辑」以读取视频尺寸")?;
    let mut process = command(&ffprobe);
    process
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,matroska,webm",
            "-select_streams",
            "V",
            "-show_entries",
            "stream=width,height,codec_name,sample_aspect_ratio,color_transfer,nb_frames,avg_frame_rate,duration:format=format_name,duration",
            "-of",
            "json",
        ])
        .arg(path);
    let result = operation(
        cancel,
        timeout(
            Duration::from_secs(20),
            crate::components::capture(&mut process, 128 * 1024),
        ),
    )
    .await???;
    ensure!(
        result.status.success(),
        "无法读取 MP4、MOV、MKV 或 WebM 视频"
    );
    let info: Probe = serde_json::from_slice(&result.stdout)?;
    ensure!(info.streams.len() == 1, "超分辨率需要一个视频轨道");
    Ok(info)
}

fn upscale_size(width: u32, height: u32, aspect: &str, size: NvidiaSize) -> Result<(u32, u32)> {
    ensure!(width > 0 && height > 0, "无法确定原视频尺寸");
    let sar = aspect.split_once(':').and_then(|(num, den)| {
        let (num, den) = (num.parse::<u32>().ok()?, den.parse::<u32>().ok()?);
        (num > 0 && den > 0).then(|| f64::from(num) / f64::from(den))
    });
    let display_width = f64::from(width) * sar.unwrap_or(1.0);
    let (max_w, max_h) = if display_width < f64::from(height) {
        (2160, 3840)
    } else {
        (3840, 2160)
    };
    let scale = match size {
        NvidiaSize::Scale { factor } => {
            ensure!((2..=4).contains(&factor), "请选择 2×、3× 或 4× 放大");
            f64::from(factor)
        }
        NvidiaSize::Fit {
            width: target_w,
            height: target_h,
        } => {
            ensure!(target_w > 0 && target_h > 0, "请输入有效的目标分辨率");
            (f64::from(target_w) / display_width).min(f64::from(target_h) / f64::from(height))
        }
    }
    .min(f64::from(max_w) / display_width)
    .min(f64::from(max_h) / f64::from(height));
    ensure!(scale > 1.0, "目标分辨率需要大于原片，并在 4K 范围以内");
    let even = |value: f64| ((value * scale / 2.0 + 1e-9).floor() as u32) * 2;
    let target = (even(display_width), even(f64::from(height)));
    ensure!(
        target.0 > 0 && target.1 > 0 && target != (width, height),
        "无可用的放大尺寸"
    );
    Ok(target)
}

fn status_line(line: &[u8], frames_hint: Option<u64>) -> Option<(f64, Option<u64>)> {
    let line = std::str::from_utf8(line).ok()?.trim_start();
    let (read_percent, counters) = line.strip_prefix('[')?.split_once("%]")?;
    let percent: f64 = read_percent.parse().ok()?;
    let (frames, speed) = counters.trim_start().split_once(" frames: ")?;
    let (encoded, total) = frames.split_once('/').unwrap_or((frames, ""));
    let encoded: u64 = encoded.parse().ok()?;
    // The leading percentage can reach 100 while encoded frames are still pending.
    if let Some(total) = total.parse::<u64>().ok().or(frames_hint).filter(|n| *n > 0) {
        let ratio = (encoded as f64 / total as f64).min(0.99);
        let fps: f64 = speed.split_once(" fps")?.0.parse().ok()?;
        let remaining = (fps.is_finite() && fps > 0.0 && encoded > 0 && encoded < total)
            .then(|| ((total - encoded) as f64 / fps).ceil() as u64);
        return Some((ratio, remaining));
    }
    if !(0.0..100.0).contains(&percent) {
        return None;
    }
    let remaining = line.split_once(", remain ").and_then(|(_, rest)| {
        let mut parts = rest
            .split(|c: char| !(c.is_ascii_digit() || c == ':'))
            .next()?
            .split(':');
        let hours: u64 = parts.next()?.parse().ok()?;
        let minutes: u64 = parts.next()?.parse().ok()?;
        let seconds: u64 = parts.next()?.parse().ok()?;
        (minutes < 60 && seconds < 60 && parts.next().is_none()).then(|| {
            hours
                .saturating_mul(3600)
                .saturating_add(minutes * 60 + seconds)
        })
    });
    Some((percent / 100.0, remaining))
}

pub(super) async fn upscale(
    store: &Store,
    input: &Path,
    output: &Path,
    (size, mode, model, quality): (NvidiaSize, NvidiaMode, NvidiaModel, NvidiaQuality),
    progress: &mut (dyn FnMut(f64, Option<u64>) + Send),
    cancel: &CancellationToken,
) -> Result<()> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "NVIDIA 超分辨率当前支持 Windows x64"
    );
    let encoder = executable(store, "NVEncC64")
        .await
        .context("请先启用 NVIDIA RTX 超分辨率组件")?;
    let source = probe(store, input, cancel).await?;
    let frames_hint = source.frame_count();
    let video = &source.streams[0];
    ensure!(
        !matches!(video.color_transfer.as_str(), "smpte2084" | "arib-std-b67"),
        "此超分辨率流程当前支持 SDR 视频"
    );
    let format = match source.format.format_name.as_str() {
        "mov,mp4,m4a,3gp,3g2,mj2" => "mov",
        "matroska,webm" => "matroska",
        _ => anyhow::bail!("超分辨率支持 MP4、MOV、MKV 和 WebM 视频"),
    };
    let (width, height) =
        upscale_size(video.width, video.height, &video.sample_aspect_ratio, size)?;
    let dimensions = format!("{width}x{height}");
    let decoder = match video.codec_name.as_str() {
        "h264" | "hevc" | "av1" | "vp9" => "--avhw",
        _ => "--avsw",
    };
    let _gpu = operation(cancel, RTX_ENCODER.acquire()).await??;
    let speed = match mode {
        NvidiaMode::Lite => "24",
        NvidiaMode::Balanced => "60",
        NvidiaMode::Boosted => "0",
    };
    let filter = match model {
        NvidiaModel::Quality3 => "algo=ngx-vsr,vsr-quality=3",
        NvidiaModel::Quality4 => "algo=ngx-vsr,vsr-quality=4",
    };
    let target_quality = match quality {
        NvidiaQuality::High => "18",
        NvidiaQuality::Maximum => "15",
    };
    if output.try_exists()? {
        ensure_regular_file(output)?;
        tokio::fs::remove_file(output).await?;
    }
    let mut process = command(&encoder);
    process
        .args([
            decoder,
            "--input-format",
            format,
            "--input-option",
            "protocol_whitelist:file",
            "--avsync",
            "vfr",
            "--codec",
            "hevc",
            "--preset",
            "p5",
            "--qvbr",
            target_quality,
            "--colormatrix",
            "auto",
            "--colorprim",
            "auto",
            "--transfer",
            "auto",
            "--colorrange",
            "auto",
            "--audio-copy",
            "--sub-copy",
            "--chapter-copy",
            "--vpp-resize",
            filter,
            "--max-procfps",
            speed,
            "--output-res",
            &dimensions,
            "--sar",
            "1:1",
            "--output-format",
            "matroska",
            "-i",
        ])
        .arg(input)
        .arg("-o")
        .arg(output)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = process.spawn().context("无法启动 NVIDIA 超分辨率组件")?;
    let mut stderr = child.stderr.take().context("无法读取 NVIDIA 处理状态")?;
    let report = async {
        let mut tail = Vec::new();
        let mut line = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let count = stderr.read(&mut buffer).await?;
            if count == 0 {
                return Ok::<_, std::io::Error>(tail);
            }
            tail.extend_from_slice(&buffer[..count]);
            for byte in &buffer[..count] {
                if matches!(byte, b'\n' | b'\r') {
                    if let Some((fraction, remaining)) = status_line(&line, frames_hint) {
                        progress(fraction, remaining);
                    }
                    line.clear();
                } else if line.len() < 4096 {
                    line.push(*byte);
                }
            }
            if tail.len() > 8192 {
                tail.drain(..tail.len() - 8192);
            }
        }
    };
    let finish = async { tokio::try_join!(child.wait(), report) };
    let (status, diagnostics) =
        match operation(cancel, timeout(Duration::from_secs(8 * 3600), finish)).await {
            Ok(Ok(result)) => result?,
            outcome => {
                child.kill().await.context("无法停止 NVIDIA 超分辨率处理")?;
                return match outcome {
                    Err(error) => Err(error),
                    _ => anyhow::bail!("NVIDIA 超分辨率处理超时"),
                };
            }
        };
    let diagnostics = String::from_utf8_lossy(&diagnostics);
    ensure!(
        status.success(),
        "NVIDIA RTX 超分辨率失败，请检查显卡驱动。{}",
        diagnostics
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
    );
    let finished = probe(store, output, cancel).await?;
    let video = &finished.streams[0];
    ensure!(
        (video.width, video.height) == (width, height),
        "输出视频尺寸与请求不符"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtx_output_preserves_aspect_and_stays_within_four_k() {
        assert_eq!(
            upscale_size(1280, 720, "1:1", NvidiaSize::Scale { factor: 2 }).unwrap(),
            (2560, 1440)
        );
        assert_eq!(
            upscale_size(1080, 1920, "1:1", NvidiaSize::Scale { factor: 4 }).unwrap(),
            (2160, 3840)
        );
        assert_eq!(
            upscale_size(
                640,
                480,
                "1:1",
                NvidiaSize::Fit {
                    width: 1920,
                    height: 1080
                }
            )
            .unwrap(),
            (1440, 1080)
        );
        assert!(upscale_size(3840, 2160, "1:1", NvidiaSize::default()).is_err());
        assert!(
            upscale_size(
                1920,
                1080,
                "1:1",
                NvidiaSize::Fit {
                    width: 1280,
                    height: 720
                }
            )
            .is_err()
        );
        assert_eq!(
            upscale_size(
                852,
                480,
                "640:639",
                NvidiaSize::Fit {
                    width: 1920,
                    height: 1080
                }
            )
            .unwrap(),
            (1920, 1080)
        );
    }

    #[test]
    fn reads_nvidia_progress_and_estimates() {
        assert_eq!(
            status_line(
                b"[100.0%] 24/96 frames: 18.90 fps, 1451 kbps, remain 0:00:00, GPU 80%",
                None
            ),
            Some((0.25, Some(4)))
        );
        assert_eq!(
            status_line(b"[50.0%] 48 frames: 24.00 fps", None),
            Some((0.5, None))
        );
        assert_eq!(
            status_line(b"[100.0%] 48 frames: 24.00 fps", Some(120)),
            Some((0.4, Some(3)))
        );
        assert_eq!(status_line(b"[invalid%] remain 0:00:30", None), None);
    }
}
