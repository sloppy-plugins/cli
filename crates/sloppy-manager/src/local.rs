use super::*;
use crate::transaction::commit_with_extra_root;
use engine::FileChange;
use sha2::{Digest, Sha256};
use sloppy_protocol::{
    installation,
    plugin::{PluginManifest, selector, split_selector},
};

impl PluginHost {
    pub(crate) fn plugin_command(&mut self, body: &Value) -> Result<Value, String> {
        let id = || {
            serde_json::from_value::<Uuid>(body["id"].clone())
                .map_err(|_| "Plugin operation ID is missing or invalid".to_owned())
        };
        match body["op"].as_str().ok_or("Plugin command missing")? {
            "plugins_configure" => {
                self.plugin_manager.configure(
                    body["default_catalogue"]
                        .as_str()
                        .unwrap_or(sloppy_protocol::catalogue::PRODUCTION_URL),
                )?;
                self.plugin_manager.snapshot()
            }
            "plugins_snapshot" => self.plugin_manager.snapshot(),
            "plugins_poll" => self
                .plugin_manager
                .poll(body["signature"].as_str().unwrap_or("")),
            "plugins_refresh" => Ok(json!({"id":self.plugin_manager.refresh(None)?})),
            "plugins_add_catalogue" => Ok(
                json!({"id":self.plugin_manager.refresh(Some(body["url"].as_str().ok_or("Enter a catalogue repository URL")?))?}),
            ),
            "plugins_remove_catalogue" => {
                self.plugin_manager.remove_source(id()?)?;
                self.plugin_manager.snapshot()
            }
            "plugins_prepare_local" => {
                let path =
                    PathBuf::from(body["directory"].as_str().ok_or("Choose a plugin folder")?);
                if !path.is_absolute() {
                    return Err("Choose an absolute plugin folder path".into());
                }
                Ok(json!({"id":self.plugin_manager.prepare_local(path)?}))
            }
            "plugins_prepare_existing" => Ok(
                json!({"id":self.plugin_manager.prepare_existing(body["selector"].as_str().ok_or("Choose an installed version")?)?}),
            ),
            "plugins_prepare_release" => Ok(
                json!({"id":self.plugin_manager.prepare_release(id()?,body["plugin_id"].as_str().ok_or("Plugin ID missing")?,body["version"].as_str().ok_or("Choose a version")?)?}),
            ),
            "plugins_cancel" => {
                self.plugin_manager.cancel(id()?)?;
                self.plugin_manager.snapshot()
            }

            "plugins_set_default" => {
                let selection = body["selector"].as_str().ok_or("Choose a plugin version")?;
                let (id, version) = split_selector(selection)?;
                let version = version.ok_or("Choose an exact version")?;
                let cli = self.plugin_manager.installation_directory();
                let _lock = installation::lock(&cli, false)?;
                let mut index = installation::index(&cli)?;
                if index.get(selection).is_none() {
                    return Err("This version is not installed".into());
                }
                index["_defaults"][id] = json!(version);
                installation::save_index(&cli, &index)?;
                drop(_lock);
                self.plugin_manager.snapshot()
            }
            "plugins_set_enabled" => {
                self.set_installed_enabled(
                    body["selector"].as_str().ok_or("Plugin version missing")?,
                    body["enabled"].as_bool().ok_or("Enablement missing")?,
                )?;
                self.plugin_manager.snapshot()
            }
            _ => Err("Unknown plugin-management command".into()),
        }
    }
    fn installed_path(&self, index: &Value, selection: &str) -> Result<PathBuf, String> {
        if let Some(record) = index.get(selection).filter(|r| r["removed"] != true) {
            return Ok(PathBuf::from(
                record["directory"]
                    .as_str()
                    .ok_or("Installed plugin directory missing")?,
            ));
        }
        Err("This plugin version is no longer installed".into())
    }
    pub fn plugin_fingerprint(&self, manifest: &PluginManifest) -> Result<String, String> {
        let root = self.plugin_manager.root();
        sloppy_security::Identity::load_or_create(
            &root
                .join("identities")
                .join(installation::identity_profile(manifest)),
            "Sloppy plugin",
        )?
        .fingerprint()
    }
    fn set_installed_enabled(&self, selection: &str, enabled: bool) -> Result<(), String> {
        if !enabled {
            self.plugin_manager.stop_plugin(selection)?;
        }
        let cli = self.plugin_manager.installation_directory();
        let _lock = installation::lock(&cli, false)?;
        let mut index = installation::index(&cli)?;
        self.installed_path(&index, selection)?;
        index[selection]["enabled"] = json!(enabled);
        installation::save_index(&cli, &index)
    }
    pub(crate) fn plugin_change(&mut self, body: &Value, publish: bool) -> Result<Value, String> {
        let root = self.plugin_manager.root().to_owned();
        let cli = self.plugin_manager.installation_directory();
        let _lock = installation::lock(&cli, !publish)?;
        let index = installation::index(&cli)?;
        let job_id = body
            .get("job_id")
            .and_then(Value::as_str)
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| "Invalid installation job")?;
        let prepared = job_id
            .map(|id| self.plugin_manager.prepared(id))
            .transpose()?;
        let from = body["from"].as_str();
        if from.is_none()
            && prepared.as_ref().is_some_and(|p| {
                !p.existing
                    && index
                        .get(selector(&p.manifest.plugin.id, &p.manifest.plugin.version))
                        .is_some_and(|r| r["removed"] != true)
            })
        {
            return Err("This version is already installed. Choose Load Local again to review a reload, or select another version.".into());
        }
        if from.is_none() && prepared.is_none() {
            return Err("Choose a plugin to install or remove".into());
        }
        let source = from
            .map(|key| {
                self.installed_path(&index, key)
                    .and_then(|p| installation::load(&p).map(|m| (key.to_owned(), p, m)))
            })
            .transpose()?;
        let mut running = false;
        let _lease = source
            .as_ref()
            .map(|(_, _, m)| match installation::lease(&cli, m, true) {
                Ok(lease) => Ok(Some(lease)),
                Err(error) if error == installation::PLUGIN_RUNNING => {
                    running = true;
                    Ok(None)
                }
                Err(error) => Err(error),
            })
            .transpose()?
            .flatten();
        let force = body["force_disconnect"] == true;
        let target = prepared.as_ref().map(|p| &p.manifest);
        if let (Some((_, _, old)), Some(new)) = (&source, target) {
            if old.plugin.id != new.plugin.id {
                return Err("A replacement must have the same plugin ID".into());
            }
            if old.plugin.version == new.plugin.version
                && prepared
                    .as_ref()
                    .is_none_or(|p| p.existing || p.source["kind"] != "local")
            {
                return Err("This version is already installed. Choose another version, or remove the old copy before loading changed source.".into());
            }
        }
        let blocked = running;
        let can_force = source.as_ref().is_none_or(|(_, _, old)| {
            target.is_none_or(|new| old.plugin.version != new.plugin.version)
        });
        if publish && blocked && (!force || !can_force) {
            return Err("This plugin version is still in use. Close its launchers before reloading the same version.".into());
        }
        let mut next_index = index.clone();
        if let Some((key, path, old)) = &source {
            next_index
                .as_object_mut()
                .ok_or("Invalid plugin index")?
                .remove(key);
            if next_index["_defaults"][&old.plugin.id] == old.plugin.version {
                if let Some(new) = target {
                    next_index["_defaults"][&old.plugin.id] = json!(new.plugin.version);
                } else {
                    let latest = next_index
                        .as_object()
                        .ok_or("Invalid index")?
                        .iter()
                        .filter(|(key, r)| {
                            key.starts_with(&format!("{}@", old.plugin.id)) && r["removed"] != true
                        })
                        .filter_map(|(key, _)| {
                            split_selector(key)
                                .ok()
                                .and_then(|(_, v)| v.map(String::from))
                        })
                        .max_by_key(|v| semver::Version::parse(v).ok());
                    if let Some(version) = latest {
                        next_index["_defaults"][&old.plugin.id] = json!(version);
                    } else {
                        next_index["_defaults"]
                            .as_object_mut()
                            .ok_or("Invalid defaults")?
                            .remove(&old.plugin.id);
                    }
                }
            }
            let _ = path;
        }
        if let Some(p) = &prepared {
            let key = selector(&p.manifest.plugin.id, &p.manifest.plugin.version);
            let source_enabled = source
                .as_ref()
                .is_none_or(|(key, _, _)| index[key]["enabled"] != false);
            if !p.existing {
                next_index[&key] = json!({"directory":p.directory,"enabled":source_enabled,"source":p.source,"resolved_interpreter":p.interpreter});
            } else {
                if next_index.get(&key).is_none() {
                    next_index[&key] = json!({"directory":p.directory,"enabled":true});
                }
                if source.is_some() {
                    next_index[&key]["enabled"] =
                        json!(next_index[&key]["enabled"] == true || source_enabled);
                }
            }
            if next_index["_defaults"].get(&p.manifest.plugin.id).is_none() {
                next_index["_defaults"][&p.manifest.plugin.id] = json!(p.manifest.plugin.version);
            }
        }
        let token = Sha256::digest(
            serde_json::to_vec(&json!({"index":index,"from":from,"prepared":prepared}))
                .map_err(|e| e.to_string())?,
        )
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
        if publish {
            if body["token"] != token {
                return Err("The plugin installation changed. Review it again.".into());
            }
            let mut changes = vec![file_change(
                cli.join("plugins.json"),
                Some(next_index.clone()),
            )?];
            if running
                && let Some((key, path, _)) = &source
                && path.starts_with(cli.join("plugins"))
            {
                let file = root.join("retired-plugin-installations.json");
                let mut retired: Vec<Value> = if file.exists() {
                    serde_json::from_slice(&fs::read(&file).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?
                } else {
                    vec![]
                };
                retired.push(json!({"selector":key,"directory":path}));
                changes.push(file_change(file, Some(json!(retired)))?);
            }
            commit_with_extra_root(
                self.config
                    .connection_file
                    .parent()
                    .ok_or("Control directory missing")?,
                &root,
                Some(&cli),
                changes,
            )?;
            if let Some(id) = job_id {
                self.plugin_manager.complete(id);
            }
            if let Some(p) = &prepared {
                let marker = p.directory.join(".sloppy-preparing");
                if marker.exists() {
                    fs::remove_file(marker).map_err(|e| e.to_string())?;
                }
            }
            if let Some((key, path, _)) = &source {
                self.plugin_manager.stop_plugin(key)?;
                if !running
                    && path.starts_with(cli.join("plugins"))
                    && prepared.as_ref().is_none_or(|p| p.directory != *path)
                    && path.exists()
                {
                    fs::remove_dir_all(path).map_err(|e| {
                        format!("Plugin change saved, but old files could not be removed: {e}")
                    })?;
                }
            }
        }
        Ok(
            json!({"token":token,"from":from,"target":target,"blocked_by_sessions":blocked,"can_force_disconnect":can_force,
            "merge":prepared.as_ref().is_some_and(|p|p.existing),"default_version":target.and_then(|m|next_index["_defaults"][&m.plugin.id].as_str())}),
        )
    }
}
fn file_change(path: PathBuf, after: Option<Value>) -> Result<FileChange, String> {
    let before = if path.exists() {
        Some(
            serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    Ok(FileChange {
        path,
        before,
        after,
    })
}
