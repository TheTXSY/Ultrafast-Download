//! One file per process. No network engine, async runtime or persistent state.
// The parent supplies the input and report handles. There is no interactive console
// to host (or window to show) for this one-shot inspection.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    match ufd_core::launch_inspection_worker() {
        Some(Ok(())) => std::process::ExitCode::SUCCESS,
        _ => std::process::ExitCode::FAILURE,
    }
}
