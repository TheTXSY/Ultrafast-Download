use crate::{
    Store,
    storage::hash_file,
    storage::{read_bounded, read_json, write_json},
};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Debug, Deserialize, Serialize)]
pub struct UpdateManifest {
    pub version: String,
    pub build: u64,
    pub os: String,
    pub arch: String,
    pub artifact: Url,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Deserialize, Serialize)]
struct VerifiedBuild {
    build: u64,
    sha256: String,
}

/// Verify a manifest from a trusted release signer and the exact bytes of its artifact.
pub async fn verify_update(
    store: &Store,
    manifest: &Path,
    signature: &Path,
    artifact: &Path,
) -> Result<UpdateManifest> {
    let key = read_bounded(&store.root().join("trust").join("update.pub"), 128)
        .context("install the trusted Ed25519 public key in UFD Files/trust/update.pub")?;
    let key: [u8; 32] = hex::decode(std::str::from_utf8(&key)?.trim())?
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected a 32-byte Ed25519 public key"))?;
    let signature = read_bounded(signature, 256)?;
    let signature =
        Signature::try_from(hex::decode(std::str::from_utf8(&signature)?.trim())?.as_slice())?;
    let manifest_bytes = read_bounded(manifest, 64 * 1024)?;
    VerifyingKey::from_bytes(&key)?.verify_strict(&manifest_bytes, &signature)?;
    let manifest: UpdateManifest = serde_json::from_slice(&manifest_bytes)?;
    ensure!(
        manifest.os == std::env::consts::OS && manifest.arch == std::env::consts::ARCH,
        "update targets another system"
    );
    ensure!(
        manifest.artifact.scheme() == "https" && manifest.artifact.has_host(),
        "updates require an HTTPS artifact URL"
    );
    ensure!(
        manifest.build > 0 && manifest.bytes > 0,
        "invalid build number or file length"
    );
    let state = store.root().join("trust").join("update-state.json");
    let _lock = store.task_lock(&crate::storage::sha256(b"UFD release verification"))?;
    if state.exists() {
        let verified = read_json::<VerifiedBuild>(&state)?;
        ensure!(
            manifest.build > verified.build
                || (manifest.build == verified.build
                    && manifest.sha256.eq_ignore_ascii_case(&verified.sha256)),
            "update rollback or same-build substitution detected"
        );
    }
    ensure!(
        std::fs::metadata(artifact)?.len() == manifest.bytes,
        "update artifact has the wrong length"
    );
    let actual = hash_file(artifact, &CancellationToken::new()).await?;
    ensure!(
        actual.eq_ignore_ascii_case(&manifest.sha256),
        "update artifact SHA-256 mismatch"
    );
    write_json(
        &state,
        &VerifiedBuild {
            build: manifest.build,
            sha256: actual,
        },
    )?;
    Ok(manifest)
}
