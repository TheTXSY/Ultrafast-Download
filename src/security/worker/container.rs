//! The job, capability-free AppContainer and handle allowlist are installed
//! by CreateProcessW itself. Never retry a failed launch with the user's token.
use super::{InputGuard, Inspector, REPORT_LIMIT, Risk, TIMEOUT_SECONDS, limited_job};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::{
    Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Security::{
        FreeSid, GetTokenInformation,
        Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile},
        SECURITY_CAPABILITIES, TOKEN_GROUPS, TOKEN_QUERY, TokenCapabilities, TokenIsAppContainer,
    },
    System::{
        Console::{GetStdHandle, STD_INPUT_HANDLE},
        Pipes::{CreatePipe, PeekNamedPipe},
        Threading::*,
    },
};

pub(in crate::security) const ISOLATED: &str = "--ufd-inspect-handle";

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// Windows owns the SID allocation. Only immutable references are handed to
// CreateProcessW. The final Arc frees it after all children have exited.
pub(super) struct Profile {
    name: Vec<u16>,
    sid: *mut std::ffi::c_void,
}
// SAFETY: the SID is immutable and FreeSid is not thread-affine.
unsafe impl Send for Profile {}
unsafe impl Sync for Profile {}

impl Profile {
    fn new() -> Result<Self> {
        let name = wide(OsStr::new(&format!(
            "UFD.Inspect.{}",
            uuid::Uuid::new_v4().simple()
        )));
        let mut sid = null_mut();
        // SAFETY: terminated name, no capabilities, valid output slot.
        let hr = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                name.as_ptr(),
                name.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        ensure!(
            hr == 0 && !sid.is_null(),
            "无法创建 Windows 隔离配置 ({hr:#x})"
        );
        Ok(Self { name, sid })
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        // SAFETY: this instance only owns the randomly named profile it created.
        unsafe {
            FreeSid(self.sid);
            DeleteAppContainerProfile(self.name.as_ptr());
        }
    }
}

fn verify_token(process: HANDLE) -> Result<()> {
    let mut token = null_mut();
    let mut is_container = 0u32;
    let mut groups = TOKEN_GROUPS::default();
    let mut len = 0;
    // SAFETY: process lives for the call. Both buffers have the required
    // alignment and size for an empty capability set. Larger results fail shut.
    unsafe {
        check(OpenProcessToken(process, TOKEN_QUERY, &mut token))?;
        let token = OwnedHandle::from_raw_handle(token);
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            (&raw mut is_container).cast(),
            size_of_val(&is_container) as u32,
            &mut len,
        ))?;
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenCapabilities,
            (&raw mut groups).cast(),
            size_of_val(&groups) as u32,
            &mut len,
        ))?;
    }
    ensure!(
        is_container == 1 && groups.GroupCount == 0,
        "检查器权限不符合隔离要求"
    );
    Ok(())
}

pub(in crate::security) fn inspect_handle(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle for this process.
    verify_token(unsafe { GetCurrentProcess() })?;
    let path = args.next().context("missing path")?;
    let name = args.next().context("missing name")?;
    let mode = args.next().context("missing mode")?;
    ensure!((mode == "standard" || mode == "enhanced") && args.next().is_none());
    let file = input_handle()?;
    let guard = InputGuard::from_file(Path::new(&path), file)?;
    let result =
        super::super::inspect_open(guard, &name.to_string_lossy(), mode == "enhanced", true)?;
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

fn input_handle() -> Result<File> {
    // SAFETY: stdin stays open throughout this one-shot process. Only own a
    // duplicate. Neither the file path nor the name is used to open the input.
    let file = unsafe {
        let raw = GetStdHandle(STD_INPUT_HANDLE);
        ensure!(!raw.is_null() && raw != INVALID_HANDLE_VALUE);
        File::from(BorrowedHandle::borrow_raw(raw).try_clone_to_owned()?)
    };
    Ok(file)
}

pub(super) async fn run(
    inspector: &Inspector,
    input: &InputGuard,
    name: &str,
    thorough: bool,
    cancel: &CancellationToken,
    slots: super::Slots,
) -> Result<super::Checked> {
    let exe = inspector.executable.clone();
    let input_file = input.reader()?;
    let path = input.path().to_owned();
    let name = name.to_owned();
    let shared = inspector.profile.clone();
    let stop = cancel.child_token();
    let _on_drop = stop.clone().drop_guard();
    tokio::task::spawn_blocking(move || {
        let (_permit, deep) = slots;
        ensure!(!stop.is_cancelled(), "download paused");
        let profile = {
            let mut slot = shared
                .lock()
                .map_err(|_| anyhow::anyhow!("隔离配置不可用"))?;
            if slot.is_none() {
                *slot = Some(Arc::new(Profile::new()?));
            }
            Arc::clone(slot.as_ref().unwrap())
        };
        // File component names cannot contain quotes or end in backslashes.
        for part in [path.as_os_str(), OsStr::new(&name)] {
            ensure!(
                !part.is_empty()
                    && !part.encode_wide().any(|c| c == 0 || c == 34)
                    && !part.to_string_lossy().ends_with('\\')
            );
        }
        let mut line = OsString::from(format!("ufd {ISOLATED} \""));
        line.push(path);
        line.push("\" \"");
        line.push(name);
        line.push(if thorough {
            "\" enhanced"
        } else {
            "\" standard"
        });
        let report = launch(&profile, &exe, &line, input_file, &stop)?;
        let risk = serde_json::from_slice::<Risk>(&report).context("文件检查报告无效")?;
        Ok((risk, deep))
    })
    .await?
}

struct Attributes(Vec<usize>);
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the backing allocation and attribute values are still live.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) }
    }
}

fn environment() -> Vec<u16> {
    let mut env = Vec::new();
    for key in [
        "LOCALAPPDATA",
        "SystemRoot",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "windir",
    ] {
        if let Some(value) = std::env::var_os(key) {
            env.extend(
                key.encode_utf16()
                    .chain([61])
                    .chain(value.encode_wide())
                    .chain([0]),
            );
        }
    }
    env.extend([0, 0]);
    env
}

fn launch(
    profile: &Profile,
    exe: &Path,
    line: &OsStr,
    input: File,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    ensure!(!cancel.is_cancelled(), "download paused");
    let job = limited_job()?;
    let mut reader = null_mut();
    let mut writer = null_mut();
    // SAFETY: two independent outputs. Size accommodates the full report
    // before the parent reads it, so a wedged writer is subject to the deadline.
    let (reader, writer) = unsafe {
        check(CreatePipe(
            &mut reader,
            &mut writer,
            null(),
            (REPORT_LIMIT * 2) as u32,
        ))?;
        (
            OwnedHandle::from_raw_handle(reader),
            OwnedHandle::from_raw_handle(writer),
        )
    };
    let handles = [input.as_raw_handle(), writer.as_raw_handle()];
    let jobs = [job.as_raw_handle()];
    let caps = SECURITY_CAPABILITIES {
        AppContainerSid: profile.sid,
        ..Default::default()
    };
    let mut size = 0;
    let mut info = PROCESS_INFORMATION::default();
    let env = environment();
    let cwd = wide(&std::env::var_os("SystemRoot").context("missing SystemRoot")?);
    let exe = wide(std::path::absolute(exe)?.as_os_str());
    let mut line = wide(line);
    // SAFETY: all attribute values and the backing storage are kept live
    // through CreateProcessW. Only the two short-lived handles are inherited.
    let (process, thread) = unsafe {
        InitializeProcThreadAttributeList(null_mut(), 3, 0, &mut size);
        ensure!(size > 0);
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let ptr = storage.as_mut_ptr().cast();
        check(InitializeProcThreadAttributeList(ptr, 3, 0, &mut size))?;
        let _attributes = Attributes(storage);
        for (key, value, len) in [
            (
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                (&raw const caps).cast(),
                size_of_val(&caps),
            ),
            (
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles.as_ptr().cast(),
                size_of_val(&handles),
            ),
            (
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                jobs.as_ptr().cast(),
                size_of_val(&jobs),
            ),
        ] {
            check(UpdateProcThreadAttribute(
                ptr,
                0,
                key as usize,
                value,
                len,
                null_mut(),
                null(),
            ))?;
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: handles[0],
                hStdOutput: handles[1],
                hStdError: handles[1],
                ..Default::default()
            },
            lpAttributeList: ptr,
        };
        for h in handles {
            check(SetHandleInformation(
                h,
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            ))?;
        }
        check(CreateProcessW(
            exe.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW
                | EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | CREATE_SUSPENDED,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        ))
        .context("无法启动 Windows 隔离检查器")?;
        (
            OwnedHandle::from_raw_handle(info.hProcess),
            OwnedHandle::from_raw_handle(info.hThread),
        )
    };
    drop(writer);
    drop(input);
    let result = wait(&process, thread, cancel);
    drop(job);
    if let Err(error) = result {
        // SAFETY: kill-on-close has already fired. Bound teardown as well.
        unsafe {
            WaitForSingleObject(process.as_raw_handle(), 1000);
        }
        return Err(error);
    }
    let mut report = vec![0; REPORT_LIMIT as usize + 1];
    let mut read = 0;
    // SAFETY: child has exited, peek never waits for EOF on leaked handles.
    unsafe {
        check(PeekNamedPipe(
            reader.as_raw_handle(),
            report.as_mut_ptr().cast(),
            report.len() as u32,
            &mut read,
            null_mut(),
            null_mut(),
        ))?;
    }
    ensure!(
        (1..=REPORT_LIMIT).contains(&u64::from(read)),
        "文件检查报告长度无效"
    );
    report.truncate(read as usize);
    Ok(report)
}

fn wait(process: &OwnedHandle, thread: OwnedHandle, cancel: &CancellationToken) -> Result<()> {
    let h = process.as_raw_handle();
    verify_token(h)?;
    let deadline = Instant::now() + Duration::from_secs(TIMEOUT_SECONDS);
    // SAFETY: handles are live and owned by the supervisor until exit.
    unsafe {
        if ResumeThread(thread.as_raw_handle()) == u32::MAX {
            return Err(io::Error::last_os_error().into());
        }
        drop(thread);
        loop {
            ensure!(!cancel.is_cancelled(), "download paused");
            ensure!(Instant::now() < deadline, "文件检查超时");
            match WaitForSingleObject(h, 50) {
                WAIT_TIMEOUT => continue,
                WAIT_OBJECT_0 => break,
                _ => return Err(io::Error::last_os_error().into()),
            }
        }
        let mut code = 0;
        check(GetExitCodeProcess(h, &mut code))?;
        if code != 0 {
            bail!("隔离检查器退出 ({code:#x})");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
    };

    #[test]
    fn restricted_child() -> Result<()> {
        // Only the private child launched below runs the probe.
        if verify_token(unsafe { GetCurrentProcess() }).is_err() {
            return Ok(());
        }
        let mut request = String::new();
        let mut input = input_handle()?;
        input.read_to_string(&mut request)?;
        ensure!(input.write(b"x").unwrap_err().kind() == io::ErrorKind::PermissionDenied);
        if request == "wait" {
            std::thread::sleep(Duration::from_secs(10));
            return Ok(());
        }
        let (neighbor, addr) = request.split_once('\n').context("missing request")?;
        let read = File::open(neighbor).err().and_then(|e| e.raw_os_error());
        let write = File::options()
            .write(true)
            .open(neighbor)
            .err()
            .and_then(|e| e.raw_os_error());
        let network = TcpStream::connect_timeout(&addr.parse()?, Duration::from_millis(800))
            .err()
            .map(|e| e.kind());
        println!("neighbor={read:?},{write:?} loopback={network:?}");
        Ok(())
    }

    #[test]
    fn cancelled_container_releases_input_before_returning() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let request = dir.path().join("request.txt");
        std::fs::write(&request, "wait")?;
        let profile = Profile::new()?;
        let input = InputGuard::open(&request)?.reader()?;
        let token = CancellationToken::new();
        let signal = token.clone();
        let trigger = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            signal.cancel();
        });
        let result = launch(
            &profile,
            &std::env::current_exe()?,
            OsStr::new(
                "ufd --exact security::worker::container::tests::restricted_child --nocapture",
            ),
            input,
            &token,
        );
        trigger.join().unwrap();
        ensure!(result.unwrap_err().to_string().contains("download paused"));
        std::fs::remove_file(request)?;
        Ok(())
    }

    #[test]
    fn actual_container_reads_one_handle_and_denies_private_neighbor() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let neighbor = dir.path().join("private.txt");
        std::fs::write(&neighbor, "private")?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        TcpStream::connect(addr)?;
        listener.accept()?;
        let request = dir.path().join("request.txt");
        write!(File::create(&request)?, "{}\n{addr}", neighbor.display())?;
        let profile = Profile::new()?;
        let response = launch(
            &profile,
            &std::env::current_exe()?,
            OsStr::new(
                "ufd --exact security::worker::container::tests::restricted_child --nocapture",
            ),
            File::open(request)?,
            &CancellationToken::new(),
        )?;
        let report = String::from_utf8(response)?;
        println!("{report}");
        ensure!(
            report.contains("neighbor=Some(5),Some(5)"),
            "expected read and write denial"
        );
        ensure!(
            (report.contains("loopback=Some(PermissionDenied)")
                || report.contains("loopback=Some(TimedOut)")),
            "unexpected loopback connection"
        );
        listener.set_nonblocking(true)?;
        ensure!(listener.accept().unwrap_err().kind() == io::ErrorKind::WouldBlock);
        Ok(())
    }
}
