use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
use url::Url;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Performance {
    Lite,
    #[default]
    Balanced,
    UltraFast,
}

impl Performance {
    pub fn connections(self) -> usize {
        match self {
            Self::Lite => 2,
            Self::Balanced => 8,
            Self::UltraFast => 16,
        }
    }

    pub(crate) fn block_size(self) -> u64 {
        let mib = match self {
            Self::Lite => 2,
            Self::Balanced => 4,
            Self::UltraFast => 8,
        };
        mib * 1024 * 1024
    }

    pub(crate) fn initial_connections(self) -> usize {
        match self {
            Self::Lite => 2,
            Self::Balanced => 4,
            Self::UltraFast => 6,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecurityLevel {
    #[default]
    Standard,
    Enhanced,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct ScanPolicy {
    pub security: SecurityLevel,
    pub eset_scan: bool,
    pub defender_scan: bool,
}

impl ScanPolicy {
    pub fn for_level(security: SecurityLevel, settings: &crate::Settings) -> Self {
        Self {
            security,
            eset_scan: settings.eset_scan,
            defender_scan: settings.defender_scan,
        }
    }

    pub(crate) fn covers(self, required: Self) -> bool {
        self.security >= required.security
            && (!required.eset_scan || self.eset_scan)
            && (!required.defender_scan || self.defender_scan)
    }

    pub(crate) fn combined(self, other: Self) -> Self {
        Self {
            security: self.security.max(other.security),
            eset_scan: self.eset_scan || other.eset_scan,
            defender_scan: self.defender_scan || other.defender_scan,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum FocusFormat {
    Video,
    Audio,
    Frame,
    Gif,
    Subtitles,
}

/// Rectangle coordinates refer to the oriented, full-resolution image.
/// Text offsets are UTF-16 code units in the exact plain text shown by the GUI.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "as", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Excerpt {
    Picture {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    Text {
        #[serde(default)]
        page: u32,
        start: u32,
        end: u32,
    },
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum MediaAction {
    #[default]
    Original,
    OriginalAudio,
    Audio,
    NvidiaVsr {
        #[serde(default)]
        size: NvidiaSize,
        #[serde(default)]
        mode: NvidiaMode,
        #[serde(default)]
        model: NvidiaModel,
        #[serde(default)]
        quality: NvidiaQuality,
    },
    Clip {
        start: f64,
        end: f64,
        audio: bool,
    },
    Focus {
        start: f64,
        end: f64,
        format: FocusFormat,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        companion: Option<Url>,
    },
    Excerpt {
        part: u32,
        selection: Excerpt,
    },
    Merge {
        audio: Url,
    },
}

impl MediaAction {
    pub(crate) fn companion(&self) -> Option<&Url> {
        match self {
            Self::Merge { audio }
            | Self::Focus {
                companion: Some(audio),
                ..
            } => Some(audio),
            _ => None,
        }
    }

    pub(crate) fn selection(&self) -> Option<(f64, f64, FocusFormat)> {
        match *self {
            Self::Clip { start, end, audio } => Some((
                start,
                end,
                if audio {
                    FocusFormat::Audio
                } else {
                    FocusFormat::Video
                },
            )),
            Self::Focus {
                start, end, format, ..
            } => Some((start, end, format)),
            _ => None,
        }
    }

    pub(crate) fn extension(&self) -> Option<&'static str> {
        match self {
            Self::Original => None,
            Self::OriginalAudio => Some("m4a"),
            Self::Audio | Self::Clip { audio: true, .. } => Some("mp3"),
            Self::NvidiaVsr { .. } => Some("mkv"),
            Self::Excerpt { selection, .. } => Some(match selection {
                Excerpt::Picture { .. } => "png",
                Excerpt::Text { .. } => "txt",
            }),
            Self::Focus { format, .. } => Some(match format {
                FocusFormat::Audio => "mp3",
                FocusFormat::Video => "mp4",
                FocusFormat::Frame => "png",
                FocusFormat::Gif => "gif",
                FocusFormat::Subtitles => "srt",
            }),
            Self::Merge { .. } | Self::Clip { audio: false, .. } => Some("mp4"),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum NvidiaSize {
    Scale { factor: u8 },
    Fit { width: u32, height: u32 },
}

impl Default for NvidiaSize {
    fn default() -> Self {
        Self::Scale { factor: 2 }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum NvidiaMode {
    Lite,
    #[default]
    Balanced,
    Boosted,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum NvidiaModel {
    Quality3,
    #[default]
    Quality4,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum NvidiaQuality {
    #[default]
    High,
    Maximum,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct NvidiaSettings {
    pub size: NvidiaSize,
    pub mode: NvidiaMode,
    pub model: NvidiaModel,
    pub quality: NvidiaQuality,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ResumeAccess {
    pub allow_private: bool,
    pub allow_peer_upload: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DownloadRequest {
    pub source: Url,
    /// The page the user selected this asset from. Never persist page URLs or tokens.
    #[serde(skip)]
    pub referring_page: Option<Url>,
    pub destination: PathBuf,
    #[serde(default)]
    pub mirrors: Vec<Url>,
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub performance: Performance,
    #[serde(default)]
    pub security: SecurityLevel,
    #[serde(default)]
    pub media: MediaAction,
    #[serde(default)]
    pub allow_private: bool,
    #[serde(default)]
    pub allow_peer_upload: bool,
    #[serde(default)]
    pub http3: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bind_addresses: Vec<std::net::IpAddr>,
    /// The resolver identified a manifest served without a manifest filename.
    #[serde(default, skip_serializing_if = "is_false")]
    pub manifest: bool,
    pub max_bytes: Option<u64>,
    /// Opaque key bound to an immutable ZIP directory. Omitted for ordinary jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zip_member: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl DownloadRequest {
    pub fn new(source: Url, destination: PathBuf) -> Self {
        Self {
            source,
            referring_page: None,
            destination,
            mirrors: Vec::new(),
            expected_sha256: None,
            performance: Performance::default(),
            security: SecurityLevel::default(),
            media: MediaAction::default(),
            allow_private: false,
            allow_peer_upload: false,
            http3: false,
            bind_addresses: Vec::new(),
            manifest: false,
            max_bytes: None,
            zip_member: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Queued,
    Downloading,
    Paused,
    Verifying,
    Processing,
    Scanning,
    AwaitingScan,
    Quarantined,
    Complete,
    Failed,
}

/// Observations from the most recent HTTP transfer in a job. No addresses,
/// request headers or signed query strings are recorded here.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub struct TransferInsights {
    pub range_mode: bool,
    #[serde(default)]
    pub live_preview: bool,
    pub whole_fallback: bool,
    pub warm_start: bool,
    pub sources: usize,
    pub resumed_bytes: u64,
    pub peak_tasks: usize,
    pub target_bytes: u64,
    pub handovers: usize,
    pub limit_events: usize,
    pub best_rate: u64,
    pub sampled_tasks: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Progress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insights: Option<TransferInsights>,
    pub id: String,
    pub phase: Phase,
    pub received: u64,
    pub total: Option<u64>,
    pub recent_bytes: u64,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processing_fraction: Option<f64>,
}

pub type ProgressHandler = Arc<dyn Fn(Progress) + Send + Sync>;

/// The bounded ZIP pass checks metadata and samples prefixes. The number of
/// samples never implies a complete malware scan of any member.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveInspection {
    pub zip_entries: Option<usize>,
    pub sampled_entries: usize,
    pub limited: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct JobRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insights: Option<TransferInsights>,
    pub id: String,
    pub source_label: String,
    pub destination: PathBuf,
    pub request: Option<DownloadRequest>,
    #[serde(default)]
    pub scan_policy: Option<ScanPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_inspection: Option<ArchiveInspection>,
    pub phase: Phase,
    pub received: u64,
    pub total: Option<u64>,
    pub sha256: Option<String>,
    pub detail: String,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub elapsed_ms: std::collections::BTreeMap<Phase, u64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AssetKind {
    Audio,
    Video,
    Image,
    Playlist,
    #[default]
    File,
}

/// Presentation hints, never used as authority for a URL, filename, or merge.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AssetRole {
    Main,
    Audio,
    Subtitles,
    Cover,
    Collection,
    Related,
    Documents,
    Fonts,
    Graphics,
    Models,
    Data,
    Archives,
    Software,
    Source,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AssetContext {
    pub role: AssetRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Asset {
    pub title: String,
    pub url: Url,
    pub kind: AssetKind,
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
    /// An accompanying audio stream for a video whose tracks are served separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion_audio: Option<Url>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Box<AssetContext>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Discovery {
    pub title: String,
    pub assets: Vec<Asset>,
    pub note: Option<String>,
}

/// Distinguishes a transferable file from a page with selectable resources.
#[derive(Clone, Debug)]
pub enum LinkResolution {
    File(Asset),
    Page(Discovery),
}

impl LinkResolution {
    pub fn into_discovery(self) -> Discovery {
        match self {
            Self::File(asset) => Discovery {
                title: asset.title.clone(),
                assets: vec![asset],
                note: None,
            },
            Self::Page(discovery) => discovery,
        }
    }
}
