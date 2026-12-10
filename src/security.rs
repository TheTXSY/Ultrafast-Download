use crate::{SecurityLevel, cancel::operation, storage::ensure_regular_file};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const ENTRIES_LIMIT: usize = 8192;
const ZIP_DIRECTORY_LIMIT: u64 = 16 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Risk {
    issues: Vec<String>,
    unknown_archive: bool,
}

#[derive(Debug)]
pub(crate) enum Verdict {
    Release(String),
    Awaiting(String),
    Quarantine(String),
}

pub(crate) async fn evaluate(
    file: &Path,
    filename: &str,
    policy: crate::ScanPolicy,
    worker: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<Verdict> {
    ensure_regular_file(file)?;
    let thorough = policy.security == SecurityLevel::Enhanced;
    let mut risk = if let Some(executable) = worker {
        let output = command(executable)
            .arg("--ufd-inspect-file")
            .arg(file)
            .arg(filename)
            .arg(if thorough { "enhanced" } else { "standard" })
            .output();
        let output = operation(
            cancel,
            tokio::time::timeout(Duration::from_secs(20), output),
        )
        .await?
        .context("file inspection timed out")??;
        ensure!(output.status.success(), "file inspection process failed");
        serde_json::from_slice::<Risk>(&output.stdout)?
    } else {
        let file = file.to_owned();
        let filename = filename.to_owned();
        tokio::task::spawn_blocking(move || inspect(&file, &filename, thorough)).await??
    };

    if risk.issues.is_empty() && !thorough && !policy.eset_scan && !policy.defender_scan {
        return Ok(Verdict::Release("基础文件检查已完成".into()));
    }
    risk.unknown_archive &= thorough;
    let mut reports = Vec::with_capacity(2);
    if policy.eset_scan {
        reports.push(("ESET", scan_eset(file, cancel).await));
    }
    if policy.defender_scan {
        reports.push(("Microsoft Defender", scan_defender(file, cancel).await));
    }
    scan_verdict(risk, reports)
}

fn scan_verdict(risk: Risk, reports: Vec<(&str, Result<Scan>)>) -> Result<Verdict> {
    let mut issues = risk.issues;
    let mut pending = Vec::new();
    let mut clean = Vec::new();
    let mut interrupted = None;
    if reports.is_empty() {
        pending.push("尚未启用文件扫描器。可在设置中选择本机扫描器，再点「重新检查」。".into());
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
    if risk.unknown_archive {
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
    if arguments.next().as_deref() != Some(std::ffi::OsStr::new("--ufd-inspect-file")) {
        return None;
    }
    Some((|| {
        let path = arguments.next().context("missing inspection path")?;
        let name = arguments.next().context("missing inspection filename")?;
        let mode = arguments.next().context("missing inspection mode")?;
        ensure!(
            mode == "standard" || mode == "enhanced",
            "invalid inspection mode"
        );
        ensure!(arguments.next().is_none(), "unexpected inspection argument");
        let result = inspect(
            Path::new(&path),
            &name.to_string_lossy(),
            mode == "enhanced",
        )?;
        println!("{}", serde_json::to_string(&result)?);
        Ok(())
    })())
}

fn inspect(path: &Path, filename: &str, thorough: bool) -> Result<Risk> {
    ensure_regular_file(path)?;
    let mut file = File::open(path)?;
    let mut prefix = Vec::new();
    (&mut file).take(8192).read_to_end(&mut prefix)?;
    let mut result = Risk::default();
    let extension = Path::new(filename)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let final_is_executable = matches!(
        extension.as_str(),
        "exe" | "dll" | "scr" | "com" | "msi" | "cpl" | "sys" | "elf" | "bin" | "appimage"
    );
    let inferred = infer::get(&prefix);
    let executable_magic = prefix.starts_with(b"MZ")
        || prefix.starts_with(b"\x7fELF")
        || inferred.is_some_and(|kind| {
            kind.matcher_type() == infer::MatcherType::App
                && matches!(kind.extension(), "exe" | "dll" | "elf" | "wasm" | "macho")
        });
    if executable_magic && !final_is_executable && extension != "wasm" {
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
    if prefix.starts_with(b"PK\x03\x04") || prefix.starts_with(b"PK\x05\x06") {
        inspect_zip(file, &mut result)?;
    } else if inferred.is_some_and(|k| archive_extension(k.extension()))
        || archive_extension(&extension)
    {
        result.unknown_archive = true;
    }
    #[cfg(windows)]
    if prefix.starts_with(b"MZ") && final_is_executable && invalid_signature(path) {
        result
            .issues
            .push("Windows reported a damaged Authenticode signature".to_owned());
    }
    #[cfg(windows)]
    if (thorough || !result.issues.is_empty()) && amsi_detection(path, filename) {
        result
            .issues
            .push("the Windows antimalware provider reported a threat or policy block".to_owned());
    }
    #[cfg(not(windows))]
    let _ = thorough;
    Ok(result)
}

#[cfg(windows)]
fn amsi_detection(path: &Path, filename: &str) -> bool {
    use windows_sys::Win32::System::Antimalware::{
        AMSI_RESULT_BLOCKED_BY_ADMIN_END, AMSI_RESULT_BLOCKED_BY_ADMIN_START, AMSI_RESULT_DETECTED,
        AmsiInitialize, AmsiScanBuffer, AmsiUninitialize,
    };
    let Ok(bytes) = crate::storage::read_bounded(path, 32 * 1024 * 1024) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let app: Vec<u16> = "Ultrafast Download\0".encode_utf16().collect();
    let name: Vec<u16> = filename.encode_utf16().chain([0]).collect();
    let mut context = std::ptr::null_mut();
    if unsafe { AmsiInitialize(app.as_ptr(), &mut context) } != 0 || context.is_null() {
        return false;
    }
    let mut result = 0;
    let code = unsafe {
        AmsiScanBuffer(
            context,
            bytes.as_ptr().cast(),
            bytes.len() as u32,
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
    let Some((stem, final_ext)) = filename.rsplit_once('.') else {
        return false;
    };
    let Some((_, apparent)) = stem.rsplit_once('.') else {
        return false;
    };
    matches!(
        apparent.to_ascii_lowercase().as_str(),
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
    ) && matches!(
        final_ext.to_ascii_lowercase().as_str(),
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

fn inspect_zip(mut file: File, risk: &mut Risk) -> Result<()> {
    let (entries, offset) = match zip_directory_entries(&mut file) {
        Ok(directory) => directory,
        Err(error) => {
            risk.issues.push(error.to_string());
            return Ok(());
        }
    };
    file.seek(SeekFrom::Start(0))?;
    let config = zip::read::Config {
        archive_offset: zip::read::ArchiveOffset::Known(0),
    };
    let Ok(mut archive) = zip::ZipArchive::with_config(config, file) else {
        risk.issues
            .push("archive directory failed validation".to_owned());
        return Ok(());
    };
    if archive.len() != entries
        || archive.central_directory_start() != offset
        || archive.has_duplicate_names()
    {
        risk.issues
            .push("archive entry count differs from its directory".to_owned());
        return Ok(());
    }
    let mut expanded = 0_u64;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        let Some(enclosed) = entry.enclosed_name() else {
            risk.issues.push("unsafe archive entry path".to_owned());
            return Ok(());
        };
        if entry.is_symlink()
            || entry
                .unix_mode()
                .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o040000 | 0o100000))
        {
            risk.issues.push("压缩包包含链接或特殊文件".into());
            return Ok(());
        }
        if entry.name()?.split(['/', '\\']).any(|part| {
            part == ".."
                || part.contains(':')
                || directional_name(part)
                || suspicious_double_extension(part)
        }) {
            risk.issues.push("压缩包条目含不安全路径或伪装后缀".into());
            return Ok(());
        }
        let nested = enclosed
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| archive_extension(&value.to_ascii_lowercase()));
        risk.unknown_archive |= entry.encrypted() || nested;
        expanded = expanded.saturating_add(entry.size());
        if expanded > EXPANDED_LIMIT
            || (entry.size() > 32 * 1024 * 1024
                && entry.size() / entry.compressed_size().max(1) > 1200)
        {
            risk.issues
                .push("archive expansion exceeds safety limits".to_owned());
            return Ok(());
        }
    }
    Ok(())
}

fn zip_directory_entries(file: &mut File) -> Result<(usize, u64)> {
    let length = file.metadata()?.len();
    let tail_size = length.min(65_557) as usize;
    let mut tail = vec![0; tail_size];
    file.seek(SeekFrom::End(-(tail_size as i64)))?;
    file.read_exact(&mut tail)?;
    let (index, footer) = tail
        .windows(22)
        .enumerate()
        .rev()
        .find(|(index, footer)| {
            footer.starts_with(b"PK\x05\x06")
                && index + 22 + u16::from_le_bytes([footer[20], footer[21]]) as usize == tail_size
        })
        .context("archive directory is missing or truncated")?;
    ensure!(
        footer[4..8] == [0; 4] && footer[8..10] == footer[10..12],
        "multi-disk archive cannot be inspected"
    );
    let footer_start = length - tail_size as u64 + index as u64;
    let mut entries = u16::from_le_bytes(footer[10..12].try_into()?) as u64;
    let mut size = u32::from_le_bytes(footer[12..16].try_into()?) as u64;
    let mut offset = u32::from_le_bytes(footer[16..20].try_into()?) as u64;
    let mut directory_end = footer_start;
    if let Some(locator_offset) = footer_start.checked_sub(20) {
        let mut locator = [0; 20];
        file.seek(SeekFrom::Start(locator_offset))?;
        file.read_exact(&mut locator)?;
        if locator.starts_with(b"PK\x06\x07") {
            ensure!(
                locator[4..8] == [0; 4] && locator[16..20] == [1, 0, 0, 0],
                "multi-disk ZIP64 archive cannot be inspected"
            );
            let record_offset = u64::from_le_bytes(locator[8..16].try_into()?);
            ensure!(
                record_offset
                    .checked_add(56)
                    .is_some_and(|end| end <= locator_offset),
                "invalid ZIP64 directory boundary"
            );
            file.seek(SeekFrom::Start(record_offset))?;
            let mut record = [0; 56];
            file.read_exact(&mut record)?;
            let record_size = u64::from_le_bytes(record[4..12].try_into()?);
            ensure!(
                record.starts_with(b"PK\x06\x06")
                    && (44..=65536).contains(&record_size)
                    && record_offset.checked_add(12 + record_size) == Some(locator_offset),
                "invalid ZIP64 directory record"
            );
            ensure!(
                record[16..24] == [0; 8] && record[24..32] == record[32..40],
                "multi-disk ZIP64 archive cannot be inspected"
            );
            entries = u64::from_le_bytes(record[32..40].try_into()?);
            size = u64::from_le_bytes(record[40..48].try_into()?);
            offset = u64::from_le_bytes(record[48..56].try_into()?);
            directory_end = record_offset;
        }
    }
    ensure!(
        entries <= ENTRIES_LIMIT as u64,
        "archive contains too many entries to inspect"
    );
    ensure!(
        size <= ZIP_DIRECTORY_LIMIT
            && size >= entries * 46
            && offset
                .checked_add(size)
                .is_some_and(|end| end <= directory_end),
        "archive directory exceeds its bounds"
    );
    Ok((entries as usize, offset))
}

pub(crate) fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
}

#[allow(dead_code)]
enum Scan {
    NoDetection,
    Detection,
    Unavailable(String),
}

async fn scan_eset(path: &Path, cancel: &CancellationToken) -> Result<Scan> {
    #[cfg(windows)]
    {
        let Some(program) = eset_path() else {
            return Ok(Scan::Unavailable("ESET scanner not found".into()));
        };
        let mut scanner = command(&program);
        scanner
            .args([
                "/files",
                "/no-subdir",
                "/no-symlink",
                "/arch",
                "/pattern",
                "/heur",
                "/clean-mode=none",
                "/log-all",
            ])
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let result = operation(
            cancel,
            tokio::time::timeout(Duration::from_secs(180), scanner.status()),
        )
        .await?;
        Ok(match result {
            Ok(Ok(status)) => match status.code() {
                Some(0) => Scan::NoDetection,
                Some(1 | 50) => Scan::Detection,
                other => {
                    Scan::Unavailable(format!("ESET could not confirm a full scan ({other:?})"))
                }
            },
            Ok(Err(error)) => Scan::Unavailable(format!("ESET could not start: {error}")),
            Err(_) => Scan::Unavailable("ESET scan timed out".into()),
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (path, cancel);
        Ok(Scan::Unavailable(
            "ESET Windows integration is unavailable".to_owned(),
        ))
    }
}

#[cfg(windows)]
fn program_files() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{CSIDL_PROGRAM_FILES, SHGetFolderPathW};
    let mut buf = [0_u16; 260];
    let status = unsafe {
        SHGetFolderPathW(
            std::ptr::null_mut(),
            CSIDL_PROGRAM_FILES as i32,
            std::ptr::null_mut(),
            0,
            buf.as_mut_ptr(),
        )
    };
    if status != 0 {
        return None;
    }
    let n = buf.iter().position(|c| *c == 0)?;
    Some(std::ffi::OsString::from_wide(&buf[..n]).into())
}

async fn scan_defender(path: &Path, cancel: &CancellationToken) -> Result<Scan> {
    #[cfg(windows)]
    {
        let Some(program) = program_files()
            .map(|p| p.join("Windows Defender/MpCmdRun.exe"))
            .filter(|p| p.is_file())
        else {
            return Ok(Scan::Unavailable(
                "未找到 Microsoft Defender 单文件扫描器".into(),
            ));
        };
        let mut child = command(&program);
        child
            .args(["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"])
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let status = operation(
            cancel,
            tokio::time::timeout(Duration::from_secs(180), child.status()),
        )
        .await?;
        Ok(match status {
            Ok(Ok(s)) if s.success() => Scan::NoDetection,
            // Exit 2 can indicate either a detection or a scanner error.
            Ok(Ok(s)) => Scan::Unavailable(format!(
                "Microsoft Defender 未确认通过（{s}），文件已保留，可检查扫描器状态后重试。"
            )),
            Ok(Err(e)) => Scan::Unavailable(format!("无法启动 Microsoft Defender：{e}")),
            Err(_) => Scan::Unavailable("Microsoft Defender 扫描超时".into()),
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (path, cancel);
        Ok(Scan::Unavailable(
            "当前系统不支持 Microsoft Defender Windows 扫描器".into(),
        ))
    }
}

#[cfg(windows)]
fn eset_path() -> Option<std::path::PathBuf> {
    let root = program_files()?.join("ESET");
    [
        "ESET Security",
        "ESET Endpoint Security",
        "ESET Endpoint Antivirus",
        "ESET NOD32 Antivirus",
    ]
    .into_iter()
    .map(|name| root.join(name).join("ecls.exe"))
    .find(|path| path.is_file())
}

#[cfg(windows)]
fn invalid_signature(path: &Path) -> bool {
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
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        std::fs::write(stream, b"[ZoneTransfer]\r\nZoneId=3\r\n")
            .context("destination does not preserve Mark of the Web")?;
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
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
                    unknown_archive: true,
                    issues: vec![]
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
        assert!(inspect(&path, "notes.zip", true)?.unknown_archive);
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
        assert!(inspect(&path, "lesson.zip", true)?.unknown_archive);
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
