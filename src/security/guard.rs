//! Tie an inspection to the input that will actually be consumed.
use crate::storage::ensure_regular_file;
use anyhow::{Result, ensure};
use std::{
    fs::File,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Eq, PartialEq)]
struct Stamp {
    length: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
    #[cfg(windows)]
    identity: (u32, u32, u32),
}

impl Stamp {
    fn read(file: &File) -> Result<Self> {
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "expected a regular file");
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            )
        };
        #[cfg(windows)]
        let identity = {
            use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
            use windows_sys::Win32::Storage::FileSystem::{
                BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
                GetFileInformationByHandle,
            };
            ensure!(
                metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                "unsafe file"
            );
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: the borrowed file is open and info has the matching ABI.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            (
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            )
        };
        Ok(Self {
            length: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(any(unix, windows))]
            identity,
        })
    }
}

/// Deny writes and replacement on Windows. On Unix, retain a descriptor and
/// compare the path's identity and change time again at every handoff.
#[derive(Debug)]
pub(crate) struct InputGuard {
    path: PathBuf,
    file: File,
    stamp: Stamp,
    // Only Windows denies both writes and replacement for this handle's
    // lifetime. Never reuse a digest based on path or timestamps alone.
    #[cfg(windows)]
    digest: Option<String>,
}

impl InputGuard {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        ensure_regular_file(path)?;
        let mut opts = File::options();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            };
            opts.share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = opts.open(path)?;
        Self::from_file(path, file)
    }

    pub(crate) fn reader(&self) -> Result<File> {
        use std::io::Seek;
        let mut reader = self.file.try_clone()?;
        reader.rewind()?;
        Ok(reader)
    }

    pub(super) fn from_file(path: &Path, file: File) -> Result<Self> {
        let stamp = Stamp::read(&file)?;
        Ok(Self {
            path: path.to_owned(),
            file,
            stamp,
            #[cfg(windows)]
            digest: None,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn length(&self) -> u64 {
        self.stamp.length
    }

    // No executable or writable section, even for a handle with wider rights.
    // Keep the pin until after the raw, read-only view has been released.
    #[cfg(windows)]
    pub(super) fn amsi_view(&self) -> Result<memmap2::MmapRaw> {
        ensure!(
            (1..=super::AMSI_BUFFER_LIMIT).contains(&self.length()),
            "invalid AMSI length"
        );
        let view = memmap2::MmapOptions::new()
            .no_probe_handle()
            .len(self.length() as usize)
            .map_raw_read_only(&self.file)?;
        Ok(view)
    }

    pub(crate) fn check(&self) -> Result<()> {
        let fresh = Self::open(&self.path)?;
        ensure!(self.stamp == fresh.stamp, "检查期间文件已变化，请重新检查");
        Ok(())
    }

    pub(crate) async fn sha256(&mut self, cancel: &CancellationToken) -> Result<String> {
        ensure!(!cancel.is_cancelled(), "download paused");
        self.check()?;
        #[cfg(windows)]
        if let Some(digest) = &self.digest {
            return Ok(digest.clone());
        }
        // Hash the pinned file itself. A fresh path lookup here would create
        // a gap between the object verified and the one sent to inspection.
        let mut file = tokio::fs::File::from_std(self.file.try_clone()?);
        let digest = crate::storage::hash_span(&mut file, 0, self.stamp.length, cancel).await?;
        self.check()?;
        #[cfg(windows)]
        {
            self.digest = Some(digest.clone());
        }
        Ok(digest)
    }

    pub(crate) fn mark_download(&mut self) -> Result<()> {
        self.mark_from(None)
    }

    pub(crate) fn mark_from(&mut self, source: Option<&InputGuard>) -> Result<()> {
        self.check()?;
        if let Some(input) = source {
            input.check()?;
            super::mark_copy(input.path(), &self.path)?;
        } else {
            super::mark_download(&self.path)?;
        }
        // NTFS may update the file timestamp when we write Zone.Identifier.
        // Refresh only that value from the original, still write-denying handle.
        #[cfg(windows)]
        {
            self.stamp.modified = self.file.metadata()?.modified()?;
        }
        self.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_digest_is_bound_to_one_open_file_and_obeys_cancellation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample");
        std::fs::write(&path, b"first")?;
        let mut pinned = InputGuard::open(&path)?;
        let cancel = CancellationToken::new();
        let first = pinned.sha256(&cancel).await?;
        assert_eq!(first, crate::storage::sha256(b"first"));
        assert_eq!(pinned.sha256(&cancel).await?, first);
        let stopped = CancellationToken::new();
        stopped.cancel();
        assert!(pinned.sha256(&stopped).await.is_err());
        #[cfg(windows)]
        assert!(std::fs::write(&path, b"other").is_err());
        #[cfg(unix)]
        {
            std::fs::rename(&path, dir.path().join("original"))?;
            std::fs::write(&path, b"other")?;
            assert!(pinned.sha256(&cancel).await.is_err());
        }
        drop(pinned);
        std::fs::write(&path, b"other")?;
        let mut other = InputGuard::open(&path)?;
        assert_eq!(
            other.sha256(&cancel).await?,
            crate::storage::sha256(b"other")
        );
        Ok(())
    }

    #[test]
    fn a_changed_file_cannot_keep_its_guard() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample");
        std::fs::write(&path, b"first")?;
        let mut guard = InputGuard::open(&path)?;
        guard.check()?;
        guard.mark_download()?;
        #[cfg(windows)]
        {
            assert!(std::fs::write(&path, b"other").is_err());
            assert!(std::fs::rename(&path, dir.path().join("old")).is_err());
            guard.check()?;
        }
        #[cfg(unix)]
        {
            std::fs::rename(&path, dir.path().join("old"))?;
            std::fs::write(&path, b"other")?;
            assert!(guard.check().is_err());
        }
        drop(guard);
        std::fs::write(&path, b"released")?;
        Ok(())
    }
}
