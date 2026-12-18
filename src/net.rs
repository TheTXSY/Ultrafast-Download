use anyhow::{Context, Result, ensure};
use reqwest::{Client, RequestBuilder, Response, dns, redirect};
use std::{
    collections::HashMap,
    io::Read,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::{Host, Url};

mod admission;
pub(crate) use admission::{Permit, Traffic, ULTRA_RANGE_LIMIT};
mod body;
pub(crate) use body::{
    ContentRange, Encoding, TRANSFER_CHUNK, encoding, identity_encoded, next_chunk, strong_etag,
};
mod retry;
pub(crate) use retry::{MAX_ATTEMPTS, backoff, retry_read, retryable, status_error};
pub(crate) const DOCUMENT_ENCODINGS: &str = "gzip, deflate, br, identity";

const USER_AGENT: &str = concat!("UFD/", env!("CARGO_PKG_VERSION"));
pub(crate) type UrlScope = Arc<dyn Fn(&Url) -> bool + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Http {
    public: Client,
    direct: Client,
    limits: Arc<admission::Admission>,
    buffers: Arc<Semaphore>,
    bound: Arc<Mutex<HashMap<(IpAddr, bool), Client>>>,
    scope: Option<UrlScope>,
}

impl Http {
    pub fn new() -> Result<Self> {
        Ok(Self {
            public: scoped_client(false, |_| true)?,
            direct: scoped_client(true, |_| true)?,
            limits: Arc::default(),
            buffers: Arc::new(Semaphore::new(128)),
            bound: Arc::default(),
            scope: None,
        })
    }

    pub(crate) fn within(&self, scope: UrlScope) -> Result<Self> {
        let public = scope.clone();
        let direct = scope.clone();
        Ok(Self {
            public: scoped_client(false, move |url| public(url))?,
            direct: scoped_client(true, move |url| direct(url))?,
            limits: self.limits.clone(),
            buffers: self.buffers.clone(),
            bound: Arc::default(),
            scope: Some(scope),
        })
    }

    fn require_scope(&self, url: &Url) -> Result<()> {
        ensure!(
            self.scope.as_ref().is_none_or(|scope| scope(url)),
            "URL is outside the request scope"
        );
        Ok(())
    }

    pub fn client(&self, url: &Url, allow_private: bool) -> Result<&Client> {
        self.require_scope(url)?;
        validate_url(url, allow_private)?;
        Ok(if allow_private {
            &self.direct
        } else {
            &self.public
        })
    }

    pub async fn get(&self, url: &Url, allow_private: bool) -> Result<Response> {
        send(self.client(url, allow_private)?.get(url.clone())).await
    }

    pub(crate) fn route(
        &self,
        url: &Url,
        allow_private: bool,
        local: Option<IpAddr>,
    ) -> Result<Client> {
        let Some(local) = local else {
            return Ok(self.client(url, allow_private)?.clone());
        };
        self.client(url, allow_private)?;
        let mut clients = self.bound.lock().unwrap();
        let key = (local, allow_private);
        if let Some(client) = clients.get(&key) {
            return Ok(client.clone());
        }
        if clients.len() >= 16 {
            clients.clear();
        }
        let scope = self.scope.clone();
        let client = make_client(
            allow_private,
            move |url| scope.as_ref().is_none_or(|scope| scope(url)),
            Some(local),
        )?;
        clients.insert(key, client.clone());
        Ok(client)
    }

    pub(crate) async fn admit(&self, url: &Url, traffic: Traffic) -> Result<Permit> {
        self.require_scope(url)?;
        self.limits.acquire(url, traffic).await
    }

    pub(crate) fn try_admit(&self, url: &Url, traffic: Traffic) -> Result<Option<Permit>> {
        self.require_scope(url)?;
        Ok(self.limits.try_acquire(url, traffic))
    }

    /// Charge held application buffers in 64 KiB units. TLS and socket buffers
    /// are owned by the transport and remain bounded by request admission.
    pub(crate) async fn buffer(&self, bytes: usize) -> Result<OwnedSemaphorePermit> {
        let units = bytes.div_ceil(TRANSFER_CHUNK).clamp(1, 128) as u32;
        Ok(self.buffers.clone().acquire_many_owned(units).await?)
    }
}

pub(crate) fn scoped_client(
    allow_private: bool,
    allow_redirect: impl Fn(&Url) -> bool + Send + Sync + 'static,
) -> Result<Client> {
    make_client(allow_private, allow_redirect, None)
}

fn make_client(
    allow_private: bool,
    allow_redirect: impl Fn(&Url) -> bool + Send + Sync + 'static,
    local: Option<IpAddr>,
) -> Result<Client> {
    let redirect_policy = redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 8 {
            return attempt.error("redirect limit reached");
        }
        if !allow_redirect(attempt.url()) {
            return attempt.error("redirect is outside the request scope");
        }
        if attempt
            .previous()
            .last()
            .is_some_and(|url| url.scheme() == "https")
            && attempt.url().scheme() != "https"
        {
            return attempt.error("HTTPS redirect downgraded transport security");
        }
        match validate_url(attempt.url(), allow_private) {
            Ok(()) => attempt.follow(),
            Err(error) => attempt.error(std::io::Error::other(error.to_string())),
        }
    });
    let mut builder = Client::builder()
        .user_agent(USER_AGENT)
        .redirect(redirect_policy)
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(25))
        .pool_max_idle_per_host(8)
        .no_proxy();
    if !allow_private {
        builder = builder.dns_resolver(Arc::new(PublicResolver));
    }
    if let Some(local) = local {
        builder = builder.local_address(local);
    }
    Ok(builder.build()?)
}

struct PublicResolver;

impl dns::Resolve for PublicResolver {
    fn resolve(&self, name: dns::Name) -> dns::Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|address| is_public(address.ip()))
                .collect();
            if addresses.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "no public address",
                )
                .into());
            }
            Ok(Box::new(addresses.into_iter()) as dns::Addrs)
        })
    }
}

pub(crate) fn validate_url(url: &Url, allow_private: bool) -> Result<()> {
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "URL must use HTTP or HTTPS"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "URL credentials are unsupported"
    );
    let host = url.host().context("URL has no host")?;
    if !allow_private {
        let public = match host {
            Host::Ipv4(address) => is_public(IpAddr::V4(address)),
            Host::Ipv6(address) => is_public(IpAddr::V6(address)),
            Host::Domain(domain) => {
                let domain = domain.trim_end_matches('.');
                domain.contains('.')
                    && !domain.ends_with(".local")
                    && !domain.ends_with(".localhost")
            }
        };
        ensure!(
            public,
            "private or local addresses require explicit authorization"
        );
    }
    Ok(())
}

pub(crate) fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [first, second, third, _] = address.octets();
            !address.is_private()
                && !address.is_loopback()
                && !address.is_link_local()
                && !address.is_broadcast()
                && !address.is_multicast()
                && first != 0
                && first < 240
                && !(first == 100 && (64..=127).contains(&second))
                && !matches!(
                    (first, second, third),
                    (192, 0, 0 | 2) | (198, 51, 100) | (203, 0, 113)
                )
                && !(first == 198 && matches!(second, 18 | 19))
        }
        IpAddr::V6(address) => {
            if let Some(mapped) = address.to_ipv4_mapped() {
                return is_public(IpAddr::V4(mapped));
            }
            let [first, second, ..] = address.segments();
            first & 0xe000 == 0x2000 && !(first == 0x2001 && second == 0x0db8) && first != 0x2002
        }
    }
}

pub(crate) async fn send(builder: RequestBuilder) -> Result<Response> {
    Ok(builder.send().await.map_err(reqwest::Error::without_url)?)
}

pub(crate) async fn bounded_body(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    if let Some(length) = response.content_length() {
        ensure!(length <= limit as u64, "response exceeds {limit} bytes");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        ensure!(
            chunk.len() <= limit - bytes.len(),
            "response exceeds {limit} bytes"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn decoded_body(response: Response, limit: usize) -> Result<Vec<u8>> {
    if identity_encoded(response.headers()) {
        return bounded_body(response, limit).await;
    }
    let encoding = body::encoding(response.headers())?;
    let body = bounded_body(response, limit).await?;
    // Limit simultaneous decoder workspaces, especially Brotli windows. Keep
    // the permit with the blocking work, even if its async caller is dropped.
    static DECODERS: Semaphore = Semaphore::const_new(2);
    let slot = DECODERS.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let mut decoded = Vec::new();
        let decoder: Box<dyn Read + '_> = match encoding {
            body::Encoding::Gzip => Box::new(flate2::read::MultiGzDecoder::new(body.as_slice())),
            body::Encoding::Deflate => Box::new(flate2::read::ZlibDecoder::new(body.as_slice())),
            body::Encoding::Brotli => Box::new(brotli_decompressor::Decompressor::new(
                body.as_slice(),
                8192,
            )),
        };
        decoder
            .take((limit as u64).saturating_add(1))
            .read_to_end(&mut decoded)?;
        ensure!(
            decoded.len() <= limit,
            "decoded response exceeds {limit} bytes"
        );
        Ok(decoded)
    })
    .await?
}

pub(crate) fn checked(response: Response) -> Result<Response> {
    if !response.status().is_success() {
        return Err(status_error(&response));
    }
    Ok(response)
}

pub(crate) fn source_label(url: &Url) -> String {
    match url.scheme() {
        "magnet" => "magnet link".into(),
        "file" => "local file".into(),
        _ => format!(
            "{}://{}{}",
            url.scheme(),
            url.host_str().unwrap_or(""),
            url.path()
        ),
    }
}
