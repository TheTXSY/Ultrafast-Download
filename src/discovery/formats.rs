//! Suffixes are discovery hints only. Transfer, inspection and media decoders
//! independently validate the server response and the bytes on disk.
use crate::{Asset, AssetContext, AssetKind, AssetRole};
use std::borrow::Cow;

fn extension(path: &str) -> Option<Cow<'_, str>> {
    let (_, ext) = path.rsplit_once('.')?;
    if ext.is_empty() || ext.len() > 20 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(if ext.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(ext.to_ascii_lowercase())
    } else {
        Cow::Borrowed(ext)
    })
}

// Build the fast match and the picker parity table from the same declarations.
macro_rules! formats {
    ($($($suffix:literal)|+ => $category:expr,)+) => {
        fn classify(path: &str) -> Option<(AssetKind, Option<AssetRole>)> {
            Some(match extension(path)?.as_ref() {
                $($($suffix)|+ => $category,)+
                _ => return None,
            })
        }

        #[cfg(test)]
        const SUFFIXES: &[&str] = &[$($($suffix,)+)+];
    };
}

formats! {
    "m3u8" | "mpd" => (AssetKind::Playlist, None),
    "3g2" | "3gp" | "3gpp" | "3gpp2" | "asf" | "av1" | "avi" | "divx" | "dv" | "f4v" | "flv" |
        "h264" | "h265" | "h266" | "hevc" | "ivf" | "m2p" | "m2t" | "m2ts" | "m2v" | "m4v" |
        "mjpeg" | "mjpg" | "mk3d" | "mkv" | "mov" | "mp4" | "mpe" | "mpeg" | "mpegts" | "mpg" |
        "mpv" | "mts" | "mxf" | "nut" | "ogm" | "ogv" | "qt" | "rm" | "rmvb" | "ts" | "vob" |
        "vvc" | "webm" | "wmv" | "y4m" => (AssetKind::Video, None),
    "aac" | "aacp" | "aax" | "ac3" | "ac4" | "adts" | "aif" | "aifc" | "aiff" | "alac" |
        "amr" | "ape" | "au" | "awb" | "bwf" | "caf" | "dff" | "dsf" | "dts" | "dtsma" |
        "eac3" | "flac" | "it" | "m4a" | "m4b" | "m4p" | "m4r" | "mid" | "midi" | "mka" |
        "mod" | "mp1" | "mp2" | "mp3" | "mp4a" | "mpc" | "oga" | "ogg" | "oma" | "opus" |
        "ra" | "rf64" | "s3m" | "snd" | "spx" | "tak" | "tta" | "voc" | "wav" | "weba" |
        "wma" | "wv" | "xm" => (AssetKind::Audio, None),
    "apng" | "arw" | "avif" | "avifs" | "bmp" | "cr2" | "cr3" | "cur" | "dds" | "dng" | "exr" |
        "gif" | "hdr" | "heic" | "heif" | "hif" | "icns" | "ico" | "j2k" | "jfif" | "jp2" |
        "jpe" | "jpeg" | "jpg" | "jph" | "jxl" | "jxr" | "nef" | "nrw" | "orf" | "pam" |
        "pbm" | "pcx" | "pef" | "pgm" | "png" | "pnm" | "ppm" | "qoi" | "raf" | "rw2" | "sr2" |
        "srw" | "svg" | "svgz" | "tga" | "tif" | "tiff" | "webp" | "x3f" | "xbm" | "xpm" => (AssetKind::Image, None),
    "ass" | "bcc" | "dfxp" | "itt" | "json3" | "lrc" | "mks" | "sami" | "sbv" | "scc" | "smi" | "srt" | "ssa" |
        "sub" | "sup" | "ttml" | "vtt" | "webvtt" => (AssetKind::File, Some(AssetRole::Subtitles)),
    "azw" | "azw3" | "bib" | "cbr" | "cbz" | "chm" | "djvu" | "doc" | "docm" | "docx" | "dot" |
        "dotx" | "eml" | "enex" | "epub" | "fb2" | "ics" | "key" | "kfx" | "markdown" | "md" |
        "mm" | "mobi" | "msg" | "numbers" | "odf" | "odg" | "odp" | "ods" | "odt" | "one" |
        "opml" | "oxps" | "pages" | "pdf" | "pot" | "potx" | "pps" | "ppsx" | "ppt" | "pptm" |
        "pptx" | "ps" | "rst" | "rtf" | "tex" | "txt" | "vcf" | "xls" | "xlsb" | "xlsm" |
        "xlsx" | "xltx" | "xmind" | "xps" => (AssetKind::File, Some(AssetRole::Documents)),
    "bdf" | "eot" | "fnt" | "fon" | "otc" | "otf" | "pcf" | "pfa" | "pfb" | "pfm" | "ttc" |
        "ttf" | "woff" | "woff2" => (AssetKind::File, Some(AssetRole::Fonts)),
    "3dm" | "3ds" | "3mf" | "abc" | "abr" | "aep" | "afdesign" | "afphoto" | "afpub" | "ai" |
        "ase" | "aseprite" | "basis" | "blend" | "c4d" | "cdr" | "clip" | "cube" | "dae" |
        "drawio" | "drp" | "dwg" | "dxf" | "eps" | "fbx" | "fcpxml" | "fig" | "glb" | "gltf" |
        "godot" | "idml" | "ifc" | "iges" | "igs" | "indd" | "kra" | "ktx" | "ktx2" | "las" |
        "laz" | "lottie" | "lut" | "ma" | "max" | "mb" | "mogrt" | "mtl" | "obj" | "ply" |
        "procreate" | "prproj" | "psb" | "psd" | "psdt" | "riv" | "rvt" | "sketch" | "skp" | "ora" |
        "spine" | "step" | "stl" | "stp" | "unitypackage" | "usd" | "usda" | "usdc" | "usdz" |
        "vdb" | "vsd" | "vsdx" | "xcf" | "xd" | "ztl" => (AssetKind::File, Some(AssetRole::Graphics)),
    "caffemodel" | "ckpt" | "ggml" | "gguf" | "keras" | "mlmodel" | "mlmodelc" | "mlpackage" |
        "model" | "msgpack" | "onnx" | "params" | "pb" | "pt" | "pth" | "safetensors" |
        "tflite" => (AssetKind::File, Some(AssetRole::Models)),
    "arff" | "arrow" | "avro" | "csv" | "db" | "dbf" | "dta" | "feather" | "fits" | "geojson" |
        "gpx" | "h5" | "hdf5" | "json" | "jsonl" | "kml" | "kmz" | "log" | "mat" | "mbtiles" |
        "mol" | "nc" | "ndjson" | "ndx" | "npy" | "npz" | "orc" | "parquet" | "pcap" |
        "pickle" | "pkl" | "proto" | "rdata" | "rds" | "sav" | "sdf" | "shp" | "sql" |
        "sqlite" | "sqlite3" | "toml" | "topojson" | "tsv" | "xml" | "yaml" | "yml" => (AssetKind::File, Some(AssetRole::Data)),
    "7z" | "ace" | "arj" | "br" | "bz" | "bz2" | "cab" | "cpio" | "ear" | "gz" | "img" |
        "iso" | "jar" | "lz" | "lz4" | "lzma" | "lzo" | "ova" | "ovf" | "qcow2" | "rar" |
        "tar" | "tarball" | "tbz2" | "tgz" | "torrent" | "txz" | "tzst" | "vhd" | "vhdx" |
        "vmdk" | "war" | "xz" | "zip" | "zst" | "zstd" => (AssetKind::File, Some(AssetRole::Archives)),
    "aab" | "apk" | "apks" | "appimage" | "appx" | "appxbundle" | "crx" | "deb" | "dll" |
        "dmg" | "dylib" | "exe" | "flatpak" | "flatpakref" | "ipa" | "msi" | "msix" |
        "msixbundle" | "msp" | "nupkg" | "pkg" | "rpm" | "snap" | "so" | "vsix" | "wasm" |
        "whl" | "xapk" | "xpi" => (AssetKind::File, Some(AssetRole::Software)),
    "asc" | "bash" | "bat" | "c" | "cc" | "cmd" | "cpp" | "cs" | "css" | "dart" | "diff" |
        "go" | "h" | "hpp" | "ipynb" | "java" | "js" | "jsx" | "kt" | "less" | "lua" | "md5" |
        "mjs" | "patch" | "pl" | "ps1" | "py" | "r" | "rb" | "rs" | "sass" | "scala" | "scss" |
        "sh" | "sha1" | "sha256" | "sha512" | "sig" | "swift" | "tsx" | "vue" => (AssetKind::File, Some(AssetRole::Source)),
    "bin" | "dat" | "m4s" | "raw" => (AssetKind::File, None),
}

pub(crate) fn path_kind(path: &str) -> AssetKind {
    classify(path).map_or(AssetKind::File, |(kind, _)| kind)
}
pub(crate) fn direct_extension(path: &str) -> bool {
    classify(path).is_some()
}

// A display title often comes from alt text or an aria-label. Never promote
// such a label to an executable, script or active document by guessing a suffix.
pub(crate) fn suggested_extension(path: &str) -> Option<Cow<'_, str>> {
    let suffix = extension(path)?;
    if matches!(
        classify(path),
        Some(
            (AssetKind::Video | AssetKind::Audio | AssetKind::Image, _)
                | (
                    _,
                    Some(AssetRole::Subtitles | AssetRole::Fonts | AssetRole::Models)
                )
        )
    ) || matches!(
        suffix.as_ref(),
        "pdf"
            | "docx"
            | "pptx"
            | "xlsx"
            | "epub"
            | "txt"
            | "md"
            | "zip"
            | "7z"
            | "rar"
            | "tar"
            | "gz"
            | "xz"
            | "zst"
            | "psd"
            | "glb"
            | "gltf"
            | "blend"
            | "obj"
            | "stl"
            | "json"
            | "csv"
            | "tsv"
            | "parquet"
    ) {
        Some(suffix)
    } else {
        None
    }
}
pub(crate) fn is_visual_style(path: &str) -> bool {
    matches!(
        classify(path),
        Some((AssetKind::Image, _) | (_, Some(AssetRole::Fonts)))
    )
}

pub(super) fn classify_file(asset: &mut Asset) {
    if asset.kind != AssetKind::File || asset.context.as_ref().is_some_and(|c| c.player.is_some()) {
        return;
    }
    for value in [&asset.title[..], asset.url.path()] {
        if let Some((_, Some(role))) = classify(value) {
            let detail = extension(value).map(|ext| ext.to_ascii_uppercase());
            asset.context = Some(Box::new(AssetContext {
                role,
                player: None,
                detail,
            }));
            return;
        }
    }
}

// Only a bounded file name, never the whole query string, may become a title.
pub(super) fn query_filename(url: &url::Url) -> Option<String> {
    if url.query()?.len() > 8192 {
        return None;
    }
    url.query_pairs().take(64).find_map(|(key, value)| {
        (matches!(
            key.to_ascii_lowercase().as_str(),
            "filename" | "file_name" | "download" | "attachment" | "file"
        ) && value.len() <= 255
            && direct_extension(&value)
            && !value.contains(['/', '\\', '?', '#'])
            && crate::safe_filename(&value) == value)
            .then(|| value.into_owned())
    })
}

pub(crate) fn is_caption(url: &url::Url) -> bool {
    matches!(classify(url.path()), Some((_, Some(AssetRole::Subtitles))))
}

pub(super) fn mime_kind(value: &str) -> Option<AssetKind> {
    let value = value.split(';').next()?.trim().to_ascii_lowercase();
    if value.contains("mpegurl")
        || value.ends_with("dash+xml")
        || value == "video/vnd.mpeg.dash.mpd"
    {
        Some(AssetKind::Playlist)
    } else if value.starts_with("video/") {
        Some(AssetKind::Video)
    } else if value.starts_with("audio/") {
        Some(AssetKind::Audio)
    } else if value.starts_with("image/") {
        Some(AssetKind::Image)
    } else if value.starts_with("font/")
        || value.starts_with("model/")
        || mime_extension(&value).is_some()
    {
        Some(AssetKind::File)
    } else {
        None
    }
}

pub(super) fn mime_extension(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "video/x-matroska" => "mkv",
        "video/mp2t" => "ts",
        "video/mpeg" => "mpg",
        "video/x-msvideo" => "avi",
        "video/x-ms-wmv" => "wmv",
        "video/x-flv" => "flv",
        "video/ogg" => "ogv",
        "video/3gpp" => "3gp",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/aac" | "audio/aacp" => "aac",
        "audio/webm" => "weba",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/opus" => "opus",
        "audio/x-aiff" | "audio/aiff" => "aiff",
        "audio/midi" => "mid",
        "audio/x-ms-wma" => "wma",
        "audio/ac3" => "ac3",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/avif" => "avif",
        "image/heif" => "heif",
        "image/heic" => "heic",
        "image/jxl" => "jxl",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/svg+xml" => "svg",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "application/pdf" => "pdf",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/x-7z-compressed" => "7z",
        "application/gzip" => "gz",
        "application/x-tar" => "tar",
        "application/x-rar-compressed" | "application/vnd.rar" => "rar",
        "font/ttf" | "application/x-font-ttf" => "ttf",
        "font/otf" => "otf",
        "font/woff" | "application/font-woff" => "woff",
        "font/woff2" => "woff2",
        "model/gltf+json" => "gltf",
        "model/gltf-binary" => "glb",
        "model/stl" => "stl",
        "model/vnd.usdz+zip" => "usdz",
        "model/obj" => "obj",
        "model/3mf" => "3mf",
        "text/vtt" => "vtt",
        "application/x-subrip" => "srt",
        "application/ttml+xml" => "ttml",
        "text/csv" => "csv",
        "text/tab-separated-values" => "tsv",
        "text/markdown" => "md",
        "text/calendar" => "ics",
        "text/vcard" => "vcf",
        "application/epub+zip" => "epub",
        "application/msword" => "doc",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.oasis.opendocument.text" => "odt",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        "application/vnd.oasis.opendocument.presentation" => "odp",
        "application/vnd.apache.parquet" => "parquet",
        "application/x-bittorrent" => "torrent",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::parse_page;
    use std::collections::BTreeSet;
    use url::Url;

    #[test]
    fn picker_and_native_suffixes_match_for_every_family() {
        let js = include_str!("../../browser-extension/page-assets.js");
        let mut suffixes = BTreeSet::new();
        for (key, kind) in [
            ("video", AssetKind::Video),
            ("audio", AssetKind::Audio),
            ("image", AssetKind::Image),
            ("playlist", AssetKind::Playlist),
            ("file", AssetKind::File),
        ] {
            let marker = format!("{key}: /\\.(");
            let list = js
                .split_once(&marker)
                .unwrap()
                .1
                .split_once(")$/i,")
                .unwrap()
                .0;
            for suffix in list.split('|') {
                assert!(suffixes.insert(suffix));
                let path = format!("/a/f.{}", suffix.to_ascii_uppercase());
                assert!(direct_extension(&path), "{path}");
                assert_eq!(path_kind(&path), kind, "{path}");
            }
        }
        assert_eq!(SUFFIXES.len(), suffixes.len());
        assert_eq!(SUFFIXES.iter().copied().collect::<BTreeSet<_>>(), suffixes);
        for bad in [
            "file.mp4.html",
            "/save?file=music.mp3&view=1",
            "page.pdf/entry",
            "file.",
            "song.mp3#part",
        ] {
            assert!(!direct_extension(bad));
        }
    }

    #[test]
    fn declared_files_lazy_images_and_style_assets_obey_the_same_scope() {
        let page = br#"<base href="/grant/"><a href="deck.PPT">slides</a>
            <a href="font" type="font/woff2">type</a>
            <a href="file?filename=voice.AIFF&amp;token=secret">other</a>
            <a href="file?filename=..%2Fsecret.pdf">not a file</a>
            <a href="somewhere">not a download</a>
            <a href="contact" type="text/html">web</a>
            <button data-download-url="asset/1" data-filename="voice.srt">get</button>
            <button data-attachment-url="export" data-filename="chart.xlsx"></button>
            <button data-file-url="false" data-download="enabled" data-image-url='#here'></button>
            <model-viewer src="chair.glb" ios-src="chair.usdz"></model-viewer>
            <a href="weights.gguf">model</a>
            <img data-original="scene.AVIF" data-srcset="data:image/gif;base64,xxxx 1x, large.webp 2x, f,2.jpg 3x">
            <style>@font-face{src:url(face.woff)} .a{background-image:url(bg.heic)}
            .b{background:url(file:///private.png)}</style>
            <svg><image href="vector.svg"/></svg>
            <a href="https://person:pw@example.org/other.zip">no</a>
            <a href="javascript:void(0)" download>no</a>
            <a href="notes?filename=music.MP3&amp;id=20">song</a>
            <script type="application/ld+json">{"@type":"Dataset","distribution":{"@type":"DataDownload","contentUrl":"measurements.parquet"}}</script>
            "#;
        let (_, assets, _) = parse_page(Url::parse("https://example.org/session").unwrap(), page);
        let get = |name: &str| {
            assets
                .iter()
                .find(|a| a.title == name)
                .unwrap_or_else(|| panic!("{name}: {assets:?}"))
        };
        assert_eq!(get("voice.AIFF").kind, AssetKind::Audio);
        for name in [
            "large.webp",
            "f,2.jpg",
            "bg.heic",
            "scene.AVIF",
            "vector.svg",
        ] {
            assert_eq!(get(name).kind, AssetKind::Image);
        }
        for (name, role) in [
            ("deck.PPT", AssetRole::Documents),
            ("chart.xlsx", AssetRole::Documents),
            ("font.woff2", AssetRole::Fonts),
            ("face.woff", AssetRole::Fonts),
            ("chair.glb", AssetRole::Graphics),
            ("chair.usdz", AssetRole::Graphics),
            ("weights.gguf", AssetRole::Models),
            ("measurements.parquet", AssetRole::Data),
            ("voice.srt", AssetRole::Subtitles),
        ] {
            assert_eq!(get(name).context.as_ref().unwrap().role, role, "{name}");
        }
        assert_eq!(get("music.MP3").kind, AssetKind::Audio);
        assert_eq!(assets.len(), 16, "{assets:?}");
        assert!(
            assets
                .iter()
                .all(|a| a.url.as_str().starts_with("https://example.org/grant/"))
        );
    }
}
