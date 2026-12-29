use crate::{
    Asset, CrawlOptions, CrawlResult, Discovery, LinkResolution, Store, discovery,
    net::Http,
    protocols,
    storage::{read_json, sha256, unix_time, write_json},
    transfer::Transfer,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use url::Url;

mod collections;
mod components;
mod delivery;
mod input;
mod job;
mod marketplace;
mod mirroring;
mod preview;
mod progress;
mod recovery;

pub use mirroring::MirrorResult;
pub use preview::AssetSample;

// Only concurrent readers share a result. A completed flight has no strong
// owner in this table, so a signed URL never becomes an in-memory page cache.
type PageFlights = Mutex<HashMap<String, Weak<tokio::sync::OnceCell<LinkResolution>>>>;

/// One engine can serve the GUI, CLI and integrations with a shared connection budget.
#[derive(Clone)]
pub struct Engine {
    store: Store,
    http: Http,
    transfer: Transfer,
    slots: Arc<Semaphore>,
    resolver_slots: Arc<Semaphore>,
    page_flights: Arc<PageFlights>,
    inspector: Option<Arc<crate::security::Inspector>>,
    // Only the clone running an immediate export retains its inspected source.
    document: Option<Arc<crate::FocusDocument>>,
}

impl Engine {
    pub fn new(store: Store) -> Result<Self> {
        let http = Http::new()?;
        let transfer = Transfer::new(http.clone());
        Ok(Self {
            store,
            http,
            transfer,
            slots: Arc::new(Semaphore::new(8)),
            resolver_slots: Arc::new(Semaphore::new(2)),
            page_flights: Default::default(),
            inspector: None,
            document: None,
        })
    }

    pub fn with_inspection_worker(mut self, executable: PathBuf) -> Self {
        self.inspector = Some(Arc::new(crate::security::Inspector::new(executable)));
        self
    }

    pub(crate) fn zip_transfer(&self) -> &Transfer {
        &self.transfer
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn with_focus_document(mut self, document: Option<Arc<crate::FocusDocument>>) -> Self {
        self.document = document;
        self
    }

    pub async fn discover(&self, source: &Url, allow_private: bool) -> Result<Discovery> {
        Ok(self
            .inspect_link(source, allow_private)
            .await?
            .into_discovery())
    }

    pub async fn inspect_link(&self, source: &Url, allow_private: bool) -> Result<LinkResolution> {
        self.inspect_link_with_formats(source, allow_private, false)
            .await
    }

    pub async fn inspect_link_with_formats(
        &self,
        source: &Url,
        allow_private: bool,
        more_formats: bool,
    ) -> Result<LinkResolution> {
        self.inspect_page(source, allow_private, more_formats, more_formats)
            .await
    }

    /// Explicit refreshes bypass the five-minute page cache without forcing
    /// users to install an external media provider.
    pub async fn inspect_page(
        &self,
        source: &Url,
        allow_private: bool,
        more_formats: bool,
        fresh: bool,
    ) -> Result<LinkResolution> {
        self.store.require_consent()?;
        let native = self.inspect_native(source, allow_private, fresh).await;
        if matches!(&native, Ok(LinkResolution::File(_)))
            || (!more_formats
                && matches!(&native, Ok(LinkResolution::Page(page)) if page.assets.iter().any(discovery::primary_media)))
            || allow_private
            || source.scheme() != "https"
            || !self.media_resolver_available()
        {
            return native;
        }
        match (self.discover_media(source).await, native) {
            (Ok(mut media), Ok(LinkResolution::Page(page))) => {
                for asset in page.assets {
                    if !media.assets.iter().any(|item| item.url == asset.url) {
                        media.assets.push(asset);
                    }
                }
                Ok(LinkResolution::Page(media))
            }
            (Ok(media), _) => Ok(LinkResolution::Page(media)),
            (Err(error), Ok(LinkResolution::Page(mut page))) => {
                if !more_formats && page.assets.is_empty() {
                    page.note
                        .get_or_insert_with(|| format!("{error} 可在原网页用 UFD 扩展框选。"));
                }
                Ok(LinkResolution::Page(page))
            }
            (Err(_), native) => native,
        }
    }

    pub async fn install_media_support(
        &self,
        cancel: &CancellationToken,
        notify: &(dyn Fn(&str, u64, u64) + Send + Sync),
    ) -> Result<()> {
        self.install_media_pack(crate::MediaPack::All, cancel, notify)
            .await
    }
    pub async fn install_media_pack(
        &self,
        pack: crate::MediaPack,
        cancel: &CancellationToken,
        notify: &(dyn Fn(&str, u64, u64) + Send + Sync),
    ) -> Result<()> {
        self.install_media_pack_with_progress(pack, cancel, &|label, done, total, _| {
            notify(label, done, total)
        })
        .await
    }

    pub async fn install_media_pack_with_progress(
        &self,
        pack: crate::MediaPack,
        cancel: &CancellationToken,
        notify: crate::media_support::Notify<'_>,
    ) -> Result<()> {
        crate::media_support::install(&self.store, self.inspector.as_deref(), pack, cancel, notify)
            .await
    }

    pub fn media_resolver_available(&self) -> bool {
        crate::media_resolver::available(&self.store)
    }

    pub async fn discover_media(&self, source: &Url) -> Result<Discovery> {
        self.store.require_consent()?;
        let _permit = self.resolver_slots.acquire().await?;
        crate::media_resolver::resolve(&self.http, &self.store, source).await
    }

    /// A user-enabled collection watch never starts the optional external
    /// resolver or requests LAN access, even if an interactive tab can.
    pub async fn check_collection(&self, source: &Url) -> Result<Discovery> {
        self.store.require_consent()?;
        anyhow::ensure!(
            source.scheme() == "https" && source.query().is_none() && source.fragment().is_none(),
            "collection checks require a public HTTPS URL without query or fragment"
        );
        crate::net::validate_url(source, false)?;
        Ok(self
            .inspect_native(source, false, true)
            .await?
            .into_discovery())
    }

    async fn inspect_native(
        &self,
        source: &Url,
        allow_private: bool,
        fresh: bool,
    ) -> Result<LinkResolution> {
        let public = !allow_private
            && matches!(source.scheme(), "http" | "https")
            && source.query().is_none()
            && source.host_str() != Some("drive.google.com");
        let rules = marketplace::site_rules(&self.store);
        let key = sha256(&serde_json::to_vec(&(source, &rules, allow_private))?);
        let cache = self
            .store
            .root()
            .join("cache")
            .join(format!("page-v12-{key}.json"));
        if public
            && !fresh
            && let Ok(saved) = read_json::<CachedDiscovery>(&cache)
            && unix_time().saturating_sub(saved.saved_at) < 300
        {
            return Ok(LinkResolution::Page(saved.discovery));
        }
        let flight = {
            let mut pages = self.page_flights.lock().unwrap();
            pages.retain(|_, slot| slot.strong_count() != 0);
            let entry = pages.entry(format!("{fresh}-{key}")).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let slot = Arc::new(tokio::sync::OnceCell::new());
                *entry = Arc::downgrade(&slot);
                slot
            })
        };
        // If the initiating caller cancels, a waiter can still initialize the cell.
        let resolution = flight
            .get_or_try_init(|| async {
                let resolution =
                    discovery::discover_with_rules(&self.http, source, allow_private, rules)
                        .await?;
                if public
                    && let LinkResolution::Page(discovery) = &resolution
                    && !discovery.assets.is_empty()
                    && discovery.assets.iter().all(|asset| {
                        asset.url.query().is_none()
                            && asset
                                .companion_audio
                                .as_ref()
                                .is_none_or(|a| a.query().is_none())
                    })
                    && self
                        .store
                        .cache_bytes()
                        .is_ok_and(|bytes| bytes < 24 * 1024 * 1024)
                {
                    let saved = CachedDiscovery {
                        saved_at: unix_time(),
                        discovery: discovery.clone(),
                    };
                    let _ = write_json(&cache, &saved);
                }
                Ok::<_, anyhow::Error>(resolution)
            })
            .await?;
        Ok(resolution.clone())
    }

    pub async fn crawl(&self, source: &Url, options: CrawlOptions) -> Result<CrawlResult> {
        self.store.require_consent()?;
        discovery::crawl(
            &self.http,
            source,
            options,
            marketplace::site_rules(&self.store),
        )
        .await
    }

    pub async fn webdav(&self, source: &Url, allow_private: bool) -> Result<Vec<Asset>> {
        self.store.require_consent()?;
        protocols::dav_list(source, allow_private).await
    }

    #[cfg(feature = "plugins")]
    pub async fn discover_with_plugin(
        &self,
        name: &str,
        source: &Url,
        allow_private: bool,
    ) -> Result<Discovery> {
        self.store.require_consent()?;
        let _permit = self.resolver_slots.acquire().await?;
        crate::plugin::resolve(&self.store, name, source, allow_private).await
    }
}

#[derive(Deserialize, Serialize)]
struct CachedDiscovery {
    saved_at: u64,
    discovery: Discovery,
}
