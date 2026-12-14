use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use sloppy_protocol::{
    connection::{Connection, data_directory},
    plugin::PluginManifest,
    storage::private_json,
};

fn directory() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("SLOPPY_CLI_DATA_DIR") {
        return Ok(path.into());
    }
    Ok(data_directory()?.join("cli"))
}

fn catalog() -> Result<Value, String> {
    sloppy_protocol::installation::index(&directory()?)
}

fn save(value: &Value) -> Result<(), String> {
    let directory = directory()?;
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    private_json(&directory.join("plugins.json"), value)
}

pub fn resolve_selection(selection: &str) -> Result<String, String> {
    resolve(selection, &catalog()?)
}
pub fn installed(id: &str) -> Result<(PluginManifest, PathBuf, fs::File), String> {
    let root = directory()?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let catalog_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("plugins.lock"))
        .map_err(|e| e.to_string())?;
    catalog_lock
        .try_lock_shared()
        .map_err(|_| "Another CLI is updating plugins; try again when it finishes")?;
    let (manifest, path) = package(id, true)?;
    let lease = lease(&manifest)?;
    Ok((manifest, path, lease))
}
pub fn identity_profile(manifest: &PluginManifest) -> String {
    sloppy_protocol::installation::identity_profile(manifest)
}

fn resolve(selection: &str, catalog: &Value) -> Result<String, String> {
    let (id, version) = sloppy_protocol::plugin::split_selector(selection)?;
    let retained_default = version.is_none() && catalog["_defaults"][id].as_str().is_some();
    let key = if let Some(version) = version {
        sloppy_protocol::plugin::selector(id, version)
    } else if let Some(version) = catalog["_defaults"][id].as_str() {
        sloppy_protocol::plugin::selector(id, version)
    } else {
        let candidates = catalog
            .as_object()
            .ok_or("Invalid catalog")?
            .keys()
            .filter(|key| key.starts_with(&format!("{id}@")))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        if candidates.is_empty() {
            return Err(format!(
                "Plugin '{id}' is not installed. Install its package with `sloppy plugins install DIRECTORY` before running it."
            ));
        }
        if candidates.len() != 1 {
            return Err(format!(
                "Choose a version explicitly with {id}@VERSION or `sloppy plugins use {id}@VERSION`."
            ));
        }
        candidates.into_iter().next().expect("one version")
    };
    if catalog.get(&key).is_none() {
        return Err(if retained_default {
            format!(
                "Plugin version {key} is not installed. Its default selection was retained; install it with `sloppy plugins install DIRECTORY` or choose another default explicitly."
            )
        } else {
            format!(
                "Plugin version {key} is not installed. Install its package with `sloppy plugins install DIRECTORY` or choose an installed version."
            )
        });
    }
    Ok(key)
}
fn package(selection: &str, require_enabled: bool) -> Result<(PluginManifest, PathBuf), String> {
    let catalog = catalog()?;
    let key = resolve(selection, &catalog)?;
    if let Some(record) = catalog.get(&key) {
        if record["removed"] == true {
            return Err(format!(
                "Plugin {key} was removed. Add it again in Settings → Plugins."
            ));
        }
        if require_enabled && record["enabled"] != true {
            return Err(format!(
                "Plugin {key} is disabled locally; enable it with `sloppy plugins enable {key}`."
            ));
        }
        let directory = PathBuf::from(
            record["directory"]
                .as_str()
                .ok_or("Plugin directory missing")?,
        );
        let manifest = load(&directory)?;
        if sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version) != key {
            return Err("Installed plugin identity changed".into());
        }
        Ok((manifest, directory))
    } else {
        Err(format!("Plugin {key} is not installed"))
    }
}

pub fn lease(manifest: &PluginManifest) -> Result<fs::File, String> {
    let root = directory()?.join("leases");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let key = sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version);
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(format!("{key}.lock")))
        .map_err(|e| e.to_string())?;
    file.lock_shared().map_err(|e| e.to_string())?;
    Ok(file)
}

fn load(directory: &Path) -> Result<PluginManifest, String> {
    let value: Value = serde_json::from_slice(
        &fs::read(directory.join("plugin.json")).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("invalid plugin manifest: {error}"))?;
    if value.get("protocol_version").is_none() {
        return Err("plugin manifest is missing protocol_version; update the plugin package before running it".into());
    }
    let manifest: PluginManifest = serde_json::from_value(value)
        .map_err(|error| format!("invalid plugin manifest: {error}; update the plugin package"))?;
    manifest.validate()?;
    Ok(manifest)
}

fn copy_package(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir(destination).map_err(|error| error.to_string())?;
    for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        let target = destination.join(entry.file_name());
        if kind.is_symlink() {
            let path = entry.path();
            let link = fs::read_link(&path).map_err(|error| error.to_string())?;
            let hint = if path
                .components()
                .any(|part| part.as_os_str() == ".venv" || part.as_os_str() == "node_modules")
            {
                "This link is inside a development dependency directory. Leave .venv and node_modules out of the installable package."
            } else {
                "Include the actual file in the package instead of a symbolic link to another location."
            };
            return Err(format!(
                "cannot install plugin: {} is a symbolic link pointing to {}.\n{hint}\nFor the example plugins, run `make package` and install the resulting `build/package` directory.",
                path.display(),
                link.display()
            ));
        }
        if kind.is_dir() {
            copy_package(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target).map_err(|error| error.to_string())?;
        } else {
            return Err("plugin package contains a non-regular file".into());
        }
    }
    Ok(())
}

pub async fn command(
    connection_file: &Path,
    args: &[String],
    trust: &super::security::TrustContext,
) -> Result<(), String> {
    let root = directory()?;
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("plugins.lock"))
        .map_err(|error| error.to_string())?;
    lock.try_lock()
        .map_err(|error| format!("another CLI is updating this plugin catalog: {error}"))?;
    match args.first().map(String::as_str) {
        Some("register") if args.len() == 2 => {
            let manifest = load(Path::new(&args[1]))?;
            let connection = Connection::read(connection_file)?;
            drop(lock);
            let client = trust
                .http_client(&connection.base_url, true)
                .await
                .map_err(|e| e.to_string())?;
            super::request(
                &client,
                &connection,
                "/v1/plugins/manifest",
                serde_json::to_value(&manifest).map_err(|e| e.to_string())?,
            )
            .await?;
            println!(
                "Registered {} in this Sloppy instance; no plugin code was executed",
                sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version)
            );
        }
        Some("profile") if args.len() == 2 => {
            let (manifest, _) = package(&args[1], false)?;
            println!("{}", identity_profile(&manifest));
        }
        Some("inspect") if args.len() == 2 => {
            let manifest = load(Path::new(&args[1]))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?
            );
        }
        Some("list") if args.len() == 1 => {
            let catalog = catalog()?;
            let keys = catalog
                .as_object()
                .ok_or("Invalid catalog")?
                .keys()
                .filter(|key| key.as_str() != "_defaults")
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            for key in keys {
                if catalog[&key]["removed"] == true {
                    continue;
                }
                let (id, version) = sloppy_protocol::plugin::split_selector(&key)?;
                let selected = catalog["_defaults"][id].as_str() == version;
                let state = if let Some(record) = catalog.get(&key) {
                    if record["enabled"] == true {
                        "enabled"
                    } else {
                        "disabled"
                    }
                } else {
                    "not installed"
                };
                println!("{key} ({state}{})", if selected { ", default" } else { "" });
            }
        }
        Some("use") if args.len() == 2 => {
            let (id, version) = sloppy_protocol::plugin::split_selector(&args[1])?;
            let version = version.ok_or("Choose an exact ID@VERSION as the default")?;
            let _ = package(&args[1], false)?;
            let mut catalog = catalog()?;
            catalog["_defaults"][id] = json!(version);
            save(&catalog)?;
            println!(
                "{id}: default version {version}; existing runs and action bindings are unchanged"
            );
        }
        Some("path") if args.len() == 2 => {
            let (_, directory) = package(&args[1], false)?;
            println!("{}", directory.display());
        }
        Some("install") if args.len() == 2 => {
            let source = PathBuf::from(&args[1])
                .canonicalize()
                .map_err(|error| error.to_string())?;
            let manifest = load(&source)?;
            let exact =
                sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version);
            if catalog()?.get(&exact).is_some() {
                return Err(format!(
                    "Plugin version {exact} is already installed. Stop it and uninstall that exact version before replacing its code."
                ));
            }
            let package_root = directory()?.join("plugins");
            fs::create_dir_all(&package_root).map_err(|error| error.to_string())?;
            let destination = package_root
                .canonicalize()
                .map_err(|error| error.to_string())?
                .join(sloppy_protocol::plugin::selector(
                    &manifest.plugin.id,
                    &manifest.plugin.version,
                ));
            if destination.starts_with(&source) {
                return Err(
                    "plugin installation directory cannot be inside its source package".into(),
                );
            }
            if destination
                .try_exists()
                .map_err(|error| error.to_string())?
            {
                return Err("plugin already installed; uninstall it before replacing code".into());
            }
            let copied = copy_package(&source, &destination);
            if copied.is_err() {
                fs::remove_dir_all(&destination)
                    .map_err(|error| format!("failed package cleanup: {error}"))?;
            }
            copied?;
            let mut catalog = catalog()?;
            let selector =
                sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version);
            if catalog["_defaults"].get(&manifest.plugin.id).is_none() {
                catalog["_defaults"][&manifest.plugin.id] = json!(manifest.plugin.version);
            }
            catalog[&selector] = json!({"directory": destination, "enabled": false});
            if let Err(error) = save(&catalog) {
                fs::remove_dir_all(&destination)
                    .map_err(|cleanup| format!("{error}; package cleanup failed: {cleanup}"))?;
                return Err(error);
            }
            println!(
                "Installed {} disabled. Enabling its adapter trusts executable code running as your user.",
                selector
            );
        }
        Some("uninstall") if args.len() == 2 => {
            let (_, version) = sloppy_protocol::plugin::split_selector(&args[1])?;
            if version.is_none() {
                return Err("Uninstall requires an exact ID@VERSION".into());
            }
            let (manifest, path) = package(&args[1], false)?;
            let key =
                sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version);
            let mut catalog = catalog()?;
            if catalog.get(&key).is_none() {
                return Err("Plugin version is not installed".into());
            }
            let lease = lease(&manifest)?;
            lease.unlock().map_err(|e| e.to_string())?;
            lease.try_lock().map_err(
                |_| "This plugin version is running; stop its launcher before uninstalling it",
            )?;
            let root = directory()?
                .join("plugins")
                .canonicalize()
                .map_err(|e| e.to_string())?;
            let path = path.canonicalize().map_err(|e| e.to_string())?;
            if !path.starts_with(&root) {
                return Err("Refusing to remove a plugin outside managed installations".into());
            }
            let retired = root.join(format!(".removing-{}", uuid::Uuid::new_v4()));
            fs::rename(&path, &retired).map_err(|e| e.to_string())?;
            catalog
                .as_object_mut()
                .ok_or("Invalid catalog")?
                .remove(&key);
            if let Err(error) = save(&catalog) {
                fs::rename(&retired, &path)
                    .map_err(|restore| format!("{error}; restore failed: {restore}"))?;
                return Err(error);
            }
            fs::remove_dir_all(retired).map_err(|e| e.to_string())?;
            println!(
                "Uninstalled {key}; saved action assignments and default selections were retained"
            );
        }
        Some(operation @ ("enable" | "disable")) if args.len() == 2 => {
            let mut catalog = catalog()?;
            let id = resolve(&args[1], &catalog)?;
            let record = catalog
                .get_mut(&id)
                .ok_or("Plugin version is not installed")?;
            record["enabled"] = json!(operation == "enable");
            let manifest = load(Path::new(
                record["directory"]
                    .as_str()
                    .ok_or("Plugin directory missing")?,
            ))?;
            save(&catalog)?;
            drop(lock);
            let mirrored = async {
                let connection = Connection::read(connection_file)?;
                let client = trust
                    .http_client(&connection.base_url, true)
                    .await
                    .map_err(|error| error.to_string())?;
                super::register_descriptor(&client, &connection, &manifest).await?;
                super::request(
                    &client,
                    &connection,
                    &format!("/v1/plugins/{id}/enabled"),
                    json!({"enabled": operation == "enable"}),
                )
                .await?;
                if operation == "enable" {
                    let version_identity = super::security::TrustContext::new(
                        &identity_profile(&manifest),
                        &format!("{} {}", manifest.plugin.name, manifest.plugin.version),
                    )?;
                    version_identity.inherit_service_pin(trust, &connection.base_url)?;
                }
                Ok::<(), String>(())
            }
            .await;
            if let Err(error) = mirrored {
                eprintln!(
                    "sloppy: warning: {id} was {operation}d locally, but its Sloppy service setting could not be confirmed. {error}\nAfter fixing the service connection, run `sloppy plugins {operation} {id}` again."
                );
                println!("{id}: {operation}d locally; service update unconfirmed");
                return Ok(());
            }
            println!("{id}: {operation}d");
        }
        _ => {
            return Err(
                "usage: sloppy plugins list|inspect DIRECTORY|register DIRECTORY|profile ID[@VERSION]|path ID[@VERSION]|install DIRECTORY|use ID@VERSION|enable ID[@VERSION]|disable ID[@VERSION]|uninstall ID@VERSION".into(),
            );
        }
    }
    Ok(())
}
