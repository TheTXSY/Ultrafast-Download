use crate::{
    cancel::operation,
    model::{JobRecord, NvidiaSettings, Performance, SecurityLevel},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

pub const POLICY: &str = include_str!("../USAGE-POLICY.md");
pub const POLICY_VERSION: &str = "4";
const METADATA_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, clap::ValueEnum)]
pub enum InterfaceLanguage {
    #[default]
    #[value(name = "zh-CN", alias = "zh")]
    #[serde(rename = "zh-CN")]
    Chinese,
    #[value(name = "en")]
    #[serde(rename = "en")]
    English,
    #[value(name = "fr")]
    #[serde(rename = "fr")]
    French,
}

impl InterfaceLanguage {
    pub fn usage_policy(self) -> &'static str {
        match self {
            Self::Chinese => POLICY,
            Self::English => include_str!("../USAGE-POLICY.en.md"),
            Self::French => include_str!("../USAGE-POLICY.fr.md"),
        }
    }

    pub fn policy_summary(self) -> &'static str {
        let text = self.usage_policy();
        text.match_indices("\n## ")
            .nth(1)
            .map_or(text, |(end, _)| text[..end].trim_end())
    }
}

/// Bind consent to all three texts. Changing languages or checkout line endings
/// must not prompt again, but an edit to any translation must invalidate consent.
pub fn policy_digest() -> &'static str {
    use InterfaceLanguage::{Chinese, English, French};
    static DIGEST: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let documents = [Chinese, English, French]
            .map(|language| language.usage_policy().replace("\r\n", "\n"));
        sha256(documents.join("\0").as_bytes())
    });
    &DIGEST
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub interface_language: InterfaceLanguage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch_language: Option<String>,
    pub performance: Performance,
    pub security: SecurityLevel,
    pub output_directory: Option<PathBuf>,
    pub ipfs_gateway: Option<String>,
    pub eset_scan: bool,
    pub defender_scan: bool,
    pub reduced_motion: bool,
    pub dark_theme: bool,
    pub route_history: bool,
    pub auto_site_support: bool,
    pub nvidia_vsr: NvidiaSettings,
}

#[derive(Deserialize, Serialize)]
struct Consent {
    version: String,
    sha256: String,
    accepted_at: u64,
}

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
    pub(crate) tool_pins: crate::media_support::ToolPins,
}

impl Store {
    pub fn portable() -> Result<Self> {
        let executable = std::env::current_exe()?;
        let parent = executable
            .parent()
            .context("missing executable directory")?;
        Self::open(parent.join("UFD Files"))
    }

    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        fs::create_dir_all(root.as_ref()).context("creating UFD Files")?;
        ensure_directory(root.as_ref())?;
        let root = fs::canonicalize(root.as_ref()).context("resolving UFD Files")?;
        for name in [
            "tasks",
            "staging",
            "quarantine",
            "cache",
            "logs",
            "components",
            "plugins",
            "trust",
        ] {
            let directory = root.join(name);
            create_directory(&directory)?;
            if matches!(name, "tasks" | "staging" | "quarantine") {
                crate::security::restrict_directory(&directory)?;
            }
        }
        Ok(Self {
            root,
            tool_pins: Default::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn settings(&self) -> Result<Settings> {
        let path = self.root.join("settings.toml");
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Settings::default());
            }
            Err(error) => return Err(error.into()),
            Ok(_) => (),
        }
        let contents = String::from_utf8(read_bounded(&path, METADATA_LIMIT)?)?;
        ensure!(!contents.trim().is_empty(), "设置文件为空，请检查设置");
        Ok(toml::from_str(&contents)?)
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        let _lock = self.settings_lock(true)?;
        self.write_settings(settings)
    }

    /// Serialize read-modify-write across desktop sessions and the CLI.
    pub fn update_settings(
        &self,
        change: impl FnOnce(&mut Settings) -> Result<()>,
    ) -> Result<Settings> {
        let _lock = self.settings_lock(true)?;
        let mut settings = self.settings()?;
        change(&mut settings)?;
        self.write_settings(&settings)?;
        Ok(settings)
    }

    fn write_settings(&self, settings: &Settings) -> Result<()> {
        atomic_write(
            &self.root.join("settings.toml"),
            toml::to_string_pretty(settings)?.as_bytes(),
        )
    }

    // Short, synchronous critical sections only. Never hold across a transfer,
    // scanner run, hash or asynchronous await. Independent releases may overlap.
    fn settings_lock(&self, exclusive: bool) -> Result<File> {
        use std::time::{Duration, Instant};

        let path = self.root.join("tasks/settings.lock");
        if path.try_exists()? {
            ensure_regular_file(&path)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        // A competing atomic write can spend hundreds of milliseconds in
        // sync_all or rename retries. Bound the total wait separately from
        // the polling interval so a stalled peer cannot block us forever.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut delay = Duration::from_millis(1);
        loop {
            let lock = if exclusive {
                file.try_lock()
            } else {
                file.try_lock_shared()
            };
            match lock {
                Ok(()) => return Ok(file),
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(
                        delay.min(deadline.saturating_duration_since(Instant::now())),
                    );
                    delay = (delay * 2).min(Duration::from_millis(32));
                }
                Err(error) => return Err(error).context("设置正在更新，请重试"),
            }
        }
    }

    pub(crate) fn release_lock(&self, policy: crate::ScanPolicy) -> Result<File> {
        let lock = self.settings_lock(false)?;
        crate::security::check_policy(self, policy)?;
        Ok(lock)
    }

    pub fn accepted(&self) -> bool {
        read_json::<Consent>(&self.root.join("consent.json")).is_ok_and(|value| {
            value.version == POLICY_VERSION
                && value.sha256 == policy_digest()
                && value.accepted_at > 0
        })
    }

    pub fn accept(&self, version: &str) -> Result<()> {
        ensure!(
            version == POLICY_VERSION,
            "the current usage policy is version {POLICY_VERSION}"
        );
        write_json(
            &self.root.join("consent.json"),
            &Consent {
                version: version.to_owned(),
                sha256: policy_digest().to_owned(),
                accepted_at: unix_time(),
            },
        )
    }

    pub fn require_consent(&self) -> Result<()> {
        ensure!(
            self.accepted(),
            "read and accept usage policy v{POLICY_VERSION} before starting tasks. Run 'policy show --summary' for key points or 'policy show' for the full terms."
        );
        Ok(())
    }

    pub fn output_directory(&self) -> Result<PathBuf> {
        Ok(self
            .settings()?
            .output_directory
            .map(|path| self.expand_path(&path))
            .unwrap_or_else(|| self.root.join("Downloads")))
    }

    /// A basket category is exactly one real subdirectory of the selected output.
    /// Use the normal portable directory checks, including Windows reparse points.
    pub fn collection_destination(&self, file: &Path, name: &str) -> Result<PathBuf> {
        validate_destination(file)?;
        let base = self.output_directory()?;
        ensure!(file.parent() == Some(base.as_path()), "下载目录已更改");
        ensure!(
            name == safe_filename(name) && name.chars().count() <= 64,
            "分类名含有无效字符或过长"
        );
        let folder = base.join(name);
        match fs::symlink_metadata(&folder) {
            Ok(_) => ensure_directory(&folder).context("分类目录指向了别处")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        Ok(folder.join(file.file_name().context("invalid output name")?))
    }

    pub fn expand_path(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_owned()
        } else {
            self.root.join(path)
        }
    }

    pub(crate) fn portable_path(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.root).unwrap_or(path).to_owned()
    }

    pub(crate) fn job_dir(&self, id: &str) -> Result<PathBuf> {
        validate_id(id)?;
        let dir = self.root.join("staging").join(id);
        create_directory(&dir)?;
        Ok(dir)
    }

    pub(crate) fn task_lock(&self, id: &str) -> Result<File> {
        validate_id(id)?;
        let path = self.root.join("tasks").join(format!("{id}.lock"));
        if path.exists() {
            ensure_regular_file(&path)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.try_lock().context("this task is already in use")?;
        Ok(file)
    }

    pub(crate) fn save_job(&self, record: &JobRecord) -> Result<()> {
        validate_id(&record.id)?;
        write_json(
            &self.root.join("tasks").join(format!("{}.json", record.id)),
            record,
        )
    }

    pub fn job(&self, id: &str) -> Result<JobRecord> {
        self.existing_job(id)?.context("task record does not exist")
    }

    fn desktop_hidden_path(&self, id: &str) -> Result<PathBuf> {
        validate_id(id)?;
        Ok(self.root.join("tasks").join(format!("{id}.desktop-hidden")))
    }

    pub fn desktop_job_hidden(&self, id: &str) -> Result<bool> {
        match fs::symlink_metadata(self.desktop_hidden_path(id)?) {
            Ok(info) => Ok(info.is_file()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub fn set_desktop_job_hidden(&self, id: &str, hidden: bool) -> Result<()> {
        let _lock = self.task_lock(id)?;
        let path = self.desktop_hidden_path(id)?;
        if hidden {
            return atomic_write(&path, b"");
        }
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn existing_job(&self, id: &str) -> Result<Option<JobRecord>> {
        validate_id(id)?;
        let path = self.root.join("tasks").join(format!("{id}.json"));
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let job: JobRecord = read_json(&path)?;
                ensure!(
                    job.id.eq_ignore_ascii_case(id),
                    "task record ID differs from its filename"
                );
                Ok(Some(job))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn jobs(&self) -> Result<Vec<JobRecord>> {
        let (jobs, warnings) = self.jobs_with_warnings()?;
        ensure!(warnings.is_empty(), "{}", warnings.join("\n"));
        Ok(jobs)
    }

    /// Lists usable jobs even when a saved record is damaged. Warnings retain the filenames.
    pub fn jobs_with_warnings(&self) -> Result<(Vec<JobRecord>, Vec<String>)> {
        let mut jobs = Vec::new();
        let mut warnings = Vec::new();
        for entry in fs::read_dir(self.root.join("tasks"))? {
            let entry = entry?;
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let record = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .context("invalid task filename")
                    .and_then(|id| self.existing_job(id));
                match record {
                    Ok(Some(job)) => jobs.push(job),
                    Ok(None) => (),
                    Err(error) => warnings.push(format!(
                        "{}: {error:#}",
                        entry.file_name().to_string_lossy()
                    )),
                }
            }
        }
        jobs.sort_by_key(|job| std::cmp::Reverse(job.updated_at));
        Ok((jobs, warnings))
    }

    pub fn cache_bytes(&self) -> Result<u64> {
        let mut size = 0_u64;
        for entry in fs::read_dir(self.root.join("cache"))? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                size = size.saturating_add(entry.metadata()?.len());
            }
        }
        Ok(size)
    }

    pub fn clear_cache(&self) -> Result<u64> {
        let cache = self.root.join("cache");
        ensure_directory(&cache)?;
        let mut bytes = 0_u64;
        for entry in fs::read_dir(cache)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                bytes = bytes.saturating_add(entry.metadata()?.len());
                fs::remove_file(entry.path())?;
            }
        }
        Ok(bytes)
    }

    pub(crate) fn log(&self, event: &impl Serialize) -> Result<()> {
        let directory = self.root.join("logs");
        ensure_directory(&directory)?;
        let lock = directory.join("writer.lock");
        if lock.exists() {
            ensure_regular_file(&lock)?;
        }
        let writer = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(lock)?;
        if writer.try_lock().is_err() {
            return Ok(());
        }
        let path = directory.join("tasks.jsonl");
        if path.exists() {
            ensure_regular_file(&path)?;
            if fs::metadata(&path)?.len() > 1024 * 1024 {
                let previous = directory.join("tasks.previous.jsonl");
                if previous.exists() {
                    ensure_regular_file(&previous)?;
                    fs::remove_file(&previous)?;
                }
                fs::rename(&path, previous)?;
            }
        }
        let mut newline = serde_json::to_vec(event)?;
        newline.push(b'\n');
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)?
            .write_all(&newline)?;
        Ok(())
    }
}

pub(crate) fn create_directory(path: &Path) -> Result<()> {
    if !path.exists() {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        if let Err(error) = builder.create(path)
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error).with_context(|| format!("creating {}", path.display()));
        }
    }
    ensure_directory(path)
}

pub(crate) fn ensure_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && !is_link(&metadata),
        "unsafe directory: {}",
        path.display()
    );
    Ok(())
}

pub(crate) fn ensure_regular_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !is_link(&metadata),
        "unsafe file: {}",
        path.display()
    );
    Ok(())
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

pub(crate) fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    ensure_regular_file(path)?;
    let mut data = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= limit,
        "{} exceeds the size limit",
        path.display()
    );
    Ok(data)
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("missing file directory")?;
    ensure_directory(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    let mut delay = 10;
    loop {
        match temp.persist(path) {
            Ok(_) => break,
            Err(error)
                if cfg!(windows)
                    && delay <= 160
                    && matches!(error.error.raw_os_error(), Some(5 | 32 | 33)) =>
            {
                // Readers and scanners can briefly hold the old file without delete sharing.
                temp = error.file;
                std::thread::sleep(std::time::Duration::from_millis(delay));
                delay *= 2;
            }
            Err(error) => return Err(error).with_context(|| format!("saving {}", path.display())),
        }
    }
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(&read_bounded(
        path,
        METADATA_LIMIT,
    )?)?)
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    atomic_write(path, &metadata_json(value)?)
}

pub(crate) fn metadata_json(value: &impl Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(value)?;
    ensure!(
        bytes.len() as u64 <= METADATA_LIMIT,
        "metadata exceeds its read limit"
    );
    Ok(bytes)
}

pub(crate) fn validate_id(id: &str) -> Result<()> {
    ensure!(
        id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid task id"
    );
    Ok(())
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) async fn hash_span(
    file: &mut tokio::fs::File,
    start: u64,
    mut remaining: u64,
    cancel: &CancellationToken,
) -> Result<String> {
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        operation(cancel, file.read_exact(&mut buffer[..count])).await??;
        hasher.update(&buffer[..count]);
        remaining -= count as u64;
    }
    Ok(hex::encode(hasher.finalize()))
}

pub(crate) async fn hash_file(path: &Path, cancel: &CancellationToken) -> Result<String> {
    ensure_regular_file(path)?;
    let mut file = tokio::fs::File::open(path).await?;
    let length = file.metadata().await?.len();
    let hash = if length == 0 {
        sha256(&[])
    } else {
        hash_span(&mut file, 0, length, cancel).await?
    };
    ensure!(
        file.metadata().await?.len() == length,
        "文件校验期间大小已变化"
    );
    Ok(hash)
}

pub(crate) fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn safe_filename(value: &str) -> String {
    let mut name: String = value
        .chars()
        .take(150)
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    name = name.trim_matches([' ', '.']).to_owned();
    if reserved_filename(&name) {
        name.insert(0, '_');
    }
    if name.is_empty() {
        "download".to_owned()
    } else {
        name
    }
}

pub(crate) fn reserved_filename(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ((stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(
            stem.get(3..),
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        ))
}

pub(crate) fn validate_destination(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute(),
        "download destination must resolve to an absolute path"
    );
    ensure!(
        !path
            .components()
            .any(|component| component == Component::ParentDir),
        "parent traversal in destination"
    );
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .context("invalid output name")?;
    ensure!(safe_filename(name) == name, "invalid output name: {name}");
    Ok(())
}

#[cfg(test)]
#[test]
fn basket_category_stays_under_output() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path())?;
    let output = store.output_directory()?;
    let target = output.join("file.mp4");
    for invalid in [
        "",
        "..",
        " .",
        "a/b",
        r"a\b",
        "COM1.txt",
        "name:stream",
        "file.",
    ] {
        assert!(store.collection_destination(&target, invalid).is_err());
    }
    assert_eq!(
        store.collection_destination(&target, "演讲")?,
        output.join("演讲/file.mp4")
    );
    assert!(
        store
            .collection_destination(&dir.path().join("file.mp4"), "cat")
            .is_err()
    );
    fs::create_dir_all(&output)?;
    fs::write(output.join("blocked"), b"")?;
    assert!(store.collection_destination(&target, "blocked").is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&output, output.join("loop"))?;
        assert!(store.collection_destination(&target, "loop").is_err());
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn settings_writer_waits_for_slow_commit_and_merges_changes() -> Result<()> {
    use std::{sync::mpsc, thread, time::Duration};
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path())?;
    let other = Store::open(dir.path())?;
    let (tx, rx) = mpsc::sync_channel(0);
    thread::scope(|scope| -> Result<()> {
        let writer = scope.spawn(move || {
            other.update_settings(|s| {
                s.security = SecurityLevel::Enhanced;
                tx.send(())?;
                // Simulate a slow durable write while the exclusive lock is held.
                thread::sleep(Duration::from_millis(350));
                Ok(())
            })
        });
        rx.recv()?;
        store.update_settings(|s| {
            s.performance = Performance::Lite;
            Ok(())
        })?;
        writer.join().unwrap()?;
        Ok(())
    })?;
    let saved = store.settings()?;
    assert_eq!(saved.security, SecurityLevel::Enhanced);
    assert_eq!(saved.performance, Performance::Lite);
    Ok(())
}

#[cfg(test)]
#[test]
fn settings_writes_are_atomic_with_respect_to_each_other_and_delivery() -> Result<()> {
    use crate::ScanPolicy;
    use std::{sync::mpsc, thread, time::Duration};
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path())?;
    let other = Store::open(dir.path())?;
    let first = store.release_lock(ScanPolicy::default())?;
    let second = other.release_lock(ScanPolicy::default())?;
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| -> Result<()> {
        let writer = scope.spawn(|| {
            other.update_settings(|s| {
                tx.send(())?;
                s.security = SecurityLevel::Enhanced;
                Ok(())
            })
        });
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(10)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        drop(first);
        drop(second);
        rx.recv_timeout(Duration::from_secs(2))?;
        writer.join().unwrap()?;
        Ok(())
    })?;
    assert!(store.release_lock(ScanPolicy::default()).is_err());
    let settings = store.update_settings(|s| {
        s.reduced_motion = true;
        Ok(())
    })?;
    assert_eq!(settings.security, SecurityLevel::Enhanced);
    assert!(other.settings()?.reduced_motion);
    assert!(
        store
            .update_settings(|s| {
                s.security = SecurityLevel::Standard;
                anyhow::bail!("cancelled edit")
            })
            .is_err()
    );
    assert_eq!(other.settings()?.security, SecurityLevel::Enhanced);
    fs::write(dir.path().join("settings.toml"), b"")?;
    assert!(store.settings().is_err());
    assert!(other.release_lock(ScanPolicy::default()).is_err());
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn atomic_write_survives_a_reader_without_delete_sharing() -> Result<()> {
    use std::{os::windows::fs::OpenOptionsExt, sync::mpsc, thread, time::Duration};
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("checkpoint.json");
    atomic_write(&path, b"old checkpoint")?;
    let reader = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&path)?;
    let (done, wait) = mpsc::channel();
    thread::scope(|scope| -> Result<()> {
        scope.spawn(|| done.send(atomic_write(&path, b"new checkpoint")));
        let early = wait.recv_timeout(Duration::from_millis(75));
        drop(reader);
        ensure!(
            matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
            "writer completed while another handle held the checkpoint: {early:?}"
        );
        wait.recv_timeout(Duration::from_secs(2))??;
        Ok(())
    })?;
    assert_eq!(fs::read(path)?, b"new checkpoint");
    Ok(())
}
