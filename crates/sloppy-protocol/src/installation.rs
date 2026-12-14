//! Shared installation layout and leases used by the UI and terminal launcher.
use crate::{plugin::PluginManifest, storage::private_json};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const PLUGIN_RUNNING: &str =
    "This plugin version is running. Close its sessions before updating or removing it.";

pub fn identity_profile(manifest: &PluginManifest) -> String {
    identity_profile_for(&manifest.plugin.id, &manifest.plugin.version)
}
pub fn identity_profile_for(id: &str, version: &str) -> String {
    let digest = Sha256::digest(crate::plugin::selector(id, version).as_bytes());
    let suffix = digest[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    format!("plugin-{id}-{suffix}")
}
pub fn load(directory: &Path) -> Result<PluginManifest, String> {
    let metadata = fs::symlink_metadata(directory.join("plugin.json"))
        .map_err(|e| format!("Cannot read plugin.json: {e}"))?;
    if !metadata.file_type().is_file() {
        return Err("plugin.json must be a regular file, not a symbolic link".into());
    }
    if metadata.len() > 1_048_576 {
        return Err("Plugin manifest exceeds the 1 MB limit".into());
    }
    let result: PluginManifest = serde_json::from_slice(
        &fs::read(directory.join("plugin.json"))
            .map_err(|e| format!("Cannot read plugin.json: {e}"))?,
    )
    .map_err(|e| {
        if e.to_string().contains("protocol_version") {
            format!("Invalid plugin manifest: {e}; update the plugin to declare its required protocol_version")
        } else { format!("Invalid plugin manifest: {e}") }
    })?;
    result.validate()?;
    Ok(result)
}
pub fn index(directory: &Path) -> Result<Value, String> {
    let file = directory.join("plugins.json");
    let old: Value = if file.exists() {
        serde_json::from_slice(&fs::read(file).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?
    } else {
        json!({})
    };
    let entries = old.as_object().ok_or("Invalid plugin installation index")?;
    let mut next = json!({"_defaults":old.get("_defaults").cloned().unwrap_or(json!({}))});
    if !next["_defaults"].is_object() {
        return Err("Invalid plugin defaults".into());
    }
    for (key, record) in entries.iter().filter(|(k, _)| !k.starts_with('_')) {
        // Retire legacy application-bundled entries, keeping genuine private
        // installations even if an older app marked their record as builtin.
        if record["builtin"] == true
            && !record["directory"]
                .as_str()
                .is_some_and(|p| Path::new(p).starts_with(directory.join("plugins")))
        {
            continue;
        }
        let manifest = load(Path::new(
            record["directory"]
                .as_str()
                .ok_or("Plugin path is missing")?,
        ))?;
        let selection = crate::plugin::selector(&manifest.plugin.id, &manifest.plugin.version);
        if key != &selection && key != &manifest.plugin.id {
            return Err("Installed plugin identity changed".into());
        }
        if key == &manifest.plugin.id && next["_defaults"].get(&manifest.plugin.id).is_none() {
            next["_defaults"][&manifest.plugin.id] = json!(manifest.plugin.version);
        }
        if next.get(&selection).is_some() {
            return Err("Duplicate installed version".into());
        }
        let mut installed = record.clone();
        if let Some(fields) = installed.as_object_mut() {
            fields.remove("builtin");
        }
        next[selection] = installed;
    }
    Ok(next)
}
pub fn save_index(directory: &Path, value: &Value) -> Result<(), String> {
    private_json(&directory.join("plugins.json"), value)
}
pub fn lock(directory: &Path, shared: bool) -> Result<fs::File, String> {
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("plugins.lock"))
        .map_err(|e| e.to_string())?;
    let started = std::time::Instant::now();
    loop {
        if (if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        })
        .is_ok()
        {
            break;
        }
        if started.elapsed() > std::time::Duration::from_millis(200) {
            return Err(
                "Another plugin installation is changing. Try again when it finishes.".into(),
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(file)
}
pub fn lease(
    directory: &Path,
    manifest: &PluginManifest,
    exclusive: bool,
) -> Result<fs::File, String> {
    fs::create_dir_all(directory.join("leases")).map_err(|e| e.to_string())?;
    let key = crate::plugin::selector(&manifest.plugin.id, &manifest.plugin.version);
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("leases").join(format!("{key}.lock")))
        .map_err(|e| e.to_string())?;
    if exclusive {
        file.try_lock()
    } else {
        file.try_lock_shared()
    }
    .map_err(|_| PLUGIN_RUNNING)?;
    Ok(file)
}
pub fn root(service_directory: &Path) -> PathBuf {
    service_directory.join("cli")
}
