use super::archive_files;
use crate::{
    DownloadRequest,
    cancel::operation,
    safe_filename,
    storage::{create_directory, ensure_regular_file},
    transfer::Transfer,
};
use anyhow::{Context, Result, bail, ensure};
use librqbit_bencode::{BencodeValue, ByteBufOwned, WithRawBytes};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use url::Url;

mod peer;

type Hash = [u8; 32];
type Value = BencodeValue<ByteBufOwned>;
const BLOCK: usize = 16 * 1024;
const META_LIMIT: usize = 4 * 1024 * 1024;
const PIECE_LIMIT: u32 = 131_072;

pub(super) enum Source {
    Torrent(Vec<u8>),
    Magnet(Hash),
}

#[derive(Deserialize)]
struct Version {
    #[serde(rename = "meta version")]
    version: Option<u32>,
}

pub(super) fn is_metainfo(metadata: &[u8]) -> Result<bool> {
    #[derive(Deserialize)]
    struct Envelope {
        info: Version,
    }
    let top: Envelope = decode(metadata)?;
    ensure!(
        top.info.version.is_none_or(|version| version == 2),
        "unsupported BitTorrent meta version"
    );
    Ok(top.info.version == Some(2))
}

pub(super) fn magnet_hash(source: &Url) -> Result<Option<Hash>> {
    ensure!(
        source.as_str().len() <= 16 * 1024,
        "magnet link is too long"
    );
    let mut hash = None;
    for (key, value) in source.query_pairs() {
        if key == "xt" && value.starts_with("urn:btmh:") {
            let value = value
                .strip_prefix("urn:btmh:1220")
                .context("unsupported BitTorrent v2 multihash")?;
            let mut parsed = [0; 32];
            hex::decode_to_slice(value, &mut parsed).context("invalid BitTorrent v2 info hash")?;
            ensure!(
                hash.is_none_or(|old| old == parsed),
                "conflicting BitTorrent v2 info hashes"
            );
            hash = Some(parsed);
        }
    }
    Ok(hash)
}

fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T> {
    let (data, rest) = librqbit_bencode::from_bytes_with_rest(bytes)
        .map_err(|_| anyhow::anyhow!("invalid BitTorrent bencoding"))?;
    ensure!(rest.is_empty(), "extra data after BitTorrent metadata");
    Ok(data)
}

#[derive(Deserialize)]
struct Envelope {
    info: WithRawBytes<Info, ByteBufOwned>,
    #[serde(rename = "piece layers", default)]
    layers: HashMap<ByteBufOwned, ByteBufOwned>,
    announce: Option<ByteBufOwned>,
    #[serde(rename = "announce-list", default)]
    trackers: Vec<Vec<ByteBufOwned>>,
}

#[derive(Deserialize)]
struct Info {
    #[serde(rename = "meta version")]
    version: u32,
    #[serde(rename = "piece length")]
    piece: usize,
    #[serde(rename = "file tree")]
    files: Value,
    name: ByteBufOwned,
    #[serde(default)]
    private: u32,
}

#[derive(Deserialize)]
struct FileInfo {
    length: u64,
    #[serde(rename = "pieces root")]
    root: Option<ByteBufOwned>,
    attr: Option<ByteBufOwned>,
    #[serde(rename = "symlink path")]
    symlink: Option<Vec<ByteBufOwned>>,
}

struct Entry {
    name: String,
    parts: Vec<String>,
    len: u64,
    first: u32,
    count: u32,
    root: Option<Hash>,
    layer: Vec<Hash>,
}

struct Torrent {
    name: String,
    hash: Hash,
    piece: usize,
    total: u64,
    files: Vec<Entry>,
}

impl Torrent {
    fn parse(info: Info, hash: Hash, limit: u64) -> Result<Self> {
        ensure!(info.version == 2, "unsupported BitTorrent meta version");
        ensure!(
            info.piece.is_power_of_two() && (BLOCK..=16 * 1024 * 1024).contains(&info.piece),
            "BitTorrent v2 piece length is outside supported bounds"
        );
        let name = component(info.name.as_ref())?.to_owned();
        let mut files = Vec::new();
        walk(info.files, &mut Vec::new(), &mut files)?;
        ensure!(!files.is_empty(), "empty BitTorrent v2 file tree");
        let mut names = HashSet::new();
        let mut total = 0_u64;
        let mut next = 0_u32;
        for file in &mut files {
            ensure!(
                names.insert(file.name.to_lowercase()),
                "duplicate BitTorrent v2 path"
            );
            total = total
                .checked_add(file.len)
                .context("torrent byte count overflow")?;
            ensure!(total <= limit, "torrent exceeds the download byte limit");
            file.first = next;
            file.count = u32::try_from(file.len.div_ceil(info.piece as u64))?;
            next = next
                .checked_add(file.count)
                .context("torrent piece count overflow")?;
            ensure!(next <= PIECE_LIMIT, "torrent exceeds the piece count limit");
        }
        for name in &names {
            ensure!(
                name.match_indices('/')
                    .all(|(end, _)| !names.contains(&name[..end])),
                "file conflicts with a directory"
            );
        }
        Ok(Self {
            name,
            hash,
            piece: info.piece,
            total,
            files,
        })
    }
}

fn component(raw: &[u8]) -> Result<&str> {
    let name = std::str::from_utf8(raw).context("BitTorrent v2 paths must be UTF-8")?;
    ensure!(
        !name.is_empty() && safe_filename(name) == name,
        "unsafe BitTorrent v2 path"
    );
    Ok(name)
}

fn walk(value: Value, path: &mut Vec<String>, files: &mut Vec<Entry>) -> Result<()> {
    let Value::Dict(tree) = value else {
        bail!("invalid BitTorrent v2 file tree");
    };
    ensure!(
        !tree.is_empty() && path.len() <= 16,
        "invalid BitTorrent v2 tree depth or directory"
    );
    if let Some(properties) = tree
        .iter()
        .find_map(|(k, v)| k.as_ref().is_empty().then_some(v))
    {
        ensure!(
            tree.len() == 1 && !path.is_empty() && files.len() < 4096,
            "invalid BitTorrent v2 file entry"
        );
        let mut buffer = Vec::new();
        librqbit_bencode::bencode_serialize_to_writer(properties, &mut buffer)?;
        let file: FileInfo = decode(&buffer)?;
        ensure!(
            file.symlink.is_none()
                && file
                    .attr
                    .as_ref()
                    .is_none_or(|a| !a.as_ref().iter().any(|b| matches!(b, b'l' | b'p'))),
            "unsupported BitTorrent v2 file attribute"
        );
        let root = file
            .root
            .map(|bytes| <Hash>::try_from(bytes.as_ref()))
            .transpose()?;
        ensure!(
            root.is_some() == (file.length != 0),
            "invalid BitTorrent v2 file root"
        );
        files.push(Entry {
            name: path.join("/"),
            parts: path.clone(),
            len: file.length,
            first: 0,
            count: 0,
            root,
            layer: Vec::new(),
        });
        return Ok(());
    }
    let mut ordered: Vec<_> = tree.into_iter().collect();
    ordered.sort_unstable_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));
    for (name, child) in ordered {
        path.push(component(name.as_ref())?.to_owned());
        walk(child, path, files)?;
        path.pop();
    }
    Ok(())
}

fn merge(left: Hash, right: Hash) -> Hash {
    let mut digest = Sha256::new();
    digest.update(left);
    digest.update(right);
    digest.finalize().into()
}

fn merkle(mut nodes: Vec<Hash>, width: usize, pad: Hash) -> Hash {
    nodes.resize(width, pad);
    while nodes.len() > 1 {
        for i in 0..nodes.len() / 2 {
            nodes[i] = merge(nodes[i * 2], nodes[i * 2 + 1]);
        }
        nodes.truncate(nodes.len() / 2);
    }
    nodes[0]
}

fn check_layer(file: &Entry, piece: usize, layer: &[Hash]) -> Result<()> {
    let mut pad = [0; 32];
    for _ in 0..(piece / BLOCK).ilog2() {
        pad = merge(pad, pad);
    }
    let count = file.count as usize;
    ensure!(
        layer.len() == count
            && Some(merkle(layer.to_vec(), count.next_power_of_two(), pad)) == file.root,
        "BitTorrent v2 piece layer checksum mismatch"
    );
    Ok(())
}

fn piece_hash(bytes: &[u8], total: u64, piece: usize) -> Hash {
    let width = if total <= piece as u64 {
        bytes.len().div_ceil(BLOCK).next_power_of_two()
    } else {
        piece / BLOCK
    };
    merkle(
        bytes
            .chunks(BLOCK)
            .map(|block| Sha256::digest(block).into())
            .collect(),
        width,
        [0; 32],
    )
}

fn matches_piece(file: &Entry, piece: usize, index: u32, bytes: &[u8]) -> bool {
    let expected = if file.count == 1 {
        file.root.as_ref()
    } else {
        file.layer.get(index as usize)
    };
    expected.is_some_and(|digest| piece_hash(bytes, file.len, piece) == *digest)
}

pub(super) async fn download(
    transfer: &Transfer,
    request: &DownloadRequest,
    path: &Path,
    source: Source,
    cancel: &CancellationToken,
    mut report: impl FnMut(u64, Option<u64>) + Send,
) -> Result<()> {
    let limit = request.max_bytes.unwrap_or(128 * 1024 * 1024 * 1024);
    let senders = peer::Identity::new();
    let stop = cancel.child_token();
    let _guard = stop.clone().drop_guard();
    let (mut torrent, mut network) = match source {
        Source::Torrent(raw) => {
            let envelope: Envelope = decode(&raw)?;
            let hash: Hash = Sha256::digest(envelope.info.raw_bytes.as_ref()).into();
            let private = envelope.info.data.private == 1;
            let mut torrent = Torrent::parse(envelope.info.data, hash, limit)?;
            for file in torrent.files.iter_mut().filter(|file| file.count > 1) {
                let root = file.root.context("missing BitTorrent v2 file root")?;
                let bytes = envelope
                    .layers
                    .get(&ByteBufOwned::from(root.as_slice()))
                    .context("missing BitTorrent v2 piece layer")?;
                let (items, tail) = bytes.as_ref().as_chunks::<32>();
                ensure!(tail.is_empty(), "incomplete BitTorrent v2 piece layer");
                check_layer(file, torrent.piece, items)?;
                file.layer = items.to_vec();
            }
            let seeds = super::web_seed::Seeds::parse(&raw)?;
            if !seeds.http.is_empty() {
                match download_seed(
                    transfer,
                    request,
                    path,
                    &torrent,
                    &seeds.http,
                    cancel,
                    &mut report,
                )
                .await
                {
                    Ok(()) => return Ok(()),
                    Err(error) if cancel.is_cancelled() || (private && !seeds.has_tracker) => {
                        return Err(error);
                    }
                    Err(_) => {}
                }
            }
            let trackers = envelope
                .announce
                .iter()
                .chain(envelope.trackers.iter().flatten())
                .filter_map(|url| std::str::from_utf8(url.as_ref()).ok())
                .filter_map(|url| Url::parse(url).ok());
            let network = peer::Network::start(hash, senders, trackers, [], private, &stop).await?;
            (torrent, network)
        }
        Source::Magnet(hash) => {
            let trackers: Vec<_> = request
                .source
                .query_pairs()
                .filter(|(key, _)| key == "tr")
                .filter_map(|(_, value)| Url::parse(&value).ok())
                .take(16)
                .collect();
            let endpoints: Vec<_> = request
                .source
                .query_pairs()
                .filter(|(key, _)| key == "x.pe")
                .filter_map(|(_, value)| value.parse().ok())
                .take(16)
                .collect();
            // Before a magnet's metadata arrives, treat supplied trackers as private.
            let private = !trackers.is_empty();
            let mut network = peer::Network::start(
                hash,
                senders,
                trackers.into_iter(),
                endpoints,
                private,
                &stop,
            )
            .await?;
            let raw = network.metadata().await?;
            ensure!(
                Hash::from(Sha256::digest(&raw)) == hash,
                "BitTorrent v2 info hash mismatch"
            );
            (Torrent::parse(decode(&raw)?, hash, limit)?, network)
        }
    };
    for file in torrent
        .files
        .iter_mut()
        .filter(|file| file.count > 1 && file.layer.is_empty())
    {
        file.layer = network.layer(file, torrent.piece).await?;
    }
    let staging = stage(path, &torrent.hash)?;
    let mut archived = Vec::new();
    let mut done = 0;
    for (index, file) in torrent.files.iter().enumerate() {
        let local = staged_file(&staging, index)?;
        let mut output = tokio::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&local)
            .await?;
        let mut pos = 0;
        let mut dirty = 0;
        let mut bytes = Vec::new();
        let mut scanning = true;
        for piece_index in 0..file.count {
            let len = (file.len - pos).min(torrent.piece as u64) as usize;
            ensure!(!cancel.is_cancelled(), "download paused");
            if scanning {
                bytes.resize(len, 0);
                match output.read_exact(&mut bytes).await {
                    Ok(_) if matches_piece(file, torrent.piece, piece_index, &bytes) => {
                        pos += len as u64;
                        done += len as u64;
                        report(done, Some(torrent.total));
                        continue;
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {}
                    Err(error) => return Err(error.into()),
                }
                scanning = false;
                output.set_len(pos).await?;
                output.seek(std::io::SeekFrom::Start(pos)).await?;
            }
            bytes = network.piece(file, torrent.piece, piece_index, len).await?;
            output.write_all(&bytes).await?;
            pos += len as u64;
            done += len as u64;
            dirty += len;
            if dirty >= 4 * 1024 * 1024 {
                output.sync_data().await?;
                dirty = 0;
            }
            report(done, Some(torrent.total));
        }
        output.set_len(file.len).await?;
        output.sync_all().await?;
        archived.push((file.name.clone(), local));
    }
    archive_files(archived, path, cancel).await
}

fn stage(path: &Path, hash: &Hash) -> Result<PathBuf> {
    let staging = path.with_extension(format!("v2-{}", hex::encode(hash)));
    create_directory(&staging)?;
    Ok(staging)
}

fn staged_file(root: &Path, index: usize) -> Result<PathBuf> {
    let path = root.join(format!("{index}.part"));
    if path.exists() {
        ensure_regular_file(&path)?;
    }
    Ok(path)
}

async fn download_seed(
    transfer: &Transfer,
    request: &DownloadRequest,
    path: &Path,
    torrent: &Torrent,
    seeds: &[Url],
    cancel: &CancellationToken,
    report: &mut (impl FnMut(u64, Option<u64>) + Send),
) -> Result<()> {
    let root = stage(path, &torrent.hash)?;
    let mut failure = None;
    for seed in seeds {
        let result = async {
            let mut archived = Vec::new();
            let mut done = 0;
            for (index, file) in torrent.files.iter().enumerate() {
                let output = staged_file(&root, index)?;
                if file.len > 0 {
                    let mut url = seed.clone();
                    let multi = torrent.files.len() > 1 || file.parts.len() > 1;
                    if multi || url.path().ends_with('/') {
                        let mut parts = url
                            .path_segments_mut()
                            .map_err(|_| anyhow::anyhow!("invalid Web Seed URL"))?;
                        parts.pop_if_empty();
                        if multi {
                            parts.push(&torrent.name);
                        }
                        parts.extend(&file.parts);
                    }
                    let mut part = DownloadRequest::new(url, output.clone());
                    part.max_bytes = Some(file.len);
                    part.allow_private = request.allow_private;
                    part.performance = request.performance;
                    part.bind_addresses.clone_from(&request.bind_addresses);
                    transfer
                        .download(&part, &output, cancel, |n, _| {
                            report(done + n, Some(torrent.total))
                        })
                        .await?;
                    let mut input = tokio::fs::File::open(&output).await?;
                    ensure!(
                        input.metadata().await?.len() == file.len,
                        "Web Seed returned an incomplete file"
                    );
                    let mut bytes = Vec::new();
                    let mut left = file.len;
                    for piece_index in 0..file.count {
                        let len = left.min(torrent.piece as u64) as usize;
                        bytes.resize(len, 0);
                        operation(cancel, input.read_exact(&mut bytes)).await??;
                        if !matches_piece(file, torrent.piece, piece_index, &bytes) {
                            let checkpoint = output.with_extension("checkpoint.json");
                            if checkpoint.exists() {
                                tokio::fs::remove_file(checkpoint).await?;
                            }
                            bail!("BitTorrent v2 Web Seed piece checksum mismatch");
                        }
                        left -= len as u64;
                    }
                } else {
                    tokio::fs::File::create(&output).await?;
                }
                done += file.len;
                archived.push((file.name.clone(), output));
            }
            archive_files(archived, path, cancel).await
        }
        .await;
        match result {
            Ok(()) => return Ok(()),
            Err(error) if cancel.is_cancelled() => return Err(error),
            Err(error) => failure = Some(error),
        }
    }
    Err(failure.context("no usable BitTorrent v2 Web Seed")?)
}
