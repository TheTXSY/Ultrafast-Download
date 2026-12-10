use super::{archive_files, peer_files};
use crate::{
    DownloadRequest,
    cancel::operation,
    storage::{create_directory, ensure_regular_file},
};
use anyhow::{Context, Result, bail, ensure};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, Session, SessionOptions,
};
use std::{collections::HashSet, path::Path, time::Duration};
use tokio_util::sync::CancellationToken;

pub(super) async fn download(
    request: &DownloadRequest,
    path: &Path,
    metadata: Option<Vec<u8>>,
    cancel: &CancellationToken,
    mut report: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    let root = path.with_extension("native-torrent");
    create_directory(&root)?;
    let limit = request.max_bytes.unwrap_or(128 * 1024 * 1024 * 1024);
    // Check any saved partial data before enabling an overwrite/resume.
    peer_files(&root, limit, false)?;

    let is_magnet = metadata.is_none();
    if is_magnet {
        ensure!(
            request.source.as_str().len() <= 16 * 1024,
            "magnet link too long"
        );
        ensure!(
            request
                .source
                .query_pairs()
                .any(|(k, v)| k == "xt" && v.starts_with("urn:btih:")),
            "magnet link has no supported BitTorrent info hash"
        );
    }
    let token = cancel.child_token();
    let _stop = token.clone().drop_guard();
    let explicit_private_tracker = request.source.query_pairs().any(|(key, tracker)| {
        key == "tr"
            && url::Url::parse(&tracker)
                .ok()
                .is_some_and(|url| match url.host() {
                    Some(url::Host::Ipv4(ip)) => !crate::net::is_public(ip.into()),
                    Some(url::Host::Ipv6(ip)) => !crate::net::is_public(ip.into()),
                    Some(url::Host::Domain(name)) => {
                        !name.contains('.')
                            || name.ends_with(".local")
                            || name.ends_with(".localhost")
                    }
                    None => false,
                })
    });
    let options = SessionOptions {
        dht: (is_magnet && !explicit_private_tracker).then(|| DhtSessionConfig {
            persistence: None,
            ..Default::default()
        }),
        disable_local_service_discovery: true,
        peer_limit: Some(48),
        cancellation_token: Some(token),
        ..Default::default()
    };
    let session = operation(cancel, Session::new_with_opts(root.clone(), options)).await??;
    let result = async {
        let input = metadata.map(AddTorrent::from_bytes)
            .unwrap_or_else(|| AddTorrent::from_url(request.source.as_str()));
        let output_folder = root.to_str().context("invalid torrent staging directory")?.to_string();
        let scan = AddTorrentOptions { list_only: true, output_folder: Some(output_folder.clone()), ..Default::default() };
        let meta = operation(cancel, tokio::time::timeout(Duration::from_secs(45), session.add_torrent(input, Some(scan)))).await?
            .context("BitTorrent metadata resolution timed out")??;
        let AddTorrentResponse::ListOnly(meta) = meta else { bail!("BitTorrent metadata was not available"); };
        let mut names = HashSet::new();
        let mut files = Vec::new();
        let mut total = 0u64;
        for (index, file) in meta.info.iter_file_details().enumerate() {
            ensure!(index < 4096 && !file.attrs().symlink && file.symlink_path.is_none(), "unsupported torrent file list");
            let mut components = Vec::new();
            for part in file.filename.iter_components() {
                ensure!(crate::safe_filename(&part) == part, "invalid torrent filename");
                ensure!(components.len() < 16, "torrent directory depth exceeds limit");
                components.push(part.into_owned());
            }
            ensure!(!components.is_empty(), "missing torrent filename");
            if !file.attrs().padding {
                let name = components.join("/");
                ensure!(names.insert(name.to_lowercase()), "duplicate torrent filename");
                let location = components.iter().fold(root.clone(), |path, component| path.join(component));
                files.push((name, location, file.len));
            }
            total = total.checked_add(file.len).context("torrent byte count overflow")?;
            ensure!(total <= limit, "torrent exceeds the download byte limit");
        }
        ensure!(!files.is_empty(), "torrent contains only padding");
        for name in &names {
            ensure!(name.match_indices('/').all(|(end, _)| !names.contains(&name[..end])), "torrent file conflicts with a directory");
        }
        let opts = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(output_folder),
            initial_peers: Some(meta.seen_peers),
            ..Default::default()
        };
        let torrent = operation(cancel, session.add_torrent(AddTorrent::from_bytes(meta.torrent_bytes), Some(opts)))
            .await??.into_handle().context("BitTorrent task could not start")?;
        let completed = torrent.wait_until_completed();
        tokio::pin!(completed);
        let mut clock = tokio::time::interval(Duration::from_millis(350));
        let mut last_change = tokio::time::Instant::now();
        let mut last_received = 0;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => bail!("download paused"),
                result = &mut completed => { result?; break Ok::<_, anyhow::Error>(files); }
                _ = clock.tick() => {
                    let stats = torrent.stats();
                    if let Some(error) = stats.error { bail!("BitTorrent transfer failed: {error}"); }
                    if stats.progress_bytes > last_received {
                        last_change = tokio::time::Instant::now();
                        last_received = stats.progress_bytes;
                    }
                    ensure!(last_change.elapsed() < Duration::from_secs(120), "BitTorrent peers stopped delivering data");
                    report(stats.progress_bytes, Some(total));
                }
            }
        }
    }.await;
    session.stop().await;
    let mut bytes = 0;
    let files = result?
        .into_iter()
        .map(|(name, location, length)| {
            ensure_regular_file(&location)?;
            ensure!(
                std::fs::metadata(&location)?.len() == length,
                "torrent delivered an unexpected file length"
            );
            bytes += length;
            Ok((name, location))
        })
        .collect::<Result<_>>()?;
    archive_files(files, path, cancel).await?;
    report(bytes, Some(bytes));
    Ok(())
}
