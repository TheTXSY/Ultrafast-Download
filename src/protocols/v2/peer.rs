use super::{BLOCK, Entry, Hash, META_LIMIT, check_layer, matches_piece};
use crate::net::{is_public, scoped_client};
use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use librqbit::dht::{DhtConfig, DhtState, Id20};
use librqbit_tracker_comms::{
    TorrentStatsProvider, TrackerComms, TrackerCommsStats, UdpTrackerClient,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashSet, VecDeque},
    net::SocketAddr,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use url::{Host, Url};

const PEER_LIMIT: usize = 32;
const CONNECTIONS: usize = 6;
const FRAME_LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy)]
pub(super) struct Identity([u8; 20]);

impl Identity {
    pub fn new() -> Self {
        let mut id = *b"-UF0220-000000000000";
        id[8..].copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..12]);
        Self(id)
    }
}

struct TrackerStats;
impl TorrentStatsProvider for TrackerStats {
    fn get(&self) -> TrackerCommsStats {
        TrackerCommsStats {
            total_bytes: 1,
            ..Default::default()
        }
    }
}

fn local_tracker(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => !is_public(ip.into()),
        Some(Host::Ipv6(ip)) => !is_public(ip.into()),
        Some(Host::Domain(host)) => {
            !host.contains('.') || host.ends_with(".localhost") || host.ends_with(".local")
        }
        None => true,
    }
}

pub(super) struct Network {
    endpoints: mpsc::Receiver<SocketAddr>,
    peers: VecDeque<Peer>,
    seen: HashSet<SocketAddr>,
    hash: Hash,
    id: Identity,
    cancel: CancellationToken,
}

impl Network {
    pub async fn start(
        hash: Hash,
        id: Identity,
        trackers: impl Iterator<Item = Url>,
        explicit: impl IntoIterator<Item = SocketAddr>,
        private: bool,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        let trackers: HashSet<_> = trackers
            .filter(|url| {
                matches!(url.scheme(), "http" | "https" | "udp")
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.as_str().len() <= 8192
            })
            .take(16)
            .collect();
        let info_hash = Id20::new(hash[..20].try_into().unwrap());
        let (tx, endpoints) = mpsc::channel(64);
        let explicit: Vec<_> = explicit.into_iter().take(16).collect();
        for endpoint in &explicit {
            tx.try_send(*endpoint)?;
        }
        if !private && explicit.is_empty() && !trackers.iter().any(local_tracker) {
            let dht_cancel = cancel.clone();
            let dht_output = tx.clone();
            tokio::spawn(async move {
                let result = DhtState::with_config(DhtConfig {
                    cancellation_token: Some(dht_cancel.clone()),
                    ..Default::default()
                })
                .await;
                if let Ok(dht) = result {
                    let mut peers = dht.get_peers(info_hash, None);
                    while let Some(addr) = tokio::select! {
                        _ = dht_cancel.cancelled() => None,
                        addr = peers.next() => addr,
                    } {
                        if dht_output.send(addr).await.is_err() {
                            break;
                        }
                    }
                }
            });
        }
        if !trackers.is_empty() {
            let udp = UdpTrackerClient::new(cancel.clone(), None).await?;
            if let Some(mut peers) = TrackerComms::start(
                info_hash,
                Id20::new(id.0),
                trackers,
                Box::new(TrackerStats),
                None,
                6881,
                scoped_client(true, |_| true)?,
                udp,
            ) {
                let stop = cancel.clone();
                tokio::spawn(async move {
                    while let Some(addr) = tokio::select! {
                        _ = stop.cancelled() => None,
                        addr = peers.next() => addr,
                    } {
                        if tx.send(addr).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
        Ok(Self {
            endpoints,
            peers: VecDeque::new(),
            seen: HashSet::new(),
            hash,
            id,
            cancel: cancel.clone(),
        })
    }

    pub async fn metadata(&mut self) -> Result<Vec<u8>> {
        self.ask(Query::Metadata).await
    }

    pub async fn layer(&mut self, file: &Entry, piece: usize) -> Result<Vec<Hash>> {
        let bytes = self.ask(Query::Layer(file, piece)).await?;
        Ok(bytes.as_chunks::<32>().0.to_vec())
    }

    pub async fn piece(
        &mut self,
        file: &Entry,
        piece: usize,
        index: u32,
        len: usize,
    ) -> Result<Vec<u8>> {
        self.ask(Query::Piece(file, piece, index, len)).await
    }

    async fn ask(&mut self, query: Query<'_>) -> Result<Vec<u8>> {
        let cancel = self.cancel.clone();
        tokio::select! {
            _ = cancel.cancelled() => bail!("download paused"),
            result = timeout(Duration::from_secs(45), self.try_peers(query)) =>
                result.context("BitTorrent v2 peers timed out")?,
        }
    }

    async fn try_peers(&mut self, query: Query<'_>) -> Result<Vec<u8>> {
        let mut tried = 0;
        let mut last_error = None;
        let mut unused = VecDeque::new();
        loop {
            while self.peers.len() + unused.len() < CONNECTIONS
                && let Ok(addr) = self.endpoints.try_recv()
            {
                if let Some(peer) = self.connect(addr).await {
                    self.peers.push_back(peer);
                }
            }
            let mut peer = if let Some(peer) = self.peers.pop_front() {
                peer
            } else {
                let Some(addr) = self.endpoints.recv().await else {
                    break;
                };
                let Some(peer) = self.connect(addr).await else {
                    if self.seen.len() >= PEER_LIMIT {
                        break;
                    }
                    continue;
                };
                peer
            };
            if let Query::Piece(file, _, index, _) = query
                && !peer.available(file.first + index)
            {
                unused.push_back(peer);
                if tried + unused.len() >= PEER_LIMIT {
                    break;
                }
                continue;
            }
            match timeout(Duration::from_secs(12), peer.execute(query, self.hash)).await {
                Ok(Ok(bytes)) => {
                    self.peers.append(&mut unused);
                    self.peers.push_back(peer);
                    return Ok(bytes);
                }
                Ok(Err(error)) => last_error = Some(error),
                Err(_) => {
                    last_error = Some(anyhow::anyhow!("BitTorrent v2 peer stopped responding"))
                }
            }
            tried += 1;
            if tried >= PEER_LIMIT {
                break;
            }
        }
        self.peers.append(&mut unused);
        Err(last_error
            .unwrap_or_else(|| anyhow::anyhow!("no BitTorrent v2 peer has the requested data")))
    }

    async fn connect(&mut self, addr: SocketAddr) -> Option<Peer> {
        if self.seen.len() >= PEER_LIMIT || addr.port() == 0 || !self.seen.insert(addr) {
            return None;
        }
        timeout(
            Duration::from_secs(3),
            Peer::connect(addr, self.hash, self.id),
        )
        .await
        .ok()?
        .ok()
    }
}

#[derive(Clone, Copy)]
enum Query<'a> {
    Metadata,
    Layer(&'a Entry, usize),
    Piece(&'a Entry, usize, u32, usize),
}

struct Peer {
    socket: TcpStream,
    extensions: bool,
    choked: bool,
    bitfield: Option<Vec<u8>>,
    have: HashSet<u32>,
    have_all: bool,
}

impl Peer {
    async fn connect(address: SocketAddr, hash: Hash, id: Identity) -> Result<Self> {
        let mut socket = TcpStream::connect(address).await?;
        socket.set_nodelay(true)?;
        let mut greeting = [0; 68];
        greeting[..20].copy_from_slice(b"\x13BitTorrent protocol");
        greeting[25] = 0x10;
        greeting[27] = 0x04;
        greeting[28..48].copy_from_slice(&hash[..20]);
        greeting[48..].copy_from_slice(&id.0);
        socket.write_all(&greeting).await?;
        let mut response = [0; 68];
        socket.read_exact(&mut response).await?;
        ensure!(
            response[..20] == greeting[..20] && response[28..48] == greeting[28..48],
            "BitTorrent v2 peer handshake mismatch"
        );
        let mut peer = Self {
            socket,
            extensions: response[25] & 0x10 != 0,
            choked: true,
            bitfield: None,
            have: HashSet::new(),
            have_all: false,
        };
        if peer.extensions {
            peer.send(b"\x14\x00d1:md11:ut_metadatai1eee").await?;
        }
        Ok(peer)
    }

    fn available(&self, index: u32) -> bool {
        self.have_all
            || self.have.contains(&index)
            || self.bitfield.as_ref().is_none_or(|bits| {
                bits.get(index as usize / 8)
                    .is_some_and(|byte| byte & (0x80 >> (index % 8)) != 0)
            })
    }

    async fn send(&mut self, frame: &[u8]) -> Result<()> {
        self.socket.write_u32(frame.len().try_into()?).await?;
        self.socket.write_all(frame).await?;
        Ok(())
    }

    async fn next(&mut self) -> Result<Vec<u8>> {
        loop {
            let len = self.socket.read_u32().await? as usize;
            ensure!(len <= FRAME_LIMIT, "oversized BitTorrent v2 peer message");
            if len == 0 {
                continue;
            }
            let mut bytes = vec![0; len];
            self.socket.read_exact(&mut bytes).await?;
            match bytes[0] {
                0 if len == 1 => self.choked = true,
                1 if len == 1 => self.choked = false,
                4 if len == 5 => {
                    let piece = u32::from_be_bytes(bytes[1..].try_into()?);
                    ensure!(
                        piece < super::PIECE_LIMIT,
                        "invalid BitTorrent v2 piece index"
                    );
                    self.have.insert(piece);
                }
                5 => self.bitfield = Some(bytes.split_off(1)),
                14 if len == 1 => self.have_all = true,
                15 if len == 1 => {
                    self.bitfield = Some(Vec::new());
                    self.have_all = false;
                }
                21 if len == 49 => {
                    bytes[0] = 23;
                    self.send(&bytes).await?;
                }
                6 if len == 13 => {
                    bytes[0] = 16;
                    self.send(&bytes).await?;
                }
                _ => {}
            }
            return Ok(bytes);
        }
    }

    async fn execute(&mut self, query: Query<'_>, hash: Hash) -> Result<Vec<u8>> {
        match query {
            Query::Metadata => self.metadata(hash).await,
            Query::Layer(file, piece) => self.layer(file, piece).await,
            Query::Piece(file, size, index, len) => {
                let data = self.piece(file.first + index, len).await?;
                ensure!(
                    matches_piece(file, size, index, &data),
                    "BitTorrent v2 piece checksum mismatch"
                );
                Ok(data)
            }
        }
    }

    async fn metadata(&mut self, expected: Hash) -> Result<Vec<u8>> {
        #[derive(Deserialize)]
        struct Extension {
            ut_metadata: Option<u8>,
        }
        #[derive(Deserialize)]
        struct Hello {
            m: Option<Extension>,
            metadata_size: Option<usize>,
        }
        #[derive(Deserialize)]
        struct Reply {
            msg_type: u8,
            piece: usize,
            total_size: Option<usize>,
        }
        ensure!(
            self.extensions,
            "BitTorrent peer lacks the metadata extension"
        );
        let hello: Hello = loop {
            let frame = self.next().await?;
            if frame.starts_with(&[20, 0]) {
                break super::decode(&frame[2..])
                    .context("invalid BitTorrent extension handshake")?;
            }
        };
        let (extension, size) = hello
            .m
            .and_then(|m| m.ut_metadata)
            .zip(hello.metadata_size)
            .context(
                "this peer does not share torrent metadata; use the original .torrent if available",
            )?;
        ensure!(
            extension != 0 && (1..=META_LIMIT).contains(&size),
            "invalid peer metadata size"
        );
        let mut data = Vec::with_capacity(size);
        for index in 0..size.div_ceil(BLOCK) {
            let mut message = vec![20, extension];
            message.extend_from_slice(format!("d8:msg_typei0e5:piecei{index}ee").as_bytes());
            self.send(&message).await?;
            loop {
                let frame = self.next().await?;
                if !frame.starts_with(&[20, 1]) {
                    continue;
                }
                let (reply, payload): (Reply, _) =
                    librqbit_bencode::from_bytes_with_rest(&frame[2..])
                        .map_err(|_| anyhow::anyhow!("invalid peer metadata reply"))?;
                ensure!(
                    reply.msg_type == 1
                        && reply.piece == index
                        && reply.total_size == Some(size)
                        && payload.len() == (size - data.len()).min(BLOCK),
                    "incorrect BitTorrent metadata block"
                );
                data.extend_from_slice(payload);
                break;
            }
        }
        ensure!(
            Hash::from(Sha256::digest(&data)) == expected,
            "BitTorrent v2 info hash mismatch"
        );
        Ok(data)
    }

    async fn layer(&mut self, file: &Entry, piece: usize) -> Result<Vec<u8>> {
        let root = file.root.context("missing BitTorrent v2 file root")?;
        let width = file.count.next_power_of_two();
        let batch = width.min(512);
        let mut bytes = Vec::new();
        for pos in (0..file.count).step_by(batch as usize) {
            let mut request = vec![21];
            request.extend_from_slice(&root);
            for value in [(piece / BLOCK).ilog2(), pos, batch, batch.ilog2() - 1] {
                request.extend_from_slice(&value.to_be_bytes());
            }
            self.send(&request).await?;
            loop {
                let frame = self.next().await?;
                if !matches!(frame[0], 22 | 23) {
                    continue;
                }
                ensure!(
                    frame.get(1..49) == Some(&request[1..]),
                    "unexpected BitTorrent v2 hash reply"
                );
                ensure!(
                    frame[0] == 22 && frame.len() == 49 + batch as usize * 32,
                    "BitTorrent v2 peer rejected hash request"
                );
                let actual = batch.min(file.count - pos) as usize;
                bytes.extend_from_slice(&frame[49..49 + actual * 32]);
                break;
            }
        }
        check_layer(file, piece, bytes.as_chunks::<32>().0)?;
        Ok(bytes)
    }

    async fn piece(&mut self, index: u32, len: usize) -> Result<Vec<u8>> {
        self.send(&[2]).await?;
        while self.choked {
            self.next().await?;
        }
        ensure!(
            self.available(index),
            "BitTorrent v2 peer does not have this piece"
        );
        let mut bytes = vec![0; len];
        for batch in (0..len).step_by(8 * BLOCK) {
            let mut pending = HashSet::new();
            for offset in (batch..len.min(batch + 8 * BLOCK)).step_by(BLOCK) {
                let mut frame = [0; 13];
                frame[0] = 6;
                frame[1..5].copy_from_slice(&index.to_be_bytes());
                frame[5..9].copy_from_slice(&(offset as u32).to_be_bytes());
                frame[9..].copy_from_slice(&((len - offset).min(BLOCK) as u32).to_be_bytes());
                self.send(&frame).await?;
                pending.insert(offset);
            }
            while !pending.is_empty() {
                let frame = self.next().await?;
                if frame[0] == 16 || self.choked {
                    bail!("BitTorrent v2 peer refused a block");
                }
                if frame[0] != 7 {
                    continue;
                }
                ensure!(
                    frame.len() >= 9 && frame[1..5] == index.to_be_bytes(),
                    "unsolicited BitTorrent v2 piece"
                );
                let offset = u32::from_be_bytes(frame[5..9].try_into()?) as usize;
                ensure!(
                    pending.remove(&offset) && frame.len() - 9 == (len - offset).min(BLOCK),
                    "incorrect BitTorrent v2 block"
                );
                bytes[offset..offset + frame.len() - 9].copy_from_slice(&frame[9..]);
            }
        }
        Ok(bytes)
    }
}
