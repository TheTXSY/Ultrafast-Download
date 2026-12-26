use crate::{
    Discovery, Store,
    net::{checked, decoded_body, scoped_client, send, validate_url},
    storage::{atomic_write, read_bounded, read_json, sha256, write_json},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;
use url::Url;
use wasmi::{Config, Engine, Linker, Module, Store as VmStore, StoreLimits, StoreLimitsBuilder};

const MODULE_LIMIT: u64 = 4 * 1024 * 1024;
const INPUT_LIMIT: usize = 1024 * 1024;
const OUTPUT_LIMIT: usize = 128 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Plugin {
    pub name: String,
    pub sha256: String,
    pub hosts: Vec<String>,
}

pub fn install_plugin(store: &Store, manifest: Plugin, file: &Path) -> Result<()> {
    validate_name(&manifest.name)?;
    ensure!(
        !manifest.hosts.is_empty() && manifest.hosts.len() <= 16,
        "specify 1–16 allowed hosts"
    );
    ensure!(
        manifest.hosts.iter().all(|host| host.len() <= 253
            && host.contains('.')
            && host.bytes().all(|byte| byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || b".-".contains(&byte))),
        "invalid plugin host permissions"
    );
    let bytes = read_bounded(file, MODULE_LIMIT)?;
    ensure!(
        sha256(&bytes).eq_ignore_ascii_case(&manifest.sha256),
        "plugin checksum does not match"
    );
    let engine = vm_engine();
    let module = Module::new(&engine, &bytes)?;
    ensure!(
        module.imports().next().is_none(),
        "plugins may not import host capabilities"
    );
    let dir = store.root().join("plugins");
    // Commit the manifest last so interruption cannot replace the previously active module.
    atomic_write(&module_path(&dir, &manifest), &bytes)?;
    write_json(&dir.join(format!("{}.json", manifest.name)), &manifest)
}

pub(crate) async fn resolve(
    store: &Store,
    name: &str,
    url: &Url,
    allow_private: bool,
) -> Result<Discovery> {
    validate_name(name)?;
    validate_url(url, allow_private)?;
    let dir = store.root().join("plugins");
    let manifest: Plugin = read_json(&dir.join(format!("{name}.json")))?;
    ensure!(manifest.name == name, "invalid plugin manifest");
    ensure!(
        url.host_str()
            .is_some_and(|host| manifest.hosts.iter().any(|allowed| allowed == host)),
        "the page host is outside plugin permissions"
    );
    ensure!(
        manifest.sha256.len() == 64 && manifest.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid plugin checksum"
    );
    let selected = module_path(&dir, &manifest);
    let wasm = match std::fs::symlink_metadata(&selected) {
        Ok(_) => read_bounded(&selected, MODULE_LIMIT)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            read_bounded(&dir.join(format!("{name}.wasm")), MODULE_LIMIT)?
        }
        Err(error) => return Err(error.into()),
    };
    ensure!(
        sha256(&wasm).eq_ignore_ascii_case(&manifest.sha256),
        "installed plugin checksum changed"
    );
    let origin = url.origin();
    let client = scoped_client(allow_private, move |target| target.origin() == origin)?;
    let response = checked(
        send(
            client
                .get(url.clone())
                .timeout(std::time::Duration::from_secs(12)),
        )
        .await?,
    )?;
    let final_url = response.url().clone();
    ensure!(
        final_url.origin() == url.origin(),
        "plugin input redirected to another origin"
    );
    let html = decoded_body(response, INPUT_LIMIT - 4096).await?;
    let mut clean = final_url.clone();
    clean.set_query(None);
    clean.set_fragment(None);
    let input = serde_json::to_vec(
        &serde_json::json!({"url": clean, "html": String::from_utf8_lossy(&html)}),
    )?;
    ensure!(input.len() <= INPUT_LIMIT, "plugin input is too large");
    let mut result: Discovery =
        tokio::task::spawn_blocking(move || invoke(&wasm, &input)).await??;
    ensure!(
        result.assets.len() <= 128,
        "plugin returned too many assets"
    );
    let allowed = |url: &Url| {
        url.origin() == final_url.origin()
            && validate_url(url, allow_private).is_ok()
            && crate::discovery::extensions::allowed(&final_url, url.as_str()).is_some()
            && crate::discovery::official_page_handoff(url).is_none()
    };
    let mut seen = std::collections::HashSet::new();
    result.title = result
        .title
        .chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect();
    result.note = result
        .note
        .map(|s| s.chars().filter(|c| !c.is_control()).take(512).collect());
    result.assets.retain_mut(|asset| {
        asset.url.set_fragment(None);
        if let Some(audio) = &mut asset.companion_audio {
            audio.set_fragment(None);
        }
        asset.title = crate::safe_filename(&asset.title);
        if let Some(ctx) = &mut asset.context {
            ctx.detail = ctx
                .detail
                .take()
                .map(|s| s.chars().filter(|c| !c.is_control()).take(160).collect());
        }
        allowed(&asset.url)
            && asset.companion_audio.as_ref().is_none_or(allowed)
            && asset
                .sha256
                .as_ref()
                .is_none_or(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            && seen.insert((asset.url.clone(), asset.companion_audio.clone()))
    });
    Ok(result)
}

fn module_path(directory: &Path, manifest: &Plugin) -> std::path::PathBuf {
    directory.join(format!(
        "{}-{}.wasm",
        manifest.name,
        manifest.sha256.to_ascii_lowercase()
    ))
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 48
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
        "plugin names use lowercase ASCII letters, digits and hyphens"
    );
    Ok(())
}

fn vm_engine() -> Engine {
    let mut config = Config::default();
    config.consume_fuel(true);
    Engine::new(&config)
}

fn invoke(wasm: &[u8], payload: &[u8]) -> Result<Discovery> {
    let engine = vm_engine();
    let module = Module::new(&engine, wasm)?;
    ensure!(
        module.imports().next().is_none(),
        "plugins may not import host capabilities"
    );
    let limits = StoreLimitsBuilder::new()
        .memory_size(16 * 1024 * 1024)
        .memories(1)
        .tables(1)
        .table_elements(1024)
        .instances(1)
        .build();
    let mut store = VmStore::new(&engine, limits);
    store.limiter(|limits| limits);
    store.set_fuel(8_000_000)?;
    let linker = Linker::<StoreLimits>::new(&engine);
    let instance = linker
        .instantiate(&mut store, &module)?
        .ensure_no_start(&mut store)?;
    let memory = instance
        .get_memory(&store, "memory")
        .context("plugin memory is missing")?;
    let allocate = instance.get_typed_func::<i32, i32>(&store, "alloc")?;
    let resolve = instance.get_typed_func::<(i32, i32), i64>(&store, "resolve")?;
    let length = i32::try_from(payload.len())?;
    let offset = allocate.call(&mut store, length)?;
    memory.write(&mut store, usize::try_from(offset)?, payload)?;
    let packed = resolve.call(&mut store, (offset, length))? as u64;
    let position = (packed >> 32) as usize;
    let count = (packed & 0xffff_ffff) as usize;
    ensure!(
        (1..=OUTPUT_LIMIT).contains(&count),
        "invalid plugin result size"
    );
    let mut result = vec![0; count];
    memory.read(&store, position, &mut result)?;
    Ok(serde_json::from_slice(&result)?)
}
