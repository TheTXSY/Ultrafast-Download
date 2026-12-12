//! Optional local scanners. Finding a command never counts as a scan result.
use anyhow::Result;
use std::path::Path;
use tokio_util::sync::CancellationToken;
#[cfg(windows)]
use {
    super::{command, ensure_regular_file},
    crate::cancel::operation,
    std::{process::Stdio, time::Duration},
};

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct ScannerSupport {
    pub defender: bool,
    pub defender_running: Option<bool>,
    pub eset: bool,
}

pub fn scanner_support() -> ScannerSupport {
    #[cfg(windows)]
    {
        ScannerSupport {
            defender: defender_path().is_some(),
            defender_running: defender_running(),
            eset: eset_path().is_some(),
        }
    }
    #[cfg(not(windows))]
    ScannerSupport::default()
}

#[cfg(windows)]
fn defender_path() -> Option<std::path::PathBuf> {
    program_files()
        .map(|p| p.join("Windows Defender/MpCmdRun.exe"))
        .filter(|p| ensure_regular_file(p).is_ok())
}

// Read the local service state without requesting any service control rights.
// Unknown (including access denied) must not be treated as a successful scan.
#[cfg(windows)]
fn defender_running() -> Option<bool> {
    use std::ptr::null;
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STOPPED,
    };
    let mut state = SERVICE_STATUS::default();
    // SAFETY: null means the local computer and default database. The service
    // name is static UTF-16 and every opened handle is closed before returning.
    unsafe {
        let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return None;
        }
        let service = OpenServiceW(
            manager,
            windows_sys::core::w!("WinDefend"),
            SERVICE_QUERY_STATUS,
        );
        CloseServiceHandle(manager);
        if service.is_null() {
            return None;
        }
        let ok = QueryServiceStatus(service, &mut state);
        CloseServiceHandle(service);
        if ok == 0 {
            return None;
        }
    }
    match state.dwCurrentState {
        SERVICE_RUNNING => Some(true),
        SERVICE_STOPPED => Some(false),
        _ => None,
    }
}

// Reap cancelled and timed-out scanner clients before returning the serial slot.
#[cfg(windows)]
async fn run(
    scanner: &mut tokio::process::Command,
    name: &str,
    cancel: &CancellationToken,
    classify: fn(Option<i32>) -> Scan,
) -> Result<Scan> {
    anyhow::ensure!(!cancel.is_cancelled(), "download paused");
    let mut client = match scanner.stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(child) => child,
        Err(error) => return Ok(Scan::Unavailable(format!("无法启动 {name}；{error}"))),
    };
    let result = operation(
        cancel,
        tokio::time::timeout(Duration::from_secs(180), client.wait()),
    )
    .await;
    if !matches!(result, Ok(Ok(Ok(_)))) {
        let _ = client.kill().await;
    }
    Ok(match result? {
        Ok(Ok(status)) => classify(status.code()),
        Ok(Err(error)) => Scan::Unavailable(format!("{name} 扫描未完成；{error}")),
        Err(_) => Scan::Unavailable(format!("{name} 扫描超时")),
    })
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(super) enum Scan {
    NoDetection,
    Detection,
    Unavailable(String),
}

pub(super) async fn scan_eset(path: &Path, cancel: &CancellationToken) -> Result<Scan> {
    #[cfg(windows)]
    {
        let Some(program) = eset_path() else {
            return Ok(Scan::Unavailable("未找到 ESET 单文件扫描器".into()));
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
            .arg(path);
        run(&mut scanner, "ESET", cancel, eset_result).await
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

pub(super) async fn scan_defender(path: &Path, cancel: &CancellationToken) -> Result<Scan> {
    #[cfg(windows)]
    {
        let Some(program) = defender_path() else {
            return Ok(Scan::Unavailable(
                "未找到 Microsoft Defender 单文件扫描器".into(),
            ));
        };
        if defender_running() == Some(false) {
            return Ok(Scan::Unavailable(
                "Microsoft Defender 服务未运行。文件会保留在待确认，待服务可用后可重新检查。"
                    .into(),
            ));
        }
        let mut child = command(&program);
        child
            .args(["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"])
            .arg(path);
        run(&mut child, "Microsoft Defender", cancel, defender_result).await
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
    .find(|path| ensure_regular_file(path).is_ok())
}

#[cfg(any(windows, test))]
fn inconclusive(name: &str, code: Option<i32>) -> String {
    let mut message = format!("{name} 未确认通过，文件已保留。请检查扫描器状态后重试。");
    if let Some(code) = code {
        message.push_str(&format!("；{name} ({code})"));
    }
    message
}

#[cfg(any(windows, test))]
fn eset_result(code: Option<i32>) -> Scan {
    match code {
        Some(0) => Scan::NoDetection,
        Some(1 | 50) => Scan::Detection,
        _ => Scan::Unavailable(inconclusive("ESET", code)),
    }
}

#[cfg(any(windows, test))]
fn defender_result(code: Option<i32>) -> Scan {
    match code {
        Some(0) => Scan::NoDetection,
        // Exit 2 can indicate either a detection or a scanner error.
        _ => Scan::Unavailable(inconclusive("Microsoft Defender", code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_scanner_results_never_count_as_clearance() {
        for code in [None, Some(-1), Some(2), Some(10), Some(100), Some(101)] {
            assert!(matches!(defender_result(code), Scan::Unavailable(_)));
            assert!(matches!(eset_result(code), Scan::Unavailable(_)));
        }
        for code in [Some(1), Some(50)] {
            assert!(matches!(eset_result(code), Scan::Detection));
        }
        assert!(matches!(eset_result(Some(0)), Scan::NoDetection));
        assert!(matches!(defender_result(Some(0)), Scan::NoDetection));
    }
}
