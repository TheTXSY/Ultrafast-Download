mod proxy;

use crate::{
    Asset, AssetKind, Discovery, Store,
    components::{executable, locate, optional_executable},
    discovery::asset,
    media,
    net::{Http, bounded_body, send, validate_url},
    security::command,
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{StatusCode, header};
use serde::Deserialize;
use std::{collections::HashSet, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    time::timeout,
};
use url::Url;

// Read only the direct URLs explicitly published with this anonymous watch page.
pub(crate) async fn youtube_page(http: &Http, id: &str) -> Result<Discovery> {
    let watch = Url::parse(&format!("https://www.youtube.com/watch?v={id}"))?;
    let response = crate::net::checked(
        send(
            http.client(&watch, false)?
                .get(watch)
                .header(header::ACCEPT_ENCODING, "gzip, identity"),
        )
        .await?,
    )?;
    ensure!(
        response.url().host_str() == Some("www.youtube.com"),
        "YouTube 页面被重定向"
    );
    let html = crate::net::decoded_body(response, 2 * 1024 * 1024).await?;
    let html = std::str::from_utf8(&html)?;
    let player = html
        .match_indices("ytInitialPlayerResponse")
        .take(12)
        .find_map(|(pos, name)| {
            let value = html[pos + name.len()..]
                .trim_start()
                .strip_prefix('=')?
                .trim_start();
            let json = serde_json::Deserializer::from_str(value)
                .into_iter::<serde_json::Value>()
                .next()?
                .ok()?;
            (json.pointer("/videoDetails/videoId")?.as_str()? == id).then_some(json)
        })
        .context("页面未提供播放清单")?;
    ensure!(
        player
            .pointer("/playabilityStatus/status")
            .and_then(|v| v.as_str())
            == Some("OK")
            && player
                .pointer("/videoDetails/isLiveContent")
                .and_then(|v| v.as_bool())
                != Some(true),
        "没有可用的公开视频点播格式"
    );
    let mut formats = Vec::new();
    for key in ["formats", "adaptiveFormats"] {
        for item in player["streamingData"][key]
            .as_array()
            .into_iter()
            .flatten()
            .take(200)
        {
            if item.get("drmFamilies").is_some() || item.get("licenseInfos").is_some() {
                continue;
            }
            let Some(url) = item["url"].as_str().and_then(|s| Url::parse(s).ok()) else {
                continue;
            };
            if !url
                .host_str()
                .is_some_and(|h| h.ends_with(".googlevideo.com"))
            {
                continue;
            }
            let mime = item["mimeType"].as_str().unwrap_or("");
            let (ext, audio) = match mime.split(';').next() {
                Some("audio/mp4") => ("m4a", true),
                Some("audio/webm") => ("webm", true),
                Some("video/mp4") => ("mp4", false),
                Some("video/webm") => ("webm", false),
                _ => continue,
            };
            formats.push(Format {
                url: Some(url),
                protocol: Some("https".into()),
                ext: Some(ext.into()),
                vcodec: Some(
                    if audio {
                        "none"
                    } else if mime.contains("avc1") {
                        "avc1"
                    } else {
                        "video"
                    }
                    .into(),
                ),
                acodec: Some(
                    if mime.contains("mp4a") {
                        "mp4a"
                    } else if audio || key == "formats" {
                        "audio"
                    } else {
                        "none"
                    }
                    .into(),
                ),
                height: item["height"].as_u64().and_then(|n| n.try_into().ok()),
                tbr: item["bitrate"].as_f64(),
                has_drm: None,
                filesize: item["contentLength"].as_str().and_then(|s| s.parse().ok()),
            });
        }
    }
    ensure!(!formats.is_empty(), "页面未提供可直接保存的媒体地址");
    let catalog = Catalog {
        title: player
            .pointer("/videoDetails/title")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        availability: None,
        is_live: None,
        kind: None,
        formats,
        single: Format::default(),
    };
    choose(http, catalog, true).await
}

pub(crate) fn available(store: &Store) -> bool {
    locate(store, "yt-dlp").is_some()
}

pub(crate) async fn resolve(http: &Http, store: &Store, source: &Url) -> Result<Discovery> {
    validate_url(source, false)?;
    ensure!(
        source.scheme() == "https",
        "通用媒体解析需要 HTTPS 网页地址。"
    );
    let program = executable(store, "yt-dlp").await?;
    let proxy = proxy::Proxy::start()
        .await
        .context("启动媒体解析的本机连接失败")?;
    let scratch = tempfile::tempdir_in(store.root().join("cache"))?;
    let mut process = command(&program);
    process
        .current_dir(scratch.path())
        .env("TEMP", scratch.path())
        .env("TMP", scratch.path())
        .env("NO_PROXY", "")
        .env("no_proxy", "")
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .env_remove("NODE_OPTIONS")
        .args([
            "--ignore-config",
            "--no-plugin-dirs",
            "--no-remote-components",
            "--no-cookies",
            "--no-cookies-from-browser",
            "--no-cache-dir",
            "--no-playlist",
            "--playlist-items",
            "1",
            "--flat-playlist",
            "--socket-timeout",
            "8",
            "--retries",
            "0",
            "--extractor-retries",
            "0",
            "--color",
            "never",
            "--simulate",
            "--dump-single-json",
            "--proxy",
        ])
        .arg(&proxy.url);
    if let Some(deno) = optional_executable(store, "deno").await? {
        process
            .arg("--js-runtimes")
            .arg(format!("deno:{}", deno.display()))
            .env("DENO_DIR", scratch.path());
    } else if let Some(qjs) = optional_executable(store, "qjs").await? {
        process
            .arg("--js-runtimes")
            .arg(format!("quickjs:{}", qjs.display()));
    } else if let Some(node) = optional_executable(store, "node").await? {
        process
            .arg("--js-runtimes")
            .arg(format!("node:{}", node.display()));
    }
    let mut child = process
        .arg("--")
        .arg(source.as_str())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().context("读取媒体解析结果失败")?;
    let stderr = child.stderr.take().context("读取媒体解析状态失败")?;
    let (status, output, messages) = timeout(Duration::from_secs(30), async {
        tokio::try_join!(
            async { Ok::<_, anyhow::Error>(child.wait().await?) },
            read_limited(stdout, 4 * 1024 * 1024),
            read_limited(stderr, 32 * 1024)
        )
    })
    .await
    .context("媒体解析超时")??;
    drop(proxy);
    if !status.success() {
        let messages = String::from_utf8_lossy(&messages).to_ascii_lowercase();
        if [
            "sign in",
            "login required",
            "log in",
            "not a bot",
            "authentication",
        ]
        .iter()
        .any(|needle| messages.contains(needle))
        {
            bail!("站点要求登录或验证，匿名解析没有拿到视频。");
        }
        if ["unsupported url", "unsupported url scheme"]
            .iter()
            .any(|needle| messages.contains(needle))
        {
            bail!("当前媒体解析器未适配这个地址。");
        }
        bail!("媒体解析器没有返回可用格式。请确认组件已更新，以及网页可匿名访问。");
    }
    let catalog: Catalog = serde_json::from_slice(&output).context("媒体解析结果格式无效")?;
    choose(http, catalog, true).await
}

async fn read_limited(reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut buffer)
        .await?;
    ensure!(buffer.len() <= limit, "媒体解析结果超过大小限制");
    Ok(buffer)
}

#[derive(Deserialize)]
struct Catalog {
    title: Option<String>,
    availability: Option<String>,
    is_live: Option<bool>,
    #[serde(rename = "_type")]
    kind: Option<String>,
    #[serde(default)]
    formats: Vec<Format>,
    #[serde(flatten)]
    single: Format,
}

#[derive(Default, Deserialize)]
struct Format {
    url: Option<Url>,
    protocol: Option<String>,
    ext: Option<String>,
    vcodec: Option<String>,
    acodec: Option<String>,
    height: Option<u32>,
    tbr: Option<f64>,
    has_drm: Option<serde_json::Value>,
    filesize: Option<u64>,
}

impl Format {
    fn kind(&self) -> Option<AssetKind> {
        let source = self.url.as_ref()?;
        if source.scheme() != "https"
            || source.as_str().len() > 8192
            || validate_url(source, false).is_err()
            || self
                .has_drm
                .as_ref()
                .is_some_and(|value| !value.is_null() && value.as_bool() != Some(false))
        {
            return None;
        }
        match self.protocol.as_deref() {
            Some("m3u8" | "m3u8_native" | "dash") if media::is_manifest(source) => {
                return Some(AssetKind::Playlist);
            }
            Some("https" | "http") => (),
            _ => return None,
        }
        let extension = self.ext.as_deref()?;
        match extension {
            "m4a" | "mp3" | "aac" | "opus" | "ogg" | "flac" | "wav" => Some(AssetKind::Audio),
            "mp4" | "webm" | "mkv" | "mov" | "avi" | "ogv" | "m4v" => {
                if self.vcodec.as_deref() == Some("none") {
                    (self.acodec.as_deref() != Some("none")).then_some(AssetKind::Audio)
                } else {
                    Some(AssetKind::Video)
                }
            }
            _ => None,
        }
    }

    fn bitrate(&self) -> f64 {
        self.tbr.unwrap_or_default()
    }
}

async fn choose(http: &Http, mut catalog: Catalog, can_merge: bool) -> Result<Discovery> {
    ensure!(
        catalog.is_live != Some(true)
            && !matches!(catalog.kind.as_deref(), Some("playlist" | "multi_video")),
        "请提交一个点播视频页。"
    );
    ensure!(
        !matches!(
            catalog.availability.as_deref(),
            Some("private" | "needs_auth" | "premium_only" | "subscriber_only")
        ),
        "这个视频需要登录或订阅。"
    );
    if catalog.formats.is_empty() {
        catalog.formats.push(catalog.single);
    }
    let title: String = catalog
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or("媒体素材")
        .chars()
        .take(180)
        .collect();
    let stem: String = title.chars().take(128).collect();
    let mut audio = Vec::new();
    let mut video = Vec::new();
    let mut playlists = Vec::new();
    let mut seen = HashSet::new();
    for format in catalog.formats.iter().take(512) {
        if let (Some(kind), Some(url)) = (format.kind(), &format.url)
            && seen.insert(url)
        {
            match kind {
                AssetKind::Audio => audio.push(format),
                AssetKind::Video => video.push(format),
                AssetKind::Playlist => playlists.push(format),
                _ => (),
            }
        }
    }
    audio.sort_by(|a, b| b.bitrate().total_cmp(&a.bitrate()));
    video.sort_by(|a, b| {
        b.height
            .cmp(&a.height)
            .then_with(|| b.bitrate().total_cmp(&a.bitrate()))
    });
    let mut audio_asset = None;
    let mut merge_audio = None;
    for format in audio.iter().take(6) {
        if audio_asset.is_some() && (!can_merge || format.ext.as_deref() != Some("m4a")) {
            continue;
        }
        if let Some(item) = reachable(http, format, &stem, " - 音轨", AssetKind::Audio).await {
            if can_merge
                && format.ext.as_deref() == Some("m4a")
                && format
                    .acodec
                    .as_deref()
                    .is_some_and(|codec| codec.starts_with("mp4a"))
            {
                merge_audio = Some(item.clone());
            }
            audio_asset.get_or_insert(item);
            if merge_audio.is_some() || !can_merge {
                break;
            }
        }
    }

    let mut assets = Vec::new();
    let mut heights = HashSet::new();
    // Keep at least one progressive format whenever the site provides it.
    for format in video
        .iter()
        .filter(|format| format.acodec.as_deref() != Some("none"))
        .take(6)
    {
        if heights.contains(&format.height) {
            continue;
        }
        let label = format
            .height
            .map(|height| format!(" - {height}p"))
            .unwrap_or_default();
        if let Some(item) = reachable(http, format, &stem, &label, AssetKind::Video).await {
            heights.insert(format.height);
            assets.push(item);
            if assets.len() >= 3 {
                break;
            }
        }
    }
    if let Some(companion) = merge_audio.as_ref() {
        for format in video
            .iter()
            .filter(|format| {
                format.acodec.as_deref() == Some("none")
                    && format.ext.as_deref() == Some("mp4")
                    && format
                        .vcodec
                        .as_deref()
                        .is_some_and(|codec| codec.starts_with("avc1"))
            })
            .take(6)
        {
            if heights.contains(&format.height) {
                continue;
            }
            let label = format
                .height
                .map(|height| format!(" - {height}p"))
                .unwrap_or_default();
            if let Some(mut item) = reachable(http, format, &stem, &label, AssetKind::Video).await {
                heights.insert(format.height);
                item.companion_audio = Some(companion.url.clone());
                item.bytes = item
                    .bytes
                    .zip(companion.bytes)
                    .and_then(|(video, audio)| video.checked_add(audio));
                assets.push(item);
                if assets.len() >= 5 {
                    break;
                }
            }
        }
    }
    for (index, format) in playlists.into_iter().take(2).enumerate() {
        let label = format.height.map_or_else(
            || format!(" - 流媒体 {}", index + 1),
            |height| format!(" - 流媒体 {height}p"),
        );
        if let Some(item) = reachable(http, format, &stem, &label, AssetKind::Playlist).await {
            assets.push(item);
        }
    }
    if let Some(item) = audio_asset {
        assets.push(item);
    }
    ensure!(!assets.is_empty(), "站点没有返回 UFD 可以直接读取的格式。");
    let note = if assets.iter().any(|asset| asset.companion_audio.is_some()) {
        Some("兼容的分轨视频会直接合并成带声音的 MP4。".to_owned())
    } else if !assets
        .iter()
        .any(|asset| matches!(asset.kind, AssetKind::Video | AssetKind::Playlist))
    {
        Some("这个页面目前只提供可保存的音轨。".to_owned())
    } else {
        None
    };
    Ok(Discovery {
        title,
        assets,
        note,
    })
}

async fn reachable(
    http: &Http,
    format: &Format,
    stem: &str,
    label: &str,
    kind: AssetKind,
) -> Option<Asset> {
    let url = format.url.as_ref()?;
    let request = http
        .client(url, false)
        .ok()?
        .get(url.clone())
        .header(header::ACCEPT_ENCODING, "identity")
        .timeout(Duration::from_secs(4));
    if kind == AssetKind::Playlist {
        let response = send(request).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = bounded_body(response, 1024 * 1024).await.ok()?;
        let text = std::str::from_utf8(&body)
            .ok()?
            .trim_start_matches('\u{feff}')
            .trim_start();
        if (!text.starts_with("#EXTM3U") && !text.contains("<MPD"))
            || text.contains("#EXT-X-KEY:")
            || text.contains("ContentProtection")
        {
            return None;
        }
    } else {
        let mut response = send(request.header(header::RANGE, "bytes=0-0"))
            .await
            .ok()?;
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)?
            .to_str()
            .ok()?;
        if !matches!(
            response.status(),
            StatusCode::OK | StatusCode::PARTIAL_CONTENT
        ) || !(content_type.starts_with("video/")
            || content_type.starts_with("audio/")
            || content_type.starts_with("application/octet-stream")
            || content_type.starts_with("application/ogg"))
        {
            return None;
        }
        if response.chunk().await.ok()??.is_empty() {
            return None;
        }
    }
    let ext = format.ext.as_deref().filter(|value| {
        value.len() <= 8 && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })?;
    let mut item = asset(url.clone(), Some(&format!("{stem}{label}.{ext}")));
    item.kind = kind;
    item.bytes = format.filesize;
    Some(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_metadata_accepts_progressive_files_and_rejects_protected_or_untrusted_sources()
    -> Result<()> {
        let formats: Vec<Format> = serde_json::from_str(
            r#"[
            {"url":"https://media.example.org/clip","ext":"mp4","protocol":"https","vcodec":"avc1","acodec":"mp4a"},
            {"url":"https://media.example.org/stereo","ext":"webm","protocol":"https","vcodec":"none","acodec":"opus"},
            {"url":"https://media.example.org/archive.avi","ext":"avi","protocol":"https"},
            {"url":"https://media.example.org/manifest.m3u8","ext":"mp4","protocol":"m3u8_native"},
            {"url":"https://media.example.org/clip","ext":"mp4","protocol":"https","has_drm":true},
            {"url":"https://media.example.org/clip","ext":"mp4","protocol":"https","has_drm":"maybe"},
            {"url":"https://media.example.org/clip","ext":"mp4","protocol":"http_dash_segments"},
            {"url":"https://127.0.0.1/clip.mp4","ext":"mp4","protocol":"https"}
        ]"#,
        )?;
        assert_eq!(
            formats.iter().map(Format::kind).collect::<Vec<_>>(),
            [
                Some(AssetKind::Video),
                Some(AssetKind::Audio),
                Some(AssetKind::Video),
                Some(AssetKind::Playlist),
                None,
                None,
                None,
                None,
            ]
        );
        Ok(())
    }
}
