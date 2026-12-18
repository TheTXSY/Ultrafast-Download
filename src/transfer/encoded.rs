//! Full responses from servers which ignore Accept-Encoding: identity.
//! Encoded offsets are never used for range assembly or resume.
use super::remove_checkpoint;
use crate::{
    cancel::operation,
    net::{Encoding, Http, TRANSFER_CHUNK, decoded_body, encoding},
};
use anyhow::{Result, ensure};
use async_compression::tokio::bufread::{GzipDecoder, ZlibDecoder};
use futures_util::StreamExt;
use reqwest::Response;
use std::{
    io,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
};
use tokio_util::{io::StreamReader, sync::CancellationToken};

// Forced compression is exceptional. Bound both input and output even if a
// caller didn't set a size limit. Ordinary identity downloads are unaffected.
const ENCODED_LIMIT: u64 = 512 * 1024 * 1024;
const BROTLI_LIMIT: u64 = 8 * 1024 * 1024;

pub(super) async fn stream(
    http: &Http,
    response: Response,
    path: &Path,
    max_bytes: u64,
    cancel: &CancellationToken,
    report: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<u64> {
    let coding = encoding(response.headers())?;
    let limit = max_bytes.min(ENCODED_LIMIT);
    let wire_limit = limit + limit / 64 + TRANSFER_CHUNK as u64;
    ensure!(
        response.content_length().is_none_or(|n| n <= wire_limit),
        "encoded response exceeds the download byte limit"
    );
    report(0, None);
    if matches!(coding, Encoding::Brotli) {
        let bytes = operation(
            cancel,
            decoded_body(response, BROTLI_LIMIT.min(wire_limit) as usize),
        )
        .await??;
        let size = bytes.len() as u64;
        ensure!(
            size <= limit,
            "decoded file exceeds the download byte limit"
        );
        remove_checkpoint(&path.with_extension("checkpoint.json")).await?;
        let mut file = File::create(path).await?;
        file.write_all(&bytes).await?;
        file.flush().await?;
        file.sync_all().await?;
        return Ok(size);
    }
    let wire = AtomicU64::new(0);
    let stream = response.bytes_stream().map(|item| {
        let bytes = item.map_err(|error| io::Error::other(error.without_url()))?;
        let n = bytes.len() as u64;
        if wire.fetch_add(n, Ordering::Relaxed) + n > wire_limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "encoded response exceeds the byte limit",
            ));
        }
        Ok(bytes)
    });
    let mut input = StreamReader::new(stream);
    let mut reader: Box<dyn AsyncRead + Send + Unpin + '_> = match coding {
        Encoding::Gzip => {
            let mut gzip = GzipDecoder::new(&mut input);
            gzip.multiple_members(true);
            Box::new(gzip)
        }
        Encoding::Deflate => Box::new(ZlibDecoder::new(&mut input)),
        Encoding::Brotli => unreachable!(),
    };
    let _buffer = operation(cancel, http.buffer(TRANSFER_CHUNK)).await??;
    let mut buffer = vec![0; TRANSFER_CHUNK];
    let mut received = 0;
    let mut last_update = Instant::now();
    remove_checkpoint(&path.with_extension("checkpoint.json")).await?;
    let mut file = File::create(path).await?;
    let result = async {
        loop {
            let n = operation(cancel, reader.read(&mut buffer)).await??;
            if n == 0 {
                break;
            }
            received += n as u64;
            ensure!(
                received <= limit,
                "decoded file exceeds the download byte limit"
            );
            ensure!(
                received <= 4 * 1024 * 1024 + 256 * wire.load(Ordering::Relaxed),
                "excessive HTTP compression ratio"
            );
            file.write_all(&buffer[..n]).await?;
            if last_update.elapsed() >= Duration::from_millis(140) {
                report(received, None);
                last_update = Instant::now();
            }
        }
        Ok::<_, anyhow::Error>(())
    }
    .await;
    file.flush().await?;
    result?;
    drop(reader);
    ensure!(
        operation(cancel, input.read(&mut buffer[..1])).await?? == 0,
        "trailing bytes in compressed response"
    );
    file.sync_all().await?;
    Ok(received)
}
