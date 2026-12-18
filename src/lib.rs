//! Ultrafast Download (UFD) by TheTXSY
//!
//! Shared engine for the UFD desktop app, CLI and Rust integrations.
//! The UFD Attribution License 1.0 requires prominent credit for products
//! and services using this engine. See the LICENSE file in the crate.

mod asset_focus;
mod bilibili;
mod boost;
mod bridge;
mod cancel;
mod components;
mod discovery;
mod engine;
mod media;
mod media_resolver;
mod media_support;
mod mirror;
mod model;
mod native_mp4;
mod net;
#[cfg(feature = "plugins")]
mod plugin;
mod protocols;
mod security;
mod storage;
mod transfer;
mod update;

pub use asset_focus::{FocusDocument, FocusPage};
pub use boost::{Hardware, hardware, power_helper, request_power_lease, request_power_restore};
pub use bridge::{
    BROWSER_PORT, BrowserBridge, BrowserImport, discover_rendered_page,
    discover_rendered_page_indexed,
};
pub use components::{ComponentInfo, components};
pub use discovery::{CrawlOptions, CrawlResult, CrawledPage, official_page_handoff};
pub use engine::{AssetSample, Engine, MirrorResult};
pub use media::{Caption, MediaPreview, destination_for};
pub use media_support::{MediaInstallStep, MediaPack, MediaSupport, media_support};
pub use model::*;
#[cfg(feature = "plugins")]
pub use plugin::{Plugin, install_plugin};
pub use security::{ScannerSupport, inspection_limits, launch_inspection_worker, scanner_support};
pub use storage::{
    InterfaceLanguage, POLICY, POLICY_VERSION, Settings, Store, policy_digest, safe_filename,
};
pub use update::{UpdateManifest, verify_update};
