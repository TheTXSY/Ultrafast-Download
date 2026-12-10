use crate::{Store, cancel::operation, security::command};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Serialize)]
pub struct ComponentInfo {
    pub name: &'static str,
    pub path: Option<PathBuf>,
}

pub(crate) fn executable(store: &Store, name: &str) -> Result<PathBuf> {
    locate(store, name)
        .with_context(|| format!("install {name} in UFD Files/components or add it to PATH"))
}

pub(crate) fn locate(store: &Store, name: &str) -> Option<PathBuf> {
    let filename = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let components = store.root().join("components");
    if let Some(path) = crate::media_support::managed_executable(store, name) {
        return Some(path);
    }
    // Older portable installations can keep using their verified Node build.
    if name == "node" {
        let path = components.join("node-24.23.0-win-x64").join(&filename);
        if crate::storage::ensure_directory(path.parent()?).is_ok()
            && crate::storage::ensure_regular_file(&path).is_ok()
        {
            return Some(path);
        }
    }
    let staged = [
        components.join(name).join(&filename),
        components.join(&filename),
    ];
    if let Some(path) = staged.into_iter().find(|path| path.is_file()) {
        return Some(path);
    }
    #[cfg(windows)]
    if name == "curl"
        && let Some(system) = std::env::var_os("SystemRoot")
    {
        let candidate = PathBuf::from(system).join("System32").join(&filename);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
        .filter(|path| path.is_absolute())
        .map(|path| path.join(&filename))
        .find(|path| path.is_file())
}

pub fn components(store: &Store) -> Vec<ComponentInfo> {
    [
        "yt-dlp", "qjs", "deno", "node", "ffmpeg", "ffprobe", "ffplay", "NVEncC64", "curl",
        "aria2c",
    ]
    .into_iter()
    .map(|name| ComponentInfo {
        name,
        path: locate(store, name),
    })
    .collect()
}

pub(crate) async fn quiet(
    program: &Path,
    args: &[std::ffi::OsString],
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<()> {
    let mut process = command(program);
    process
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    ensure!(!cancel.is_cancelled(), "operation paused");
    let mut child = process.spawn()?;
    let status = match operation(cancel, tokio::time::timeout(timeout, child.wait())).await {
        Ok(Ok(status)) => status?,
        outcome => {
            child
                .kill()
                .await
                .context("stopping the media process before retry")?;
            return match outcome {
                Err(error) => Err(error),
                _ => anyhow::bail!("media process timed out"),
            };
        }
    };
    ensure!(
        status.success(),
        "{} exited with {}",
        program.file_stem().unwrap_or_default().to_string_lossy(),
        status
    );
    Ok(())
}
