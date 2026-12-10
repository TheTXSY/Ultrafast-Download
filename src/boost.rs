use crate::Store;
use anyhow::{Result, bail};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Hardware {
    pub os: &'static str,
    pub arch: &'static str,
    pub logical_cpus: usize,
    pub simd: Vec<&'static str>,
    pub memory_bytes: Option<u64>,
    pub available_memory_bytes: Option<u64>,
    pub ac_power: Option<bool>,
    pub active_power_scheme: Option<String>,
    pub boost_recovery_available: bool,
}

pub fn hardware(store: &Store) -> Hardware {
    let mut simd = Vec::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            simd.push("AVX2");
        }
        if std::arch::is_x86_feature_detected!("sha") {
            simd.push("SHA-NI");
        }
    }
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("neon") {
        simd.push("NEON");
    }
    let hardware = Hardware {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        logical_cpus: std::thread::available_parallelism().map_or(1, usize::from),
        simd,
        memory_bytes: None,
        available_memory_bytes: None,
        ac_power: None,
        active_power_scheme: None,
        boost_recovery_available: false,
    };
    #[cfg(windows)]
    let hardware = win::describe(store, hardware);
    #[cfg(not(windows))]
    let _ = store;
    hardware
}

pub fn request_power_lease(store: &Store, seconds: u32) -> Result<()> {
    #[cfg(windows)]
    return win::request(store, seconds);
    #[cfg(not(windows))]
    {
        let _ = (store, seconds);
        bail!("power leases require Windows")
    }
}

pub fn request_power_restore(store: &Store) -> Result<()> {
    #[cfg(windows)]
    return win::request_restore(store);
    #[cfg(not(windows))]
    {
        let _ = store;
        bail!("power leases require Windows")
    }
}

pub fn power_helper(arguments: &[String]) -> Result<()> {
    #[cfg(windows)]
    return win::helper(arguments);
    #[cfg(not(windows))]
    {
        let _ = arguments;
        bail!("power leases require Windows")
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::storage::{read_json, write_json};
    use anyhow::{Context, ensure};
    use serde::{Deserialize, Serialize};
    use std::{
        os::windows::ffi::OsStrExt,
        path::PathBuf,
        ptr::{null, null_mut},
        time::Duration,
    };
    use windows_sys::{
        Win32::{
            Foundation::{CloseHandle, HANDLE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::{
                Power::{
                    GetSystemPowerStatus, PowerGetActiveScheme, PowerSetActiveScheme,
                    SYSTEM_POWER_STATUS,
                },
                SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
                Threading::{CreateMutexW, OpenProcess, ReleaseMutex, WaitForSingleObject},
            },
            UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_HIDE},
        },
        core::GUID,
    };

    const HIGH: u128 = 0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c;
    const MAX_LEASE: u32 = 1800;

    #[derive(Deserialize, Serialize)]
    struct Lease {
        original: String,
        owner_pid: u32,
    }

    pub(super) fn describe(store: &Store, mut hardware: Hardware) -> Hardware {
        let mut memory = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 {
            hardware.memory_bytes = Some(memory.ullTotalPhys);
            hardware.available_memory_bytes = Some(memory.ullAvailPhys);
        }
        hardware.ac_power = on_ac();
        let plan = active().ok();
        hardware.active_power_scheme = plan.map(|plan| format!("{plan:032x}"));
        hardware.boost_recovery_available = plan == Some(HIGH) && journal(store).exists();
        hardware
    }

    pub fn request(store: &Store, seconds: u32) -> Result<()> {
        ensure!(
            (5..=MAX_LEASE).contains(&seconds),
            "select a power lease between 5 and {MAX_LEASE} seconds"
        );
        ensure!(
            on_ac() == Some(true),
            "the temporary high-performance scheme requires AC power"
        );
        let original = active()?;
        ensure!(
            original != HIGH,
            "high-performance power scheme is already active"
        );
        let pid = std::process::id();
        write_json(
            &journal(store),
            &Lease {
                original: format!("{original:032x}"),
                owner_pid: pid,
            },
        )?;
        launch(&format!("lease {original:032x} {pid} {seconds}"))
    }

    pub fn request_restore(store: &Store) -> Result<()> {
        let lease = read_json::<Lease>(&journal(store))?;
        let original = parse_guid(&lease.original)?;
        ensure!(
            active()? == HIGH && original != HIGH,
            "there is no active UFD power change to recover"
        );
        launch(&format!("restore {original:032x}"))
    }

    fn journal(store: &Store) -> PathBuf {
        store.root().join("boost-recovery.json")
    }

    fn launch(arguments: &str) -> Result<()> {
        let path = std::env::current_exe()?.with_file_name("ufd-boost.exe");
        crate::storage::ensure_regular_file(&path).context("place ufd-boost.exe next to UFD")?;
        let program: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let verb: Vec<u16> = "runas\0".encode_utf16().collect();
        let args: Vec<u16> = arguments.encode_utf16().chain([0]).collect();
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                program.as_ptr(),
                args.as_ptr(),
                null(),
                SW_HIDE,
            )
        };
        ensure!(
            result as isize > 32,
            "Windows declined the power helper elevation"
        );
        Ok(())
    }

    pub fn helper(arguments: &[String]) -> Result<()> {
        let mutex_name: Vec<u16> = "Global\\UFD.PowerLease.v1\0".encode_utf16().collect();
        let mutex = Handle(unsafe { CreateMutexW(null(), 0, mutex_name.as_ptr()) });
        ensure!(!mutex.0.is_null(), "cannot obtain power lease mutex");
        let wait = unsafe { WaitForSingleObject(mutex.0, 0) };
        ensure!(
            matches!(wait, WAIT_OBJECT_0 | 0x80),
            "another UFD power lease is running"
        );
        let result = match arguments {
            [operation, original] if operation == "restore" => restore(parse_guid(original)?),
            [operation, original, pid, seconds] if operation == "lease" => {
                let original = parse_guid(original)?;
                let seconds: u32 = seconds.parse()?;
                let pid: u32 = pid.parse()?;
                ensure!(
                    (5..=MAX_LEASE).contains(&seconds) && pid > 0,
                    "invalid power lease arguments"
                );
                ensure!(
                    original != HIGH && active()? == original && on_ac() == Some(true),
                    "power scheme or AC availability changed"
                );
                let owner = Handle(unsafe { OpenProcess(0x0010_0000, 0, pid) });
                ensure!(!owner.0.is_null(), "UFD parent process is unavailable");
                set(HIGH)?;
                for _ in 0..seconds {
                    let result = unsafe {
                        WaitForSingleObject(owner.0, Duration::from_secs(1).as_millis() as u32)
                    };
                    if result != WAIT_TIMEOUT
                        || on_ac() != Some(true)
                        || active().ok() != Some(HIGH)
                    {
                        break;
                    }
                }
                restore(original)
            }
            _ => bail!("invalid power helper operation"),
        };
        unsafe { ReleaseMutex(mutex.0) };
        result
    }

    fn restore(original: u128) -> Result<()> {
        ensure!(original != HIGH, "invalid original power scheme");
        if active()? == HIGH {
            set(original)?;
        }
        Ok(())
    }

    fn parse_guid(value: &str) -> Result<u128> {
        ensure!(
            value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "invalid power scheme identifier"
        );
        Ok(u128::from_str_radix(value, 16)?)
    }

    fn on_ac() -> Option<bool> {
        let mut status = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return None;
        }
        match status.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn active() -> Result<u128> {
        let mut pointer: *mut GUID = null_mut();
        let code = unsafe { PowerGetActiveScheme(null_mut(), &mut pointer) };
        ensure!(
            code == 0 && !pointer.is_null(),
            "PowerGetActiveScheme returned {code}"
        );
        let guid = unsafe { *pointer };
        unsafe { LocalFree(pointer.cast()) };
        Ok((guid.data1 as u128) << 96
            | (guid.data2 as u128) << 80
            | (guid.data3 as u128) << 64
            | u64::from_be_bytes(guid.data4) as u128)
    }

    fn set(id: u128) -> Result<()> {
        let guid = GUID {
            data1: (id >> 96) as u32,
            data2: (id >> 80) as u16,
            data3: (id >> 64) as u16,
            data4: (id as u64).to_be_bytes(),
        };
        let code = unsafe { PowerSetActiveScheme(null_mut(), &guid) };
        ensure!(
            code == 0,
            "Windows declined the power scheme change ({code})"
        );
        Ok(())
    }

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseHandle(self.0) };
            }
        }
    }
}
