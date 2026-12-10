use super::archive_files;
use crate::{
    DownloadRequest, safe_filename,
    storage::{create_directory, ensure_regular_file},
    transfer::Transfer,
};
use anyhow::{Context, Result, bail, ensure};
use librqbit::{ByteBufOwned, torrent_from_bytes};
use librqbit_bencode::BencodeValue;
use librqbit_sha1_wrapper::{ISha1, Sha1};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Deserialize)]
struct WebSeedFields {
    #[serde(rename = "url-list")]
    urls: Option<BencodeValue<ByteBufOwned>>,
    announce: Option<ByteBufOwned>,
    #[serde(rename = "announce-list", default)]
    trackers: Vec<Vec<ByteBufOwned>>,
}

pub(super) struct Seeds {
    pub http: Vec<Url>,
    pub ftp: bool,
    pub has_tracker: bool,
}

impl Seeds {
    pub fn parse(metadata: &[u8]) -> Result<Self> {
        let fields: WebSeedFields = librqbit_bencode::from_bytes(metadata)
            .map_err(|_| anyhow::anyhow!("invalid BitTorrent metadata"))?;
        let entries = match fields.urls {
            Some(BencodeValue::List(list)) => list,
            Some(url @ BencodeValue::Bytes(_)) => vec![url],
            _ => Vec::new(),
        };
        let mut seeds = Self {
            http: Vec::new(),
            ftp: false,
            has_tracker: fields
                .announce
                .iter()
                .chain(fields.trackers.iter().flatten())
                .any(|url| !url.as_ref().is_empty()),
        };
        for entry in entries {
            let BencodeValue::Bytes(url) = entry else {
                continue;
            };
            if url.as_ref().len() > 8 * 1024 {
                continue;
            }
            let Some(mut url) = std::str::from_utf8(url.as_ref())
                .ok()
                .and_then(|url| Url::parse(url).ok())
            else {
                continue;
            };
            url.set_fragment(None);
            if matches!(url.scheme(), "http" | "https")
                && seeds.http.len() < 8
                && !seeds.http.contains(&url)
            {
                seeds.http.push(url);
            } else if url.scheme() == "ftp" {
                seeds.ftp = true;
            }
        }
        Ok(seeds)
    }
}

struct Entry {
    components: Vec<String>,
    path: PathBuf,
    len: u64,
    padding: bool,
}

pub(super) async fn download(
    transfer: &Transfer,
    request: &DownloadRequest,
    path: &Path,
    metadata: &[u8],
    seeds: &Seeds,
    cancel: &CancellationToken,
    report: &mut (impl FnMut(u64, Option<u64>) + Send),
) -> Result<()> {
    let torrent = torrent_from_bytes(metadata)
        .map_err(|_| anyhow::anyhow!("unsupported BitTorrent metadata"))?;
    let info = torrent.info.data.validate()?;
    let multi = info.info().files.is_some();
    let name = info.name().unwrap_or_else(|| "torrent-content".into());
    ensure!(safe_filename(&name) == name, "invalid torrent name");

    let root = path.with_extension("web-seed");
    let mut entries = Vec::new();
    let mut names = HashSet::new();
    let mut total = 0u64;
    let mut payload = 0u64;
    let limit = request.max_bytes.unwrap_or(128 * 1024 * 1024 * 1024);
    for file in info.iter_file_details() {
        let attrs = file.attrs();
        ensure!(
            entries.len() < 4096 && !attrs.symlink && file.symlink_path.is_none(),
            "unsupported torrent file list"
        );
        let components = file.filename.to_vec();
        ensure!(
            !components.is_empty()
                && components.len() <= 16
                && components.iter().all(|part| safe_filename(part) == *part),
            "invalid torrent filename"
        );
        if !attrs.padding {
            ensure!(
                names.insert(components.join("/").to_lowercase()),
                "duplicate torrent filename"
            );
            payload = payload
                .checked_add(file.len)
                .context("torrent byte count overflow")?;
        }
        total = total
            .checked_add(file.len)
            .context("torrent byte count overflow")?;
        ensure!(total <= limit, "torrent exceeds the download byte limit");
        entries.push(Entry {
            components,
            path: root.join(format!("{}.part", entries.len())),
            len: file.len,
            padding: attrs.padding,
        });
    }
    let piece_length = info.info().piece_length as u64;
    let pieces = info.info().pieces.as_ref();
    ensure!(
        piece_length > 0
            && pieces.len().is_multiple_of(20)
            && total.div_ceil(piece_length) == (pieces.len() / 20) as u64,
        "invalid torrent piece list"
    );
    ensure!(!names.is_empty(), "torrent contains only padding");
    for name in &names {
        ensure!(
            name.match_indices('/')
                .all(|(end, _)| !names.contains(&name[..end])),
            "torrent file conflicts with a directory"
        );
    }

    create_directory(&root)?;
    let mut last_error = None;
    for seed in &seeds.http {
        let result = async {
            let mut received = 0;
            for entry in entries.iter().filter(|entry| !entry.padding) {
                ensure!(!cancel.is_cancelled(), "download paused");
                if entry.len == 0 {
                    if entry.path.exists() {
                        ensure_regular_file(&entry.path)?;
                    }
                    File::create(&entry.path)?;
                    continue;
                }
                let mut url = seed.clone();
                if multi || url.path().ends_with('/') {
                    let mut segments = url
                        .path_segments_mut()
                        .map_err(|_| anyhow::anyhow!("invalid Web Seed path"))?;
                    segments.pop_if_empty();
                    if multi {
                        segments.push(&name);
                    }
                    segments.extend(&entry.components);
                }
                let mut part = DownloadRequest::new(url, entry.path.clone());
                part.allow_private = request.allow_private;
                part.bind_addresses.clone_from(&request.bind_addresses);
                part.performance = request.performance;
                part.max_bytes = Some(entry.len);
                transfer
                    .download(&part, &entry.path, cancel, |n, _| {
                        report(received + n, Some(payload))
                    })
                    .await?;
                ensure!(
                    fs::metadata(&entry.path)?.len() == entry.len,
                    "Web Seed returned an incomplete file"
                );
                received += entry.len;
            }
            let files: Vec<_> = entries
                .iter()
                .map(|e| (e.path.clone(), e.len, e.padding))
                .collect();
            let hashes = pieces.to_vec();
            let stop = cancel.clone();
            let verified = tokio::task::spawn_blocking(move || {
                verify_pieces(files, &hashes, piece_length, &stop)
            })
            .await?;
            if verified.is_err() && !cancel.is_cancelled() {
                // HTTP validators alone can't prove a seed served the torrent's bytes.
                for entry in &entries {
                    let checkpoint = entry.path.with_extension("checkpoint.json");
                    match fs::remove_file(checkpoint) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            verified
        }
        .await;
        match result {
            Ok(()) => {
                let files = entries
                    .into_iter()
                    .filter(|entry| !entry.padding)
                    .map(|entry| (entry.components.join("/"), entry.path))
                    .collect();
                archive_files(files, path, cancel).await?;
                report(payload, Some(payload));
                return Ok(());
            }
            Err(error) if cancel.is_cancelled() => return Err(error),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.context("no usable HTTP Web Seed")?).context("BitTorrent Web Seed failed")
}

fn verify_pieces(
    files: Vec<(PathBuf, u64, bool)>,
    hashes: &[u8],
    piece_length: u64,
    cancel: &CancellationToken,
) -> Result<()> {
    let (hashes, tail) = hashes.as_chunks::<20>();
    ensure!(tail.is_empty(), "invalid Web Seed piece list");
    let mut hashes = hashes.iter();
    let mut hasher = Sha1::new();
    let mut remaining = piece_length;
    let mut buffer = vec![0; 128 * 1024];
    for (path, mut length, padding) in files {
        let mut input = if padding {
            None
        } else {
            Some(File::open(path)?)
        };
        while length != 0 {
            ensure!(!cancel.is_cancelled(), "download paused");
            let count = length.min(remaining).min(buffer.len() as u64) as usize;
            let bytes = &mut buffer[..count];
            if let Some(input) = &mut input {
                input.read_exact(bytes)?;
            } else {
                bytes.fill(0);
            }
            hasher.update(bytes);
            length -= count as u64;
            remaining -= count as u64;
            if remaining == 0 {
                let hash = std::mem::replace(&mut hasher, Sha1::new()).finish();
                ensure!(
                    hashes.next() == Some(&hash),
                    "Web Seed piece checksum mismatch"
                );
                remaining = piece_length;
            }
        }
    }
    if remaining != piece_length && hashes.next() != Some(&hasher.finish()) {
        bail!("Web Seed piece checksum mismatch");
    }
    ensure!(hashes.next().is_none(), "incomplete Web Seed piece list");
    Ok(())
}
