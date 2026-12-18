use crate::{
    Asset, DownloadRequest, SecurityLevel, Store,
    cancel::operation,
    components::executable,
    discovery::asset,
    net::{bounded_body, checked, scoped_client, send, validate_url},
    security::command,
    storage::ensure_regular_file,
    transfer::Transfer,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use url::Url;

#[cfg(feature = "librqbit")]
mod native_peer;
#[cfg(feature = "librqbit")]
mod v2;
#[cfg(feature = "librqbit")]
mod web_seed;

fn remap(url: &Url, protocol: &str) -> Result<Url> {
    let (_, tail) = url.as_str().split_once(':').context("missing URL scheme")?;
    Ok(Url::parse(&format!("{protocol}:{tail}"))?)
}

pub(crate) fn transfer_url(store: &Store, url: &Url) -> Result<Url> {
    match url.scheme() {
        "https" => Ok(crate::discovery::repository_file(url).unwrap_or_else(|| url.clone())),
        "webdav" => remap(url, "http"),
        "webdavs" => remap(url, "https"),
        "ipfs" => {
            let cid = url.host_str().context("expected ipfs://CID/path")?;
            ensure!(
                (32..=128).contains(&cid.len())
                    && cid.bytes().all(|byte| byte.is_ascii_alphanumeric()),
                "invalid IPFS content identifier"
            );
            ensure!(
                url.username().is_empty() && url.password().is_none() && url.port().is_none(),
                "invalid IPFS URL"
            );
            let gateway = store
                .settings()?
                .ipfs_gateway
                .unwrap_or_else(|| "https://ipfs.io/".into());
            let base = Url::parse(&gateway)?;
            ensure!(
                matches!(base.scheme(), "http" | "https"),
                "the IPFS gateway must use HTTP(S)"
            );
            let mut target = base.join(&format!("ipfs/{cid}{}", url.path()))?;
            target.set_query(url.query());
            Ok(target)
        }
        _ => Ok(url.clone()),
    }
}

pub(crate) async fn dav_list(input: &Url, allow_private: bool) -> Result<Vec<Asset>> {
    let url = match input.scheme() {
        "webdav" => remap(input, "http")?,
        "webdavs" => remap(input, "https")?,
        _ => input.clone(),
    };
    validate_url(&url, allow_private)?;
    let origin = url.origin();
    let client = scoped_client(allow_private, move |target| target.origin() == origin)?;
    let builder = client.request(reqwest::Method::from_bytes(b"PROPFIND")?, url.clone())
        .header("Depth", "1").header("Content-Type", "application/xml; charset=utf-8")
        .body("<?xml version=\"1.0\"?><D:propfind xmlns:D=\"DAV:\"><D:prop><D:displayname/><D:getcontentlength/><D:resourcetype/></D:prop></D:propfind>");
    let response = checked(send(builder).await?)?;
    ensure!(
        response.status().as_u16() == 207 && response.url().origin() == url.origin(),
        "expected a same-origin WebDAV 207 response"
    );
    let body = bounded_body(response, 1024 * 1024).await?;
    let doc = roxmltree::Document::parse(std::str::from_utf8(&body)?)?;
    let mut assets = Vec::new();
    for record in doc
        .descendants()
        .filter(|node| node.has_tag_name(("DAV:", "response")))
        .take(512)
    {
        if record
            .descendants()
            .any(|node| node.has_tag_name(("DAV:", "collection")))
        {
            continue;
        }
        let value = |name| {
            record
                .descendants()
                .find(|node| node.has_tag_name(("DAV:", name)))
                .and_then(|node| node.text())
        };
        let Some(href) = value("href") else {
            continue;
        };
        let Ok(link) = url.join(href) else {
            continue;
        };
        if link.origin() != url.origin() || link == url {
            continue;
        }
        let mut item = asset(link, value("displayname"));
        item.bytes = value("getcontentlength").and_then(|text| text.parse().ok());
        assets.push(item);
    }
    Ok(assets)
}

pub(crate) fn is_torrent(url: &Url) -> bool {
    url.scheme() == "magnet"
        || (url.scheme() == "file" && url.path().to_ascii_lowercase().ends_with(".torrent"))
}

pub(crate) fn local_path(url: &Url) -> Result<PathBuf> {
    ensure!(
        url.scheme() == "file" && url.host_str().is_none(),
        "local import requires a local file, not a network share"
    );
    let path = url
        .to_file_path()
        .map_err(|_| anyhow::anyhow!("invalid local file path"))?;
    #[cfg(windows)]
    ensure!(
        matches!(path.components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))),
        "local import requires a local drive"
    );
    Ok(path)
}

pub(crate) async fn external_download(
    store: &Store,
    transfer: &Transfer,
    request: &DownloadRequest,
    path: &Path,
    cancel: &CancellationToken,
    report: impl FnMut(u64, Option<u64>) + Send,
) -> Result<()> {
    match request.source.scheme() {
        "ftp" | "ftps" | "sftp" | "https"
            if request.source.scheme() != "https" || request.http3 =>
        {
            curl_download(store, request, path, cancel, report).await
        }
        "magnet" | "file" if is_torrent(&request.source) => {
            peer_download(store, transfer, request, path, cancel, report).await
        }
        "file" => local_copy(request, path, cancel, report).await,
        protocol => bail!("unsupported transport: {protocol}"),
    }
}

async fn local_copy(
    request: &DownloadRequest,
    path: &Path,
    cancel: &CancellationToken,
    mut report: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let input = local_path(&request.source)?;
    ensure_regular_file(&input)?;
    ensure!(
        matches!(
            crate::discovery::path_kind(&input.to_string_lossy()),
            crate::AssetKind::Video | crate::AssetKind::Audio
        ) || (matches!(
            request.media,
            crate::MediaAction::Original
                | crate::MediaAction::Focus {
                    format: crate::FocusFormat::Subtitles,
                    ..
                }
        ) && crate::discovery::is_caption(&request.source))
            || (matches!(
                request.media,
                crate::MediaAction::Original | crate::MediaAction::Excerpt { .. }
            ) && crate::asset_focus::supports_path(&input)),
        "local import expects a media file"
    );
    ensure!(input != path, "local import overlaps the staging file");
    if path.exists() {
        ensure_regular_file(path)?;
    }
    let pinned = crate::security::InputGuard::open(&input)?;
    let mut source = tokio::fs::File::open(&input).await?;
    let length = source.metadata().await?.len();
    let limit = request.max_bytes.unwrap_or(256 * 1024 * 1024 * 1024);
    ensure!(length <= limit, "the media exceeds the import size limit");
    let parent = path
        .parent()
        .context("missing local import staging directory")?;
    let temporary = tempfile::NamedTempFile::new_in(parent)?;
    let mut output = tokio::fs::File::from_std(temporary.reopen()?);
    let mut received = 0;
    let mut buffer = vec![0; 512 * 1024];
    let mut tick = std::time::Instant::now();
    loop {
        let count = operation(cancel, source.read(&mut buffer)).await??;
        if count == 0 {
            break;
        }
        received += count as u64;
        ensure!(received <= length, "local media changed during import");
        output.write_all(&buffer[..count]).await?;
        if tick.elapsed() >= Duration::from_millis(150) {
            report(received, Some(length));
            tick = std::time::Instant::now();
        }
    }
    ensure!(received == length, "local media changed during import");
    pinned.check()?;
    crate::security::mark_copy(&input, temporary.path())?;
    output.sync_all().await?;
    drop(output);
    ensure!(!cancel.is_cancelled(), "download paused");
    temporary
        .persist(path)
        .context("committing the staged local input")?;
    report(received, Some(length));
    Ok(())
}

async fn curl_download(
    store: &Store,
    request: &DownloadRequest,
    path: &Path,
    cancel: &CancellationToken,
    mut report: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    let url = &request.source;
    ensure!(
        url.password().is_none(),
        "use a trusted curl netrc file or an SSH key instead of passwords in URLs"
    );
    ensure!(
        url.scheme() == "sftp" || url.username().is_empty(),
        "username in URL is available for SFTP only"
    );
    let host = url.host_str().context("transport URL has no host")?;
    let host_check = Url::parse(&format!("http://{host}/"))?;
    validate_url(&host_check, request.allow_private)?;
    let curl = executable(store, "curl").await?;
    let mut version = command(&curl);
    let output = operation(
        cancel,
        tokio::time::timeout(
            Duration::from_secs(5),
            crate::components::capture(version.args(["--disable", "--version"]), 64 * 1024),
        ),
    )
    .await??
    .context("could not start curl")?;
    ensure!(output.status.success(), "curl version check failed");
    let description = String::from_utf8_lossy(&output.stdout);
    let capability = if request.http3 { "HTTP3" } else { url.scheme() };
    ensure!(
        description
            .split_whitespace()
            .any(|word| word == capability),
        "the installed curl does not support {capability}"
    );

    if path.exists() {
        ensure_regular_file(path)?;
    }
    let max_bytes = request.max_bytes.unwrap_or(4 * 1024 * 1024 * 1024 * 1024);
    let mut command = command(&curl);
    command
        .args([
            "--disable",
            "--fail",
            "--globoff",
            "--silent",
            "--noproxy",
            "*",
            "--connect-timeout",
            "15",
            "--speed-limit",
            "1",
            "--speed-time",
            "60",
        ])
        .arg("--proto")
        .arg(format!("={}", url.scheme()))
        .arg("--max-filesize")
        .arg(max_bytes.to_string())
        .arg("--output")
        .arg(path)
        .arg("--write-out")
        .arg("%{http_code}");
    let netrc = store.root().join("trust").join("netrc");
    if netrc.exists() {
        ensure_regular_file(&netrc)?;
        command.arg("--netrc-file").arg(netrc);
    }
    if request.http3 {
        command.arg("--http3-only");
    }
    if url.scheme() == "sftp" {
        let known_hosts = store.root().join("trust").join("known_hosts");
        ensure_regular_file(&known_hosts)
            .context("provide verified SFTP host keys in UFD Files/trust/known_hosts")?;
        command.arg("--knownhosts").arg(known_hosts);
        let private_key = store.root().join("trust").join("sftp.key");
        if private_key.exists() {
            ensure_regular_file(&private_key)?;
            command.arg("--key").arg(private_key);
        }
    }
    if matches!(url.scheme(), "ftp" | "ftps") {
        command.arg("--ftp-skip-pasv-ip");
    }
    if !request.allow_private
        && host_check
            .host()
            .is_some_and(|host| matches!(host, url::Host::Domain(_)))
    {
        let port = url.port().unwrap_or(match url.scheme() {
            "ftp" => 21,
            "ftps" => 990,
            "sftp" => 22,
            _ => 443,
        });
        let addresses = tokio::net::lookup_host((host, port)).await?;
        let ip = addresses
            .into_iter()
            .map(|address| address.ip())
            .find(|ip| {
                Url::parse(&format!(
                    "http://{}",
                    match ip {
                        std::net::IpAddr::V4(ip) => ip.to_string(),
                        std::net::IpAddr::V6(ip) => format!("[{ip}]"),
                    }
                ))
                .is_ok_and(|check| validate_url(&check, false).is_ok())
            })
            .context("the external transport host has no public address")?;
        let address = if ip.is_ipv6() {
            format!("[{ip}]")
        } else {
            ip.to_string()
        };
        command
            .arg("--resolve")
            .arg(format!("{host}:{port}:{address}"));
    }
    if path.exists() {
        fs::remove_file(path)?;
    }
    command
        .arg("--")
        .arg(url.as_str())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    ensure!(!cancel.is_cancelled(), "download paused");
    let mut child = command.spawn().context("starting curl")?;
    let status = supervise(&mut child, cancel, Duration::from_millis(160), || {
        let length = fs::metadata(path).map_or(0, |metadata| metadata.len());
        ensure!(
            length <= max_bytes,
            "the file exceeds the download byte limit"
        );
        report(length, None);
        Ok(())
    })
    .await?;
    ensure!(status.success(), "curl download failed ({status})");
    if request.http3 {
        let mut code = String::new();
        use tokio::io::AsyncReadExt;
        child
            .stdout
            .take()
            .context("missing curl response code")?
            .read_to_string(&mut code)
            .await?;
        ensure!(
            code == "200",
            "curl HTTP/3 expected a complete HTTP 200, received {code}"
        );
    }
    ensure_regular_file(path)?;
    let length = fs::metadata(path)?.len();
    ensure!(
        length <= max_bytes,
        "the file exceeds the download byte limit"
    );
    report(length, Some(length));
    Ok(())
}

pub(crate) fn validate_peer_scope(request: &DownloadRequest) -> Result<()> {
    ensure!(
        request.allow_peer_upload,
        "BitTorrent can upload data. Confirm permission with --allow-peer-upload."
    );
    ensure!(
        request.allow_private,
        "BitTorrent peers and trackers can use local-network addresses. Confirm network access with --allow-private."
    );
    ensure!(
        request.security == SecurityLevel::Standard,
        "enhanced safety cannot release data to peers before scanning"
    );
    Ok(())
}

async fn peer_download(
    store: &Store,
    #[cfg_attr(not(feature = "librqbit"), allow(unused_variables))] transfer: &Transfer,
    request: &DownloadRequest,
    path: &Path,
    cancel: &CancellationToken,
    mut report: impl FnMut(u64, Option<u64>) + Send,
) -> Result<()> {
    validate_peer_scope(request)?;
    #[cfg(feature = "librqbit")]
    {
        if request.source.scheme() != "file" {
            if let Some(hash) = v2::magnet_hash(&request.source)? {
                return v2::download(
                    transfer,
                    request,
                    path,
                    v2::Source::Magnet(hash),
                    cancel,
                    report,
                )
                .await;
            }
            return native_peer::download(request, path, None, cancel, report).await;
        }
        let source = local_path(&request.source)?;
        ensure_regular_file(&source)?;
        let metadata = crate::storage::read_bounded(&source, 4 * 1024 * 1024)?;
        if v2::is_metainfo(&metadata)? {
            return v2::download(
                transfer,
                request,
                path,
                v2::Source::Torrent(metadata),
                cancel,
                report,
            )
            .await;
        }
        let seeds = web_seed::Seeds::parse(&metadata)?;
        if !seeds.http.is_empty() {
            match web_seed::download(
                transfer,
                request,
                path,
                &metadata,
                &seeds,
                cancel,
                &mut report,
            )
            .await
            {
                Ok(()) => return Ok(()),
                Err(error) if !seeds.has_tracker || cancel.is_cancelled() => return Err(error),
                // A tracker may still provide peers after the HTTP mirrors fail.
                Err(_) => {}
            }
        }
        if !seeds.ftp {
            return native_peer::download(request, path, Some(metadata), cancel, report).await;
        }
    }
    let program = executable(store, "aria2c").await?;
    let root = path.with_extension("torrent-data");
    crate::storage::create_directory(&root)?;
    let input = if request.source.scheme() == "file" {
        let input = local_path(&request.source)?;
        ensure_regular_file(&input)?;
        ensure!(
            input
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("torrent")),
            "only local .torrent files are accepted"
        );
        input.into_os_string()
    } else {
        ensure!(
            request
                .source
                .query_pairs()
                .any(|(key, value)| key == "xt" && value.starts_with("urn:btih:")),
            "magnet link has no BitTorrent info hash"
        );
        ensure!(
            request.source.as_str().len() <= 16 * 1024,
            "magnet link too long"
        );
        request.source.as_str().into()
    };
    let max_bytes = request.max_bytes.unwrap_or(128 * 1024 * 1024 * 1024);
    let mut argument = std::ffi::OsString::from("--dir=");
    argument.push(&root);
    let mut process = command(&program);
    process
        .args([
            "--no-conf",
            "--enable-rpc=false",
            "--check-integrity=true",
            "--continue=true",
            "--seed-time=0",
            "--bt-enable-lpd=false",
            "--bt-save-metadata=false",
            "--enable-dht6=false",
            "--file-allocation=none",
            "--auto-file-renaming=false",
            "--allow-overwrite=false",
            "--summary-interval=0",
            "--download-result=hide",
        ])
        .arg(argument)
        .arg("--disable-ipv6=true")
        .arg("--dht-file-path")
        .arg(root.join("dht.dat"))
        .arg("--dht-file-path6")
        .arg(root.join("dht6.dat"));
    if request.allow_private && request.source.scheme() == "file" {
        process.arg("--enable-dht=false");
    }
    process
        .arg("--")
        .arg(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    ensure!(!cancel.is_cancelled(), "download paused");
    let mut child = process.spawn()?;
    let status = supervise(&mut child, cancel, Duration::from_millis(500), || {
        let (_, bytes) = peer_files(&root, max_bytes, true)?;
        report(bytes, None);
        Ok(())
    })
    .await?;
    ensure!(
        status.success(),
        "aria2 failed to finish the torrent ({status})"
    );
    let bytes = archive_aria2(&root, path, max_bytes, cancel).await?;
    report(bytes, Some(bytes));
    Ok(())
}

async fn archive_aria2(
    root: &Path,
    path: &Path,
    max_bytes: u64,
    cancel: &CancellationToken,
) -> Result<u64> {
    let (files, bytes) = peer_files(root, max_bytes, true)?;
    ensure!(!files.is_empty(), "torrent delivered no files");
    let files = files
        .into_iter()
        .map(|file| {
            let name = file
                .strip_prefix(root)?
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            Ok((name, file))
        })
        .collect::<Result<Vec<_>>>()?;
    archive_files(files, path, cancel).await?;
    Ok(bytes)
}

async fn archive_files(
    files: Vec<(String, PathBuf)>,
    path: &Path,
    cancel: &CancellationToken,
) -> Result<()> {
    let path = path.to_owned();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        if path.exists() {
            ensure_regular_file(&path)?;
        }
        let output = fs::File::create(path)?;
        let mut archive = zip::ZipWriter::new(output);
        let mut buffer = vec![0; 1024 * 1024];
        for (name, file) in files {
            ensure_regular_file(&file)?;
            archive.start_file(
                name,
                zip::write::SimpleFileOptions::default().large_file(true),
            )?;
            let mut input = fs::File::open(file)?;
            loop {
                ensure!(!cancel.is_cancelled(), "download paused");
                let count = io::Read::read(&mut input, &mut buffer)?;
                if count == 0 {
                    break;
                }
                io::Write::write_all(&mut archive, &buffer[..count])?;
            }
        }
        archive.finish()?.sync_all()?;
        Ok(())
    })
    .await?
}

async fn supervise(
    child: &mut tokio::process::Child,
    cancel: &CancellationToken,
    poll: Duration,
    mut progress: impl FnMut() -> Result<()>,
) -> Result<std::process::ExitStatus> {
    let error = loop {
        tokio::select! {
            status = child.wait() => return Ok(status?),
            _ = tokio::time::sleep(poll) => if let Err(error) = progress() { break error; },
            _ = cancel.cancelled() => break anyhow::anyhow!("download paused"),
        }
    };
    child
        .kill()
        .await
        .context("stopping external transfer before it can be retried")?;
    Err(error)
}

fn peer_files(directory: &Path, limit: u64, aria2: bool) -> Result<(Vec<PathBuf>, u64)> {
    let mut files = Vec::new();
    let mut pending = vec![directory.to_owned()];
    let mut bytes = 0_u64;
    let mut count = 0;
    while let Some(dir) = pending.pop() {
        crate::storage::ensure_directory(&dir)?;
        for item in fs::read_dir(&dir)? {
            let item = item?;
            count += 1;
            ensure!(count <= 8192, "torrent has too many filesystem entries");
            if item.file_type()?.is_dir() {
                pending.push(item.path());
            } else {
                ensure_regular_file(&item.path())?;
                if aria2
                    && (item
                        .path()
                        .extension()
                        .is_some_and(|extension| extension == "aria2")
                        || (dir == directory
                            && matches!(item.file_name().to_str(), Some("dht.dat" | "dht6.dat"))))
                {
                    continue;
                }
                bytes = bytes.saturating_add(item.metadata()?.len());
                ensure!(bytes <= limit, "torrent exceeds the download byte limit");
                files.push(item.path());
            }
        }
    }
    Ok((files, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_import_accepts_a_file_path_and_rejects_an_explicit_share() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let url = Url::from_file_path(file.path())
            .map_err(|_| anyhow::anyhow!("invalid fixture path"))?;
        assert!(local_path(&url).is_ok());
        let share = Url::parse("file://media.example.invalid/share/sample.mp4")?;
        assert!(local_path(&share).is_err());
        Ok(())
    }
}
