//! A collection never accepts a relative path from an extension or the UI.
//! Only known public file routes can contribute nested directories.
use super::Engine;
use crate::{
    DownloadRequest, MediaAction,
    discovery::decoded_filename,
    safe_filename,
    storage::{ensure_directory, ensure_regular_file, hash_file, validate_destination},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;
use url::Url;

fn subfolders(url: &Url) -> Result<Vec<String>> {
    if url.scheme() != "https" || url.port().is_some() {
        return Ok(vec![]);
    }
    let parts = url
        .path_segments()
        .into_iter()
        .flatten()
        .take(40)
        .collect::<Vec<_>>();
    let rest = match (url.host_str(), parts.as_slice()) {
        (Some("huggingface.co"), ["datasets" | "spaces", _, _, "resolve", _, rest @ ..])
        | (Some("huggingface.co"), [_, _, "resolve", _, rest @ ..])
        | (Some("raw.githubusercontent.com"), [_, _, _, rest @ ..])
        | (Some("archive.org"), ["download", _, rest @ ..]) => rest,
        _ => return Ok(vec![]),
    };
    ensure!(
        !rest.is_empty() && rest.len() <= 17,
        "collection path is too deep"
    );
    rest[..rest.len() - 1]
        .iter()
        .map(|part| {
            let value = decoded_filename(part);
            ensure!(
                value.chars().count() <= 96
                    && safe_filename(&value) == value
                    && !value.contains(['/', '\\']),
                "unsafe collection directory"
            );
            Ok(value.into_owned())
        })
        .collect()
}

impl Engine {
    pub fn collection_target(&self, file: &Path, name: &str, source: &Url) -> Result<PathBuf> {
        let mut path = self.store.collection_destination(file, name)?;
        path.pop();
        for segment in subfolders(source)? {
            path.push(segment);
            match fs::symlink_metadata(&path) {
                Ok(_) => ensure_directory(&path)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        path.push(file.file_name().context("missing file name")?);
        validate_destination(&path)?;
        Ok(path)
    }

    /// Comparing a length or a basename alone could silently skip a different
    /// revision. Only skip original bytes with a matching expected digest.
    pub async fn collection_present(
        &self,
        req: &DownloadRequest,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        match fs::symlink_metadata(&req.destination) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
            Ok(_) => ensure_regular_file(&req.destination)?,
        }
        let conflict = "目标文件已存在，无法确认内容相同。请选择其他合集目录。";
        let expected = req.expected_sha256.as_ref().context(conflict)?;
        ensure!(
            req.media == MediaAction::Original
                && !req.manifest
                && expected.len() == 64
                && expected.bytes().all(|b| b.is_ascii_hexdigit()),
            "{conflict}"
        );
        let hash = hash_file(&req.destination, cancel).await?;
        ensure!(expected.eq_ignore_ascii_case(&hash), "{conflict}");
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn preserve_only_valid_repository_paths_and_require_matching_digest() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = crate::Store::open(tmp.path())?;
        let file = store.output_directory()?.join("shard.bin");
        let engine = Engine::new(store)?;
        let url = Url::parse("https://huggingface.co/u/r/resolve/main/weights/q4/shard.bin")?;
        let path = engine.collection_target(&file, "Qwen", &url)?;
        assert!(path.ends_with("Qwen/weights/q4/shard.bin"));
        assert!(
            engine
                .collection_target(
                    &file,
                    "Qwen",
                    &Url::parse("https://huggingface.co/u/r/resolve/main/evil%2F..%2Fx/shard.bin")?
                )
                .is_err()
        );
        let cancel = CancellationToken::new();
        let mut req = DownloadRequest::new(url, path.clone());
        assert!(!engine.collection_present(&req, &cancel).await?);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, b"verified")?;
        assert!(engine.collection_present(&req, &cancel).await.is_err());
        req.expected_sha256 = Some(crate::storage::sha256(b"verified"));
        assert!(engine.collection_present(&req, &cancel).await?);
        fs::write(path, b"modified")?;
        assert!(engine.collection_present(&req, &cancel).await.is_err());
        Ok(())
    }
}
