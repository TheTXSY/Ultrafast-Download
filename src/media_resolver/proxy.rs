use crate::net::{is_public, validate_url};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream, lookup_host},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use url::Url;

/// Restricts the optional resolver's proxy requests to public HTTPS servers.
pub(super) struct Proxy {
    pub(super) url: String,
    task: JoinHandle<()>,
}

impl Proxy {
    pub(super) async fn start() -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let password = uuid::Uuid::new_v4().simple().to_string();
        let authorization = format!("Basic {}", STANDARD.encode(format!("ufd:{password}")));
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    connection = listener.accept(), if connections.len() < 8 => {
                        let Ok((stream, _)) = connection else { break };
                        let authorization = authorization.clone();
                        connections.spawn(async move {
                            let _ = tunnel(stream, &authorization).await;
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Ok(Self {
            url: format!("http://ufd:{password}@{address}"),
            task,
        })
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn tunnel(mut stream: TcpStream, authorization: &str) -> Result<()> {
    let result = timeout(Duration::from_secs(10), async {
        let headers = read_headers(&mut stream).await?;
        let target = target(&headers, authorization)?;
        let host = target
            .host_str()
            .context("missing proxy target")?
            .trim_matches(['[', ']']);
        let addresses: Vec<_> = lookup_host((host, 443))
            .await?
            .filter(|address| is_public(address.ip()))
            .collect();
        ensure!(!addresses.is_empty(), "proxy target has no public address");
        Ok::<_, anyhow::Error>(TcpStream::connect(addresses.as_slice()).await?)
    })
    .await;
    if let Ok(Ok(mut remote)) = result {
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        copy_bidirectional(&mut stream, &mut remote).await?;
    } else {
        stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
    }
    Ok(())
}

async fn read_headers(stream: &mut TcpStream) -> Result<String> {
    let mut buffer = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let count = stream.read(&mut chunk).await?;
        ensure!(count > 0, "proxy connection closed");
        buffer.extend_from_slice(&chunk[..count]);
        ensure!(buffer.len() <= 8192, "proxy headers are too large");
        if buffer.ends_with(b"\r\n\r\n") {
            return Ok(String::from_utf8(buffer)?);
        }
    }
}

fn target(headers: &str, authorization: &str) -> Result<Url> {
    let mut lines = headers.lines();
    let mut request = lines
        .next()
        .context("missing proxy request")?
        .split_whitespace();
    ensure!(
        request.next() == Some("CONNECT"),
        "HTTPS proxy requires CONNECT"
    );
    let authority = request.next().context("missing CONNECT authority")?;
    ensure!(
        matches!(request.next(), Some("HTTP/1.0" | "HTTP/1.1")) && request.next().is_none(),
        "invalid CONNECT request"
    );
    ensure!(
        authority.ends_with(":443") && !authority.contains(['/', '\\', '?', '#', '@', '%']),
        "invalid HTTPS proxy authority"
    );
    ensure!(
        lines
            .filter_map(|line| line.split_once(':'))
            .any(|(key, value)| {
                key.eq_ignore_ascii_case("proxy-authorization") && value.trim() == authorization
            }),
        "proxy authorization failed"
    );
    let url = Url::parse(&format!("https://{authority}/"))?;
    validate_url(&url, false)?;
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connects_only_to_authorized_public_https_targets() {
        let request = |authority| {
            format!("CONNECT {authority} HTTP/1.1\r\nProxy-Authorization: Basic trusted\r\n\r\n")
        };
        let headers = request("example.org:443");
        assert!(target(&headers, "Basic trusted").is_ok());
        assert!(target(&headers, "Basic other").is_err());
        for authority in [
            "127.0.0.1:443",
            "[::1]:443",
            "example.org:80",
            "example.org@127.0.0.1:443",
            "example.org/path:443",
        ] {
            assert!(target(&request(authority), "Basic trusted").is_err());
        }
    }
}
