//! The small Windows inspection executable is optional. The CLI pins its bytes
//! at package build time and keeps the verified file read-only for the session.
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};

pub(super) fn packaged(cli: &Path) -> Option<PathBuf> {
    static PIN: OnceLock<Option<(PathBuf, File)>> = OnceLock::new();
    PIN.get_or_init(|| {
        let expected = option_env!("UFD_INSPECTOR_SHA256")?;
        let path = cli.with_file_name("ufd-inspect.exe");
        let file = pin(&path, expected)?;
        Some((path, file))
    })
    .as_ref()
    .map(|(path, _)| path.clone())
}

fn pin(path: &Path, expected: &str) -> Option<File> {
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
        return None;
    }
    let mut hash = Sha256::new();
    let mut block = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut block).ok()?;
        if n == 0 {
            break;
        }
        hash.update(&block[..n]);
    }
    hex::encode(hash.finalize())
        .eq_ignore_ascii_case(expected)
        .then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_worker_bytes_are_pinned_and_replacement_is_denied() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("worker");
        let digest = hex::encode(Sha256::digest(b"original"));
        assert!(pin(&path, &digest).is_none());
        std::fs::write(&path, b"original").unwrap();
        let guard = pin(&path, &digest).unwrap();
        assert!(std::fs::write(&path, b"replacement").is_err());
        assert!(std::fs::remove_file(&path).is_err());
        drop(guard);
        std::fs::write(&path, b"modified").unwrap();
        assert!(pin(&path, &digest).is_none());
    }
}
