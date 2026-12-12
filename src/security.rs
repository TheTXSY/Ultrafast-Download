#[cfg(any(windows, test))]
use crate::storage::ensure_regular_file;
use crate::{SecurityLevel, cancel::operation};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs::File, io::Read, path::Path, process::Stdio};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

mod archive;
use archive::inspect_zip;
#[cfg(test)]
use archive::{ENTRIES_LIMIT, zip_directory_entries};
mod guard;
mod scanners;
mod worker;
pub(crate) use guard::InputGuard;
use scanners::{Scan, scan_defender, scan_eset};
pub use scanners::{ScannerSupport, scanner_support};
pub(crate) use worker::Inspector;

// Shared across all engines in this process, including media and preview jobs.
const WORKER_SLOTS: usize = 2;
const DEEP_SLOTS: usize = 1;
const PREFIX_BYTES: usize = 8192;
const AMSI_BUFFER_LIMIT: u64 = 32 * 1024 * 1024;
static INSPECTIONS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(WORKER_SLOTS);
static DEEP_SCAN: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(DEEP_SLOTS);

/// Configuration only. This operation performs no test scan and starts no worker.
pub fn inspection_limits() -> serde_json::Value {
    serde_json::json!({
        "appcontainer_required": cfg!(windows),
        "worker_slots": WORKER_SLOTS,
        "deep_scan_slots": DEEP_SLOTS,
        "external_scan_slots": DEEP_SLOTS,
        "inline_enhanced_max_bytes": PREFIX_BYTES,
        "amsi_max_bytes": cfg!(windows).then_some(AMSI_BUFFER_LIMIT),
        "worker_timeout_seconds": worker::TIMEOUT_SECONDS,
        "worker_commit_bytes": cfg!(windows).then_some(worker::COMMIT_LIMIT),
        "file_prefix_bytes":PREFIX_BYTES,
        "zip_max_entries":archive::ENTRIES_LIMIT, "zip_sample_limit":archive::PROBES,
        "zip_probe_input_bytes":archive::PROBE_INPUT, "zip_probe_output_bytes":archive::PROBE_OUTPUT,
    })
}

fn requires_serial_slot(policy: crate::ScanPolicy, size: u64) -> bool {
    // When the entire input already fits in the header, the local check
    // needs no additional file buffer. Never overlap external scanners.
    policy.eset_scan
        || policy.defender_scan
        || (policy.security == SecurityLevel::Enhanced && size > PREFIX_BYTES as u64)
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Risk {
    issues: Vec<String>,
    archive: crate::ArchiveInspection,
    // A valid download (e.g. an installer) can still be an invalid decoder input.
    not_media: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Purpose {
    File,
    Media,
}

#[derive(Debug)]
pub(crate) enum Verdict {
    Release(String),
    Awaiting(String),
    Quarantine(String),
}

pub(crate) struct Inspection {
    pub verdict: Verdict,
    pub guard: InputGuard,
    pub archive: Option<crate::ArchiveInspection>,
}

pub(crate) fn check_policy(store: &crate::Store, policy: crate::ScanPolicy) -> Result<()> {
    let settings = store.settings()?;
    let current = crate::ScanPolicy::for_level(settings.security, &settings);
    ensure!(
        policy.covers(current)
            && current.eset_scan == policy.eset_scan
            && current.defender_scan == policy.defender_scan,
        "安全设置已变化，请重新检查"
    );
    Ok(())
}

pub(crate) async fn evaluate(
    store: &crate::Store,
    guard: InputGuard,
    filename: &str,
    policy: crate::ScanPolicy,
    worker: Option<&Inspector>,
    cancel: &CancellationToken,
    purpose: Purpose,
) -> Result<Inspection> {
    let thorough = policy.security == SecurityLevel::Enhanced;
    let deep = if requires_serial_slot(policy, guard.length()) {
        Some(operation(cancel, DEEP_SCAN.acquire()).await??)
    } else {
        None
    };
    let permit = operation(cancel, INSPECTIONS.acquire()).await??;
    guard.check()?;
    let file = guard.path();
    let (mut risk, _deep) = if let Some(executable) = worker {
        worker::run(
            executable,
            &guard,
            filename,
            thorough,
            cancel,
            (permit, deep),
        )
        .await?
    } else {
        let file = file.to_owned();
        let filename = filename.to_owned();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            inspect(&file, &filename, thorough).map(|risk| (risk, deep))
        })
        .await??
    };

    guard.check()?;
    let archive =
        (risk.archive.limited || risk.archive.zip_entries.is_some()).then_some(risk.archive);
    let inspected = |verdict, guard| Inspection {
        verdict,
        guard,
        archive,
    };
    if purpose == Purpose::Media && risk.not_media && risk.issues.is_empty() {
        risk.issues.push("文件内容不适用于媒体解码".into());
    }
    if let Err(error) = check_policy(store, policy) {
        // A settings change must never turn a known quarantine into a retry.
        if !risk.issues.is_empty() {
            return Ok(inspected(
                Verdict::Quarantine(risk.issues.join("；")),
                guard,
            ));
        }
        return Err(error);
    }
    if risk.issues.is_empty() && !thorough && !policy.eset_scan && !policy.defender_scan {
        return Ok(inspected(
            Verdict::Release(
                if risk.archive.limited {
                    "基础检查已完成，压缩包内容未能完整检查"
                } else {
                    "基础文件检查已完成"
                }
                .into(),
            ),
            guard,
        ));
    }
    let partial = risk.archive.limited && !thorough;
    risk.archive.limited &= thorough;
    let mut reports = Vec::with_capacity(2);
    if policy.eset_scan {
        reports.push(("ESET", scan_eset(file, cancel).await));
    }
    if policy.defender_scan {
        let result = match check_policy(store, policy) {
            Ok(()) => scan_defender(file, cancel).await,
            Err(error) => Err(error),
        };
        reports.push(("Microsoft Defender", result));
    }
    let mut verdict = scan_verdict(risk, reports)?;
    if matches!(verdict, Verdict::Release(_)) {
        guard.check()?;
        check_policy(store, policy)?;
    }
    if partial && let Verdict::Release(message) = &mut verdict {
        message.push_str("；压缩包内容未能完整检查");
    }
    Ok(inspected(verdict, guard))
}

fn scan_verdict(risk: Risk, reports: Vec<(&str, Result<Scan>)>) -> Result<Verdict> {
    let mut issues = risk.issues;
    let mut pending = Vec::new();
    let mut clean = Vec::new();
    let mut interrupted = None;
    if reports.is_empty() {
        #[cfg(windows)]
        pending.push("尚未启用文件扫描器。可在设置中选择本机扫描器，再点「重新检查」。".into());
        #[cfg(not(windows))]
        pending.push("此平台暂未接入文件扫描器。加强安全会保留文件，无法完成交付。".into());
    }
    for (name, report) in reports {
        match report {
            Ok(Scan::NoDetection) => clean.push(name),
            Ok(Scan::Detection) => issues.push(format!("{name} 检出威胁")),
            Ok(Scan::Unavailable(why)) => pending.push(why),
            Err(e) => interrupted = Some(e),
        }
    }
    if !issues.is_empty() {
        return Ok(Verdict::Quarantine(issues.join("；")));
    }
    if let Some(e) = interrupted {
        return Err(e);
    }
    if risk.archive.limited {
        pending.push("压缩包内容未能完整检查".into());
    }
    if !pending.is_empty() {
        return Ok(Verdict::Awaiting(pending.join("；")));
    }
    Ok(Verdict::Release(format!(
        "{} 已完成文件扫描，未报告威胁",
        clean.join("、")
    )))
}

/// Dispatch before initializing the GUI or CLI when starting the file inspection worker.
pub fn launch_inspection_worker() -> Option<Result<()>> {
    let mut arguments = std::env::args_os().skip(1);
    let entry = arguments.next()?;
    #[cfg(windows)]
    if entry == worker::ISOLATED {
        return Some(worker::inspect_handle(arguments));
    }
    #[cfg(unix)]
    if entry == worker::PINNED {
        use std::os::fd::AsFd;
        return Some((|| {
            let name = arguments.next().context("missing inspection filename")?;
            let mode = arguments.next().context("missing inspection mode")?;
            ensure!((mode == "standard" || mode == "enhanced") && arguments.next().is_none());
            let input = File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
            let guard = InputGuard::from_file(Path::new(&name), input)?;
            let risk = inspect_open(guard, &name.to_string_lossy(), mode == "enhanced", true)?;
            serde_json::to_writer(std::io::stdout().lock(), &risk)?;
            Ok(())
        })());
    }
    let gated = match entry.to_str()? {
        "--ufd-inspect-file" => false,
        worker::GATED => true,
        _ => return None,
    };
    Some((|| {
        if gated {
            let mut byte = [0];
            std::io::stdin().read_exact(&mut byte)?;
            ensure!(byte == [1], "invalid worker start");
        }
        let path = arguments.next().context("missing inspection path")?;
        let name = arguments.next().context("missing inspection filename")?;
        let mode = arguments.next().context("missing inspection mode")?;
        ensure!(
            mode == "standard" || mode == "enhanced",
            "invalid inspection mode"
        );
        ensure!(arguments.next().is_none(), "unexpected inspection argument");
        let result = inspect_file(
            Path::new(&path),
            &name.to_string_lossy(),
            mode == "enhanced",
            true,
        )?;
        println!("{}", serde_json::to_string(&result)?);
        Ok(())
    })())
}

fn zip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

fn shortcut_kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"L\0\0\0\x01\x14\x02\0\0\0\0\0\xc0\0\0\0\0\0\0\x46") {
        return Some("lnk");
    }
    let text = bytes
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(bytes)
        .trim_ascii_start();
    let line = text
        .split(|b| *b == b'\n' || *b == b'\r')
        .next()?
        .trim_ascii_end();
    if line.eq_ignore_ascii_case(b"[InternetShortcut]") {
        Some("url")
    } else if line == b"[Desktop Entry]" {
        Some("desktop")
    } else {
        None
    }
}

fn executable_header(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x7fELF") || bytes.starts_with(b"\0asm") || infer::app::is_mach(bytes)
}

fn disguised_payload(bytes: &[u8]) -> bool {
    // Avoid classifying plain text that starts with the letters MZ as a PE.
    (bytes.starts_with(b"MZ") && bytes.contains(&0))
        || executable_header(bytes)
        || shortcut_kind(bytes).is_some()
}

fn inspect(path: &Path, filename: &str, thorough: bool) -> Result<Risk> {
    inspect_file(path, filename, thorough, false)
}

fn inspect_file(path: &Path, filename: &str, thorough: bool, worker: bool) -> Result<Risk> {
    inspect_open(InputGuard::open(path)?, filename, thorough, worker)
}

fn inspect_open(guard: InputGuard, filename: &str, thorough: bool, worker: bool) -> Result<Risk> {
    let mut file = guard.reader()?;
    let mut header = [0; PREFIX_BYTES];
    let size = guard.length();
    let len = size.min(header.len() as u64) as usize;
    file.read_exact(&mut header[..len])?;
    let prefix = &header[..len];
    let mut result = Risk::default();
    let extension = Path::new(filename)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let final_is_executable = matches!(
        extension.as_str(),
        "exe"
            | "dll"
            | "scr"
            | "com"
            | "msi"
            | "cpl"
            | "sys"
            | "elf"
            | "bin"
            | "appimage"
            | "mach"
            | "dylib"
            | "so"
    );
    let inferred = infer::get(prefix);
    let executable_magic = prefix.starts_with(b"MZ") || executable_header(prefix);
    let shortcut = shortcut_kind(prefix);
    result.not_media = executable_magic
        || shortcut.is_some()
        || zip_magic(prefix)
        || inferred.is_some_and(|k| archive_extension(k.extension()));
    if shortcut.is_some_and(|kind| extension != kind) {
        result.issues.push("快捷方式内容与文件扩展名不符".into());
    }
    if executable_magic
        && !final_is_executable
        && !(extension == "wasm" && prefix.starts_with(b"\0asm"))
    {
        result
            .issues
            .push("executable contents disguised as another file type".to_owned());
    }
    if suspicious_double_extension(filename) {
        result
            .issues
            .push("文件使用文档或媒体后缀掩饰可执行类型".into());
    }
    if directional_name(filename) {
        result
            .issues
            .push("filename contains directional override characters".to_owned());
    }
    if let Some(kind) = inferred
        && expected_family(&extension).is_some_and(|family| incompatible(family, kind.mime_type()))
    {
        result.issues.push(format!(
            "file extension differs from detected {}",
            kind.mime_type()
        ));
    }
    if zip_magic(prefix) {
        inspect_zip(file, &mut result)?;
    } else if inferred.is_some_and(|k| archive_extension(k.extension()))
        || archive_extension(&extension)
    {
        result.archive.limited = true;
    }
    #[cfg(windows)]
    if prefix.starts_with(b"MZ") && final_is_executable && invalid_signature(&guard) {
        result
            .issues
            .push("Windows reported a damaged Authenticode signature".to_owned());
    }
    #[cfg(windows)]
    if (thorough || !result.issues.is_empty())
        && size <= AMSI_BUFFER_LIMIT
        && amsi_detection(
            guard,
            filename,
            (size == len as u64).then_some(prefix),
            worker,
        )
    {
        result
            .issues
            .push("the Windows antimalware provider reported a threat or policy block".to_owned());
    }
    #[cfg(not(windows))]
    let _ = (thorough, worker);
    Ok(result)
}

#[cfg(test)]
fn amsi_buffer(path: &Path) -> Result<Vec<u8>> {
    ensure_regular_file(path)?;
    read_amsi_buffer(File::open(path)?)
}

#[cfg(any(windows, test))]
fn read_amsi_buffer(mut file: File) -> Result<Vec<u8>> {
    let len = file.metadata()?.len();
    ensure!(len <= AMSI_BUFFER_LIMIT, "above AMSI buffer limit");
    let mut data = vec![0; len as usize];
    file.read_exact(&mut data)?;
    ensure!(file.read(&mut [0])? == 0, "file grew during inspection");
    Ok(data)
}

#[cfg(windows)]
fn amsi_detection(
    guard: InputGuard,
    filename: &str,
    complete_prefix: Option<&[u8]>,
    worker: bool,
) -> bool {
    use windows_sys::Win32::System::Antimalware::{
        AMSI_RESULT_BLOCKED_BY_ADMIN_END, AMSI_RESULT_BLOCKED_BY_ADMIN_START, AMSI_RESULT_DETECTED,
        AmsiInitialize, AmsiScanBuffer, AmsiUninitialize,
    };
    // Keep the SDK's in-process path buffered. An I/O fault on a mapped page
    // must be confined to a disposable child, whose failure blocks delivery.
    let mapped = if worker && complete_prefix.is_none() {
        guard.amsi_view().ok()
    } else {
        None
    };
    let owned;
    let (bytes, len) = if let Some(prefix) = complete_prefix {
        (prefix.as_ptr(), prefix.len())
    } else if let Some(view) = &mapped {
        (view.as_ptr(), view.len())
    } else {
        let Ok(buffer) = guard.reader().and_then(read_amsi_buffer) else {
            return false;
        };
        owned = buffer;
        (owned.as_ptr(), owned.len())
    };
    if len == 0 {
        return false;
    }
    let app: Vec<u16> = "Ultrafast Download\0".encode_utf16().collect();
    let name: Vec<u16> = filename.encode_utf16().chain([0]).collect();
    let mut context = std::ptr::null_mut();
    if unsafe { AmsiInitialize(app.as_ptr(), &mut context) } != 0 || context.is_null() {
        return false;
    }
    let mut result = 0;
    // SAFETY: the complete prefix, read-only view (with its pin), or owned
    // fallback stays live for this synchronous call. All lengths are <= 32 MiB.
    let code = unsafe {
        AmsiScanBuffer(
            context,
            bytes.cast(),
            len as u32,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut result,
        )
    };
    unsafe { AmsiUninitialize(context) };
    code == 0
        && (result >= AMSI_RESULT_DETECTED
            || (AMSI_RESULT_BLOCKED_BY_ADMIN_START..=AMSI_RESULT_BLOCKED_BY_ADMIN_END)
                .contains(&result))
}

fn archive_extension(ext: &str) -> bool {
    matches!(
        ext,
        "7z" | "rar"
            | "gz"
            | "xz"
            | "bz2"
            | "zst"
            | "tar"
            | "tgz"
            | "iso"
            | "zip"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "epub"
            | "jar"
            | "apk"
    )
}

fn directional_name(s: &str) -> bool {
    s.contains([
        '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
        '\u{2068}', '\u{2069}',
    ])
}

fn suspicious_double_extension(filename: &str) -> bool {
    let compact;
    let filename =
        if filename.contains(['\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{feff}']) {
            compact = filename.replace(
                ['\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{feff}'],
                "",
            );
            &compact
        } else {
            filename
        };
    let Some((stem, final_ext)) = filename.rsplit_once('.') else {
        return false;
    };
    let Some((_, apparent)) = stem.rsplit_once('.') else {
        return false;
    };
    let apparent = apparent.trim();
    // Auto-numbered downloads may already have a " (2)" suffix.
    let apparent = apparent
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once('('))
        .filter(|(_, number)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .map_or(apparent, |(ext, _)| ext);
    matches!(
        apparent.trim().to_ascii_lowercase().as_str(),
        "pdf"
            | "doc"
            | "docx"
            | "ppt"
            | "pptx"
            | "xls"
            | "xlsx"
            | "txt"
            | "jpg"
            | "jpeg"
            | "png"
            | "mp3"
            | "mp4"
            | "wav"
            | "zip"
            | "gif"
            | "webp"
            | "svg"
            | "mkv"
            | "avi"
            | "mov"
            | "flac"
            | "m4a"
            | "csv"
            | "rtf"
            | "7z"
            | "rar"
            | "webm"
    ) && matches!(
        final_ext.trim().to_ascii_lowercase().as_str(),
        "exe"
            | "scr"
            | "com"
            | "cpl"
            | "msi"
            | "lnk"
            | "url"
            | "bat"
            | "cmd"
            | "ps1"
            | "vbs"
            | "js"
            | "hta"
            | "jse"
            | "vbe"
            | "wsf"
            | "wsh"
            | "reg"
            | "pif"
            | "chm"
            | "msix"
            | "application"
            | "scf"
            | "command"
            | "desktop"
            | "app"
    )
}

fn expected_family(extension: &str) -> Option<&'static str> {
    match extension {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "avif" => Some("image/"),
        "mp3" | "wav" | "flac" => Some("audio/"),
        "mp4" | "mkv" | "webm" | "mov" | "avi" => Some("video/"),
        "pdf" => Some("application/pdf"),
        _ => None,
    }
}

fn incompatible(expected: &str, actual: &str) -> bool {
    !(actual.starts_with(expected) || (expected == "video/" && actual == "application/mp4"))
}

pub(crate) fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
}

#[cfg(windows)]
fn invalid_signature(guard: &InputGuard) -> bool {
    use std::os::windows::io::AsRawHandle;
    let path = guard.path();
    let Ok(input) = guard.reader() else {
        return false;
    };
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{INVALID_HANDLE_VALUE, TRUST_E_BAD_DIGEST},
        Security::WinTrust::{
            WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
            WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_UI_NONE, WinVerifyTrust,
        },
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        hFile: input.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // Only a bad digest is a damaged signature. An unsigned file has a different status.
    unsafe {
        WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast())
            == TRUST_E_BAD_DIGEST
    }
}

pub(crate) fn mark_download(path: &Path) -> Result<()> {
    #[cfg(windows)]
    enforce_zone(path, 3)?;
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

// Inherit restrictions, never a source URL or token, when creating a new copy.
pub(crate) fn mark_copy(source: &Path, destination: &Path) -> Result<()> {
    #[cfg(windows)]
    enforce_zone(destination, read_zone(source)?.unwrap_or(3))?;
    #[cfg(not(windows))]
    let _ = (source, destination);
    Ok(())
}

#[cfg(windows)]
fn zone_path(path: &Path) -> std::ffi::OsString {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    stream
}

#[cfg(windows)]
fn enforce_zone(path: &Path, minimum: u8) -> Result<()> {
    if read_zone(path)?.is_some_and(|zone| zone >= minimum) {
        return Ok(());
    }
    std::fs::write(
        zone_path(path),
        format!("[ZoneTransfer]\r\nZoneId={minimum}\r\n"),
    )
    .context("destination does not preserve Mark of the Web")?;
    ensure!(read_zone(path)? == Some(minimum), "下载来源标记未能保留");
    Ok(())
}

#[cfg(windows)]
fn read_zone(path: &Path) -> Result<Option<u8>> {
    let stream = match File::open(zone_path(path)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("读取下载来源标记失败"),
    };
    const LIMIT: u64 = 16 * 1024;
    let mut data = Vec::new();
    stream.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "下载来源标记过长");
    let mut lines = data
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(&data)
        .split(|&b| b == b'\n')
        .map(<[u8]>::trim_ascii);
    if !lines
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case(b"[ZoneTransfer]"))
        || data.contains(&0)
    {
        return Ok(None);
    }
    let mut found = None;
    for line in lines {
        if line.starts_with(b"[") {
            return Ok(None);
        }
        if let Some(eq) = line.iter().position(|&b| b == b'=')
            && line[..eq].trim_ascii().eq_ignore_ascii_case(b"ZoneId")
        {
            found = match (found, line[eq + 1..].trim_ascii()) {
                (None, b"3") => Some(3),
                (None, b"4") => Some(4),
                _ => return Ok(None),
            };
        }
    }
    Ok(found)
}

pub(crate) fn restrict_directory(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::{
                Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
                DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SetFileSecurityW,
            },
        };
        let sddl: Vec<u16> = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;OW)\0"
            .encode_utf16()
            .collect();
        let mut descriptor = null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error()).context("creating staging ACL");
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let ok = unsafe {
            SetFileSecurityW(
                wide.as_ptr(),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor,
            )
        };
        let error = (ok == 0).then(std::io::Error::last_os_error);
        unsafe { LocalFree(descriptor) };
        if let Some(error) = error {
            return Err(error).context("protecting the UFD staging directory");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_tiny_checks_never_include_external_scans_or_larger_enhanced_inputs() {
        let mut policy = crate::ScanPolicy {
            security: SecurityLevel::Enhanced,
            ..Default::default()
        };
        assert!(!requires_serial_slot(policy, PREFIX_BYTES as u64));
        assert!(requires_serial_slot(policy, PREFIX_BYTES as u64 + 1));
        for level in [SecurityLevel::Standard, SecurityLevel::Enhanced] {
            policy.security = level;
            policy.defender_scan = true;
            policy.eset_scan = false;
            assert!(requires_serial_slot(policy, 1));
            policy.defender_scan = false;
            policy.eset_scan = true;
            assert!(requires_serial_slot(policy, 1));
        }
    }

    #[cfg(windows)]
    #[test]
    fn marks_keep_existing_restrictions_and_repair_inconsistent_values() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes.txt");
        let mark = dir.path().join("notes.txt:Zone.Identifier");
        std::fs::write(&path, b"notes")?;
        let strict = b"[ZoneTransfer]\r\nZoneId=4\r\nHostUrl=https://example.invalid/notes\r\n";
        std::fs::write(&mark, strict)?;
        InputGuard::open(&path)?.mark_download()?;
        assert_eq!(std::fs::read(&mark)?, strict);
        let copy = dir.path().join("copy.txt");
        std::fs::write(&copy, b"copy")?;
        mark_download(&copy)?;
        InputGuard::open(&copy)?.mark_from(Some(&InputGuard::open(&path)?))?;
        let copied_mark = dir.path().join("copy.txt:Zone.Identifier");
        assert_eq!(
            std::fs::read(&copied_mark)?,
            b"[ZoneTransfer]\r\nZoneId=4\r\n"
        );
        for weak in [
            "[ZoneTransfer]\r\nZoneId=1",
            "[ZoneTransfer]\r\nZoneId=3\r\nZoneId=0",
            "",
        ] {
            std::fs::write(&mark, weak)?;
            InputGuard::open(&path)?.mark_download()?;
            assert_eq!(std::fs::read(&mark)?, b"[ZoneTransfer]\r\nZoneId=3\r\n");
        }
        mark_copy(&path, &copy)?;
        assert_eq!(read_zone(&copy)?, Some(4));
        std::fs::write(&mark, vec![0; 16 * 1024 + 1])?;
        assert!(mark_copy(&path, &copy).is_err());
        assert_eq!(std::fs::read(&path)?, b"notes");
        Ok(())
    }

    #[test]
    fn binary_and_shortcut_headers_never_reach_media_decoders() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.part");
        for (name, marker) in [
            ("lecture.wasm", b"\0asm\x01\0\0\0".as_slice()),
            ("lecture.elf", b"\x7fELF"),
            ("lecture.dylib", b"\xcf\xfa\xed\xfe"),
            ("lecture.url", b"\xef\xbb\xbf[InternetShortcut]\r\n"),
            ("lecture.desktop", b"[Desktop Entry]\n"),
            (
                "lecture.lnk",
                b"L\0\0\0\x01\x14\x02\0\0\0\0\0\xc0\0\0\0\0\0\0\x46",
            ),
        ] {
            assert!(disguised_payload(marker), "{name}");
            std::fs::write(&path, marker)?;
            let matching = inspect(&path, name, false)?;
            assert!(matching.not_media && matching.issues.is_empty(), "{name}");
            let wrong = inspect(&path, "lecture.jpg", false)?;
            assert!(wrong.not_media && !wrong.issues.is_empty(), "{name}");
        }
        assert!(!disguised_payload(b"MZ is a pair of letters"));
        assert!(!disguised_payload(b"[Desktop Entry] in a sentence"));
        assert!(!suspicious_double_extension("library.min.js"));
        assert!(!suspicious_double_extension("lecture.v2.pdf"));
        Ok(())
    }

    #[test]
    fn bounded_amsi_buffer_and_names() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("data");
        std::fs::write(&file, b"abc")?;
        assert_eq!(amsi_buffer(&file)?, b"abc");
        File::create(&file)?.set_len(32 * 1024 * 1024 + 1)?;
        assert!(amsi_buffer(&file).is_err());
        for name in ["report.csv .WSF", "video.webm.desktop", "notes.rtf.command"] {
            assert!(suspicious_double_extension(name));
        }
        assert!(!suspicious_double_extension("report.csv.zip"));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn mapped_scanner_input_is_pinned_and_bounded() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mapped.wav");
        std::fs::write(&path, b"")?;
        assert!(InputGuard::open(&path)?.amsi_view().is_err());
        let expected = vec![0x31; PREFIX_BYTES + 1];
        std::fs::write(&path, &expected)?;
        let pin = InputGuard::open(&path)?;
        let view = pin.amsi_view()?;
        assert!(std::fs::write(&path, b"changed").is_err());
        assert_eq!(view.len(), expected.len());
        // SAFETY: a private fixture with a write-denying handle and a live view.
        assert_eq!(
            unsafe { std::slice::from_raw_parts(view.as_ptr(), view.len()) },
            expected
        );
        drop(view);
        drop(pin);
        File::create(&path)?.set_len(AMSI_BUFFER_LIMIT + 1)?;
        assert!(InputGuard::open(&path)?.amsi_view().is_err());
        Ok(())
    }

    #[test]
    fn zip_probes_and_directory_conflicts() -> Result<()> {
        use std::io::Write;
        let sample = |count, method, content: &[u8]| -> Result<Vec<u8>> {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for i in 0..count {
                writer.start_file(
                    format!("item{i}.txt"),
                    zip::write::SimpleFileOptions::default().compression_method(method),
                )?;
                writer.write_all(content)?;
            }
            Ok(writer.finish()?.into_inner())
        };
        let check = |data: &[u8]| -> Result<Risk> {
            let mut f = tempfile::tempfile()?;
            f.write_all(data)?;
            let mut risk = Risk::default();
            inspect_zip(f, &mut risk)?;
            Ok(risk)
        };
        for method in [
            zip::CompressionMethod::Stored,
            zip::CompressionMethod::Deflated,
        ] {
            let clean = sample(1, method, b"ordinary text")?;
            let normal = check(&clean)?;
            assert!(!normal.archive.limited && normal.issues.is_empty());
            for index in [30, 8, 14, 18, 22] {
                let mut altered = clean.clone();
                altered[index] ^= 1;
                assert!(!check(&altered)?.issues.is_empty());
            }
            assert!(
                !check(&sample(1, method, b"\x7fELF harmless marker")?)?
                    .issues
                    .is_empty()
            );
            assert!(
                check(&sample(1, method, b"PK\x03\x04 marker")?)?
                    .archive
                    .limited
            );
        }
        let method = zip::CompressionMethod::Stored;
        assert!(!check(&sample(128, method, b"hello")?)?.archive.limited);
        let limited = check(&sample(129, method, b"hello")?)?;
        assert!(limited.archive.limited && limited.issues.is_empty());
        let mut overlap = sample(2, method, b"hello")?;
        let second = overlap
            .windows(4)
            .rposition(|s| s == b"PK\x01\x02")
            .unwrap();
        overlap[second + 42..second + 46].fill(0);
        assert!(!check(&overlap)?.issues.is_empty());
        Ok(())
    }

    #[test]
    fn every_enabled_scanner_must_complete_and_detection_takes_priority() -> Result<()> {
        let report = |a, b| scan_verdict(Risk::default(), vec![("A", a), ("B", b)]);
        assert!(matches!(
            report(Ok(Scan::NoDetection), Ok(Scan::NoDetection))?,
            Verdict::Release(_)
        ));
        assert!(matches!(
            report(
                Ok(Scan::NoDetection),
                Ok(Scan::Unavailable("timeout".into()))
            )?,
            Verdict::Awaiting(_)
        ));
        assert!(matches!(
            report(Ok(Scan::Unavailable("offline".into())), Ok(Scan::Detection))?,
            Verdict::Quarantine(_)
        ));
        assert!(matches!(
            report(Ok(Scan::Detection), Err(anyhow::anyhow!("cancelled")))?,
            Verdict::Quarantine(_)
        ));
        assert!(report(Ok(Scan::NoDetection), Err(anyhow::anyhow!("cancelled"))).is_err());
        assert!(matches!(
            scan_verdict(
                Risk {
                    archive: crate::ArchiveInspection {
                        limited: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                vec![("A", Ok(Scan::NoDetection))]
            )?,
            Verdict::Awaiting(_)
        ));
        Ok(())
    }

    #[test]
    fn archive_and_file_names_share_disguise_checks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes.part");
        std::fs::write(&path, b"plain lecture notes")?;
        assert!(!inspect(&path, "notes.pdf.LNK", false)?.issues.is_empty());
        assert!(inspect(&path, "notes.v2.pdf", false)?.issues.is_empty());
        assert!(inspect(&path, "notes.zip", true)?.archive.limited);
        let mut zip = zip::ZipWriter::new(File::create(&path)?);
        zip.start_file(
            "course/notes.txt.cmd",
            zip::write::SimpleFileOptions::default(),
        )?;
        std::io::Write::write_all(&mut zip, b"ordinary classroom text")?;
        drop(zip.finish()?);
        assert!(!inspect(&path, "lesson.zip", false)?.issues.is_empty());
        let mut zip = zip::ZipWriter::new(File::create(&path)?);
        zip.start_file(
            "course/lectures.zst",
            zip::write::SimpleFileOptions::default(),
        )?;
        drop(zip.finish()?);
        assert!(inspect(&path, "lesson.zip", true)?.archive.limited);
        let mut zip = zip::ZipWriter::new(File::create(&path)?);
        zip.start_file(
            "course/notes\u{202e}.txt",
            zip::write::SimpleFileOptions::default(),
        )?;
        drop(zip.finish()?);
        assert!(!inspect(&path, "lesson.zip", false)?.issues.is_empty());
        Ok(())
    }

    #[test]
    fn zip_directory_budget_accepts_zip64_entries_and_rejects_oversized_indices() -> Result<()> {
        let file = tempfile::tempfile()?;
        let mut writer = zip::ZipWriter::new(file);
        writer.start_file(
            "track.txt",
            zip::write::SimpleFileOptions::default().large_file(true),
        )?;
        std::io::Write::write_all(&mut writer, b"hello")?;
        let mut risk = Risk::default();
        inspect_zip(writer.finish()?, &mut risk)?;
        assert!(risk.issues.is_empty());

        let mut writer = zip::ZipWriter::new(tempfile::tempfile()?);
        for index in 0..=ENTRIES_LIMIT {
            writer.start_file(
                format!("listing/{index}.txt"),
                zip::write::SimpleFileOptions::default(),
            )?;
        }
        let mut file = writer.finish()?;
        assert!(
            zip_directory_entries(&mut file)
                .unwrap_err()
                .to_string()
                .contains("too many entries")
        );
        Ok(())
    }
}
