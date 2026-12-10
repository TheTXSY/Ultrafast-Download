use crate::{
    Asset, AssetKind, Discovery,
    discovery::asset,
    net::{Http, checked, decoded_body, send, validate_url},
    storage::unix_time,
};
use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, header};
use serde::{Deserialize, de::DeserializeOwned};
use url::Url;

pub(crate) const SITE_ORIGIN: &str = "https://www.bilibili.com/";

pub(crate) fn media_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.host_str().is_some_and(|host| {
            host.ends_with(".bilivideo.com")
                || host.ends_with(".bilivideo.cn")
                || (host.starts_with("upos-") && host.ends_with("-mirrorakam.akamaized.net"))
        })
}

pub(crate) fn video_id(url: &Url) -> Option<(&'static str, &str, usize)> {
    if !matches!(
        url.host_str()?,
        "www.bilibili.com" | "bilibili.com" | "m.bilibili.com"
    ) {
        return None;
    }
    let mut segments = url.path_segments()?;
    if segments.next()? != "video" {
        return None;
    }
    let id = segments.next()?;
    let (key, value) = if id.starts_with("BV")
        && id.len() == 12
        && id.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        ("bvid", id)
    } else {
        let value = id.strip_prefix("av")?;
        value.parse::<u64>().ok().filter(|id| *id > 0)?;
        ("aid", value)
    };
    let page = url
        .query_pairs()
        .find(|(key, _)| key == "p")
        .map_or(Some(1), |(_, value)| value.parse().ok())?;
    (page > 0).then_some((key, value, page))
}

#[derive(Deserialize)]
struct ApiReply<T> {
    code: i32,
    data: Option<T>,
}

#[derive(Deserialize)]
struct Video {
    title: String,
    pic: Option<Url>,
    pages: Vec<VideoPart>,
}

#[derive(Deserialize)]
struct VideoPart {
    cid: u64,
    page: usize,
}

#[derive(Deserialize)]
struct Playback {
    format: String,
    #[serde(default)]
    is_preview: u8,
    #[serde(default)]
    durl: Vec<Track>,
    dash: Option<Dash>,
}

#[derive(Deserialize)]
struct Dash {
    #[serde(default, deserialize_with = "optional_tracks")]
    audio: Vec<Track>,
    #[serde(default, deserialize_with = "optional_tracks")]
    video: Vec<Track>,
}

fn optional_tracks<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Track>, D::Error> {
    Ok(Option::<Vec<Track>>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct Track {
    url: Option<String>,
    base_url: Option<String>,
    #[serde(rename = "baseUrl")]
    camel_base_url: Option<String>,
    backup_url: Option<Vec<String>>,
    #[serde(rename = "backupUrl")]
    camel_backup_url: Option<Vec<String>>,
    #[serde(default)]
    bandwidth: u64,
    #[serde(default)]
    codecs: String,
    height: Option<u32>,
}

pub(crate) async fn resolve(http: &Http, key: &str, id: &str, page: usize) -> Result<Discovery> {
    let mut url = Url::parse("https://api.bilibili.com/x/web-interface/view")?;
    url.query_pairs_mut().append_pair(key, id);
    let video: Video = api(http, &url).await?;
    let cid = video
        .pages
        .iter()
        .find(|part| part.page == page)
        .context("Bilibili page not found")?
        .cid;
    let mut playback = Url::parse("https://api.bilibili.com/x/player/playurl")?;
    playback
        .query_pairs_mut()
        .append_pair(key, id)
        .append_pair("cid", &cid.to_string())
        .append_pair("qn", "32");
    let mut progressive_url = playback.clone();
    progressive_url.query_pairs_mut().append_pair("fnval", "0");
    playback.query_pairs_mut().append_pair("fnval", "16");
    let (mp4, dash) = tokio::join!(
        api::<Playback>(http, &progressive_url),
        api::<Playback>(http, &playback)
    );
    let title = if video.pages.len() > 1 {
        format!("{} - P{page}", video.title)
    } else {
        video.title
    };
    let stem: String = title.chars().take(130).collect();
    let mut assets = Vec::new();
    if let Ok(mp4) = mp4
        && mp4.is_preview == 0
        && mp4.format.starts_with("mp4")
        && let [track] = mp4.durl.as_slice()
        && let Some(asset) = playable(http, track, &format!("{stem}.mp4"), AssetKind::Video).await
    {
        assets.push(asset);
    }
    if let Ok(dash) = dash
        && dash.is_preview == 0
        && let Some(dash) = dash.dash
    {
        let audio_track = dash
            .audio
            .iter()
            .filter(|t| t.codecs.is_empty() || t.codecs.starts_with("mp4a"))
            .max_by_key(|t| t.bandwidth);
        let audio = if let Some(track) = audio_track {
            playable(http, track, &format!("{stem} - 音轨.m4a"), AssetKind::Audio).await
        } else {
            None
        };
        if let Some(track) = dash
            .video
            .iter()
            .filter(|t| t.codecs.starts_with("avc1"))
            .max_by_key(|t| (t.height, t.bandwidth))
            && let Some(companion) = audio.as_ref()
        {
            let quality = track
                .height
                .map(|n| format!("{n}p"))
                .unwrap_or_else(|| "分轨".into());
            if let Some(mut item) = playable(
                http,
                track,
                &format!("{stem} - {quality}.mp4"),
                AssetKind::Video,
            )
            .await
            {
                item.companion_audio = Some(companion.url.clone());
                item.bytes = item
                    .bytes
                    .zip(companion.bytes)
                    .and_then(|(a, b)| a.checked_add(b));
                assets.push(item);
            }
        }
        if assets.is_empty()
            && let Some(track) = dash.video.iter().max_by_key(|t| t.bandwidth)
            && let Some(item) = playable(
                http,
                track,
                &format!("{stem} - 仅画面.mp4"),
                AssetKind::Video,
            )
            .await
        {
            assets.push(item);
        }
        if let Some(audio) = audio {
            assets.push(audio);
        }
    }
    ensure!(
        !assets.is_empty(),
        "no full anonymous Bilibili media was reachable"
    );
    if let Some(mut cover) = video.pic
        && cover
            .host_str()
            .is_some_and(|host| host.ends_with(".hdslb.com"))
        && validate_url(&cover, false).is_ok()
        && cover.set_scheme("https").is_ok()
    {
        let mut image = asset(cover, Some(&format!("{stem} - 封面.jpg")));
        image.kind = AssetKind::Image;
        assets.push(image);
    }
    Ok(Discovery {
        title,
        assets,
        note: None,
    })
}

async fn api<T: DeserializeOwned>(http: &Http, url: &Url) -> Result<T> {
    let request = http
        .client(url, false)?
        .get(url.clone())
        .header(header::ACCEPT_ENCODING, "gzip, identity")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::REFERER, SITE_ORIGIN);
    let response = checked(send(request).await?)?;
    ensure!(
        response.url().host_str() == Some("api.bilibili.com"),
        "Bilibili API redirected away"
    );
    let reply: ApiReply<T> = serde_json::from_slice(&decoded_body(response, 1024 * 1024).await?)?;
    ensure!(reply.code == 0, "Bilibili API status {}", reply.code);
    reply.data.context("Bilibili response has no data")
}

fn fresh_media_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    validate_url(&url, false).ok()?;
    let expires = url
        .query_pairs()
        .find(|(key, _)| matches!(key.as_ref(), "deadline" | "expires"))?;
    (media_host(&url) && expires.1.parse::<u64>().ok()? > unix_time().saturating_add(30))
        .then_some(url)
}

async fn playable(http: &Http, track: &Track, title: &str, kind: AssetKind) -> Option<Asset> {
    let primary = track
        .url
        .as_ref()
        .or(track.base_url.as_ref())
        .or(track.camel_base_url.as_ref());
    let backups = track
        .backup_url
        .as_ref()
        .or(track.camel_backup_url.as_ref());
    for raw in primary
        .into_iter()
        .chain(backups.into_iter().flatten())
        .take(3)
    {
        let Some(url) = fresh_media_url(raw) else {
            continue;
        };
        if let Ok((url, bytes)) = probe(http, &url).await {
            let mut output = asset(url, Some(title));
            output.kind = kind;
            output.bytes = Some(bytes);
            return Some(output);
        }
    }
    None
}

async fn probe(http: &Http, url: &Url) -> Result<(Url, u64)> {
    let request = http
        .client(url, false)?
        .get(url.clone())
        .header(header::RANGE, "bytes=0-15")
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::REFERER, SITE_ORIGIN)
        .timeout(std::time::Duration::from_secs(3));
    let response = send(request).await?;
    ensure!(
        response.status() == StatusCode::PARTIAL_CONTENT && media_host(response.url()),
        "Bilibili media did not return a file range"
    );
    let bytes = response
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes 0-15/"))
        .and_then(|total| total.parse::<u64>().ok())
        .filter(|total| *total > 15)
        .context("invalid Bilibili media range")?;
    let final_url = response.url().clone();
    let header = crate::net::bounded_body(response, 16).await?;
    ensure!(
        header.get(4..8) == Some(b"ftyp"),
        "Bilibili range is not an MP4 header"
    );
    Ok((final_url, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_supported_video_links_and_fresh_public_media_are_used() -> Result<()> {
        let page =
            Url::parse("https://www.bilibili.com/video/BV13YpH66ELf/?p=2&spm_id_from=example")?;
        assert_eq!(video_id(&page), Some(("bvid", "BV13YpH66ELf", 2)));
        let av = Url::parse("https://m.bilibili.com/video/av123/")?;
        assert_eq!(video_id(&av), Some(("aid", "123", 1)));
        for other in [
            "https://bilibili.com.example.org/video/BV13YpH66ELf/",
            "https://www.bilibili.com/video/BV13YpH66ELf/?p=0",
        ] {
            assert!(video_id(&Url::parse(other)?).is_none());
        }
        let deadline = unix_time() + 3600;
        for host in [
            "upos-sz-mirrorcosov.bilivideo.com",
            "upos-hz-mirrorakam.akamaized.net",
        ] {
            assert!(
                fresh_media_url(&format!("https://{host}/video.m4s?deadline={deadline}")).is_some()
            );
        }
        assert!(
            fresh_media_url("https://upos-sz-mirrorcosov.bilivideo.com/video.m4s?deadline=1")
                .is_none()
        );
        assert!(
            fresh_media_url(&format!(
                "https://www.example.com/video.m4s?deadline={deadline}"
            ))
            .is_none()
        );
        Ok(())
    }

    #[test]
    fn anonymous_api_can_repeat_fields_and_omit_the_audio_array() -> Result<()> {
        let playback: Playback = serde_json::from_str(
            r#"{
            "format": "flv480", "is_preview": 0,
            "dash": {"audio": null, "video": [{"baseUrl":"one", "base_url":"one", "backupUrl":[], "backup_url":null}]}
        }"#,
        )?;
        let dash = playback.dash.context("missing tracks")?;
        assert!(dash.audio.is_empty());
        assert_eq!(dash.video[0].base_url.as_deref(), Some("one"));
        assert_eq!(dash.video[0].camel_base_url.as_deref(), Some("one"));
        Ok(())
    }
}
