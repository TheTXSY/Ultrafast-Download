//! Windows launches in an AppContainer. Unix passes the pinned file as stdin.
#[cfg(any(not(windows), test))]
use super::command;
use super::{InputGuard, Risk};
#[cfg(not(windows))]
use crate::cancel::operation;
#[cfg(any(not(windows), test))]
use crate::components::read_output;
#[cfg(not(windows))]
use anyhow::Context;
use anyhow::{Result, ensure};
use std::path::PathBuf;
#[cfg(any(not(windows), test))]
use std::{process::Stdio, time::Duration};
#[cfg(not(any(windows, unix)))]
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

#[cfg(windows)]
mod container;
#[cfg(windows)]
pub(super) use container::{ISOLATED, inspect_handle};

pub(crate) struct Inspector {
    executable: PathBuf,
    #[cfg(windows)]
    profile: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<container::Profile>>>>,
}

impl Inspector {
    pub(crate) fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            #[cfg(windows)]
            profile: Default::default(),
        }
    }
}

#[cfg(unix)]
pub(super) const PINNED: &str = "--ufd-inspect-input";
pub(super) const GATED: &str = "--ufd-inspect-child";
pub(super) const TIMEOUT_SECONDS: u64 = 20;
pub(super) const COMMIT_LIMIT: usize = 128 * 1024 * 1024;
const REPORT_LIMIT: u64 = 8192;

// Keep both slots inside the blocking supervisor if the async caller goes
// away. The external scanner retains its serial slot after local inspection.
type Permit = tokio::sync::SemaphorePermit<'static>;
type Slots = (Permit, Option<Permit>);
type Checked = (Risk, Option<Permit>);

pub(super) async fn run(
    inspector: &Inspector,
    input: &InputGuard,
    name: &str,
    thorough: bool,
    cancel: &CancellationToken,
    slots: Slots,
) -> Result<Checked> {
    ensure!(!cancel.is_cancelled(), "download paused");
    #[cfg(windows)]
    {
        container::run(inspector, input, name, thorough, cancel, slots).await
    }
    #[cfg(not(windows))]
    {
        let mut process = command(&inspector.executable);
        // Avoid reopening a path after a concurrent rename. The child needs
        // neither the staging path nor the parent's environment.
        #[cfg(unix)]
        process.env_clear().arg(PINNED).stdin(input.reader()?);
        #[cfg(not(unix))]
        process.arg(GATED).arg(input.path()).stdin(Stdio::piped());
        let mut child = process
            .arg(name)
            .arg(if thorough { "enhanced" } else { "standard" })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let check = async {
            #[cfg(not(unix))]
            {
                let mut gate = child.stdin.take().context("missing worker input")?;
                gate.write_all(&[1]).await?;
            }
            let output = read_output(&mut child, REPORT_LIMIT).await?;
            ensure!(output.status.success(), "文件检查进程未正常完成");
            let risk =
                serde_json::from_slice::<Risk>(&output.stdout).context("文件检查报告无效")?;
            Ok::<_, anyhow::Error>(risk)
        };
        let result = operation(
            cancel,
            tokio::time::timeout(Duration::from_secs(TIMEOUT_SECONDS), check),
        )
        .await;
        if !matches!(result, Ok(Ok(Ok(_)))) {
            // Reap before releasing the slot, even when a worker fills its pipe.
            let _ = child.kill().await;
        }
        let risk = result?.context("文件检查超时")??;
        Ok((risk, slots.1))
    }
}

#[cfg(windows)]
fn limited_job() -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::io::Error;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_BASIC_LIMIT_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | JOB_OBJECT_LIMIT_PROCESS_MEMORY
                | JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
            ActiveProcessLimit: 1,
            ..Default::default()
        },
        // Commit ceiling, not a reservation. Includes OS libraries, a possible
        // 32 MiB AMSI buffer and memory used by the resident AMSI provider.
        ProcessMemoryLimit: COMMIT_LIMIT,
        ..Default::default()
    };
    // SAFETY: no name or attributes, the result is owned only by this scope.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(Error::last_os_error());
    }
    // SAFETY: valid, non-null, newly created handle closed by OwnedHandle.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: both handles are live and the pointer and length describe the
    // exact Windows structure for JobObjectExtendedLimitInformation.
    unsafe {
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ) == 0
        {
            return Err(Error::last_os_error());
        }
    }
    Ok(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Run this same test executable as a harmless, controlled child. A normal
    // test run never waits for input or writes a large diagnostic.
    #[test]
    fn pipe_fixture() {
        use std::io::{Read, Write};
        match std::env::var("UFD_TEST_PIPE_FIXTURE").as_deref() {
            Ok("oversized") => std::io::stdout().write_all(&[b'x'; 16384]).unwrap(),
            Ok("wait") => {
                println!("UFD test reader ready");
                std::io::stdout().flush().unwrap();
                let mut buf = [0u8];
                let _ = std::io::stdin().read_exact(&mut buf);
                // Distinguish a normal gate read (including EOF) from job teardown.
                std::process::exit(42);
            }
            _ => {}
        }
    }

    fn fixture(mode: &str) -> tokio::process::Child {
        command(&std::env::current_exe().unwrap())
            .args([
                "--exact",
                "security::worker::tests::pipe_fixture",
                "--nocapture",
            ])
            .env("UFD_TEST_PIPE_FIXTURE", mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[tokio::test]
    async fn oversized_report_is_rejected_without_waiting_on_a_full_pipe() -> Result<()> {
        let mut child = fixture("oversized");
        let read = tokio::time::timeout(
            Duration::from_secs(10),
            read_output(&mut child, REPORT_LIMIT),
        )
        .await;
        let _ = child.kill().await;
        let error = read?.unwrap_err();
        assert!(error.to_string().contains("exceeded its limit"));
        assert!(serde_json::from_str::<Risk>("{}").is_err());
        assert!(
            serde_json::from_str::<Risk>(
                r#"{"issues":[],"archive":{"limited":false,"sampled_entries":0},"not_media":false,"untrusted":true}"#
            )
            .is_err()
        );
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn child_has_real_limits_and_dies_when_the_job_closes() -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, QueryInformationJobObject,
        };
        let mut child = fixture("wait");
        // Keep the pipe open even when wait() closes the child's stored stdin.
        let gate = child.stdin.take().unwrap();
        let job = limited_job()?;
        // SAFETY: the process and job are live for this call.
        ensure!(
            unsafe {
                windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(
                    job.as_raw_handle(),
                    child.raw_handle().unwrap(),
                )
            } != 0
        );
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: the handle is live and the entire result buffer is writable.
        let ok = unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(ok, 0);
        let expected = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        assert_eq!(info.BasicLimitInformation.LimitFlags & expected, expected);
        assert_eq!(info.BasicLimitInformation.ActiveProcessLimit, 1);
        assert_eq!(info.ProcessMemoryLimit, 128 * 1024 * 1024);
        use tokio::io::AsyncBufReadExt;
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(line) = lines.next_line().await? {
                if line.contains("UFD test reader ready") {
                    return Ok(());
                }
            }
            anyhow::bail!("child exited before reaching its gate")
        })
        .await??;
        assert!(
            tokio::time::timeout(Duration::from_millis(80), child.wait())
                .await
                .is_err()
        );
        drop(job);
        // The pipe is still open. Closing the job must end the waiting process.
        // Windows can return exit code zero on this path. The actual worker
        // requires a valid report in addition to an exit status.
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait()).await??;
        assert_ne!(status.code(), Some(42));
        assert!(child.try_wait()?.is_some());
        drop(gate);
        Ok(())
    }
}
