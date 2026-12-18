use super::{
    AssetKind, mime_kind, path_kind,
    structured::{Emit, media_name},
};
use dom_query::Document;

#[derive(Default)]
struct SocialMedia {
    url: Option<String>,
    secure: Option<String>,
    mime: Option<String>,
}

impl SocialMedia {
    fn emit(&self, family: AssetKind, push: Emit<'_>) {
        for u in [&self.secure, &self.url].into_iter().flatten() {
            let path = u.split(['?', '#']).next().unwrap_or("");
            let kind = match self.mime.as_deref() {
                Some(mime) => mime_kind(mime),
                None => Some(path_kind(path)),
            };
            if let Some(k) = kind
                && (k == family || k == AssetKind::Playlist)
            {
                push(u, media_name(u, self.mime.as_deref(), None, None), Some(k));
            }
        }
    }
}

pub(super) fn extract(doc: &Document, push: Emit<'_>) {
    let mut video = SocialMedia::default();
    let mut audio = SocialMedia::default();
    let mut twitter = SocialMedia::default();
    for n in doc
        .select("meta[content][property],meta[content][name]")
        .nodes()
        .iter()
        .take(1024)
    {
        let Some(key) = n.attr("property").or_else(|| n.attr("name")) else {
            continue;
        };
        let Some(value) = n.attr("content") else {
            continue;
        };
        let key = key.to_ascii_lowercase();
        let (group, field, kind) = if let Some(k) = key.strip_prefix("og:video") {
            (&mut video, k, AssetKind::Video)
        } else if let Some(k) = key.strip_prefix("og:audio") {
            (&mut audio, k, AssetKind::Audio)
        } else {
            match key.as_str() {
                "twitter:player:stream" => twitter.url = Some(value.to_string()),
                "twitter:player:stream:content_type" => twitter.mime = Some(value.to_string()),
                _ => (),
            }
            continue;
        };
        match field {
            "" | ":url" if group.url.as_deref() == Some(value.as_ref()) => (),
            "" | ":url" => {
                group.emit(kind, push);
                *group = SocialMedia {
                    url: Some(value.to_string()),
                    ..Default::default()
                };
            }
            ":secure_url" => group.secure = Some(value.to_string()),
            ":type" => group.mime = Some(value.to_string()),
            _ => (),
        }
    }
    video.emit(AssetKind::Video, push);
    audio.emit(AssetKind::Audio, push);
    twitter.emit(AssetKind::Video, push);
    twitter.emit(AssetKind::Audio, push);

    for n in doc
        .select("[itemprop~=contentUrl]")
        .nodes()
        .iter()
        .take(256)
    {
        let Some(parent) = n
            .ancestors_it(Some(32))
            .find(|p| p.attr("itemscope").is_some())
        else {
            continue;
        };
        let Some(types) = parent.attr("itemtype") else {
            continue;
        };
        let kind = types.split_ascii_whitespace().find_map(|ty| {
            match ty
                .strip_prefix("https://schema.org/")
                .or_else(|| ty.strip_prefix("http://schema.org/"))?
            {
                "VideoObject" => Some(AssetKind::Video),
                "AudioObject" | "MusicRecording" => Some(AssetKind::Audio),
                "ImageObject" | "Photograph" => Some(AssetKind::Image),
                "DataDownload" | "DigitalDocument" | "3DModel" => Some(AssetKind::File),
                _ => None,
            }
        });
        if let Some(k) = kind
            && let Some(value) = ["content", "href", "src"].iter().find_map(|a| n.attr(a))
        {
            push(&value, None, Some(k));
        }
    }
}
