//! Keep an immutable package available until its last terminal launcher exits.
use super::*;

impl Manager {
    pub(super) fn collect_retired(&self) -> Result<(), String> {
        let file = self.root.join("retired-plugin-installations.json");
        if !file.exists() {
            return Ok(());
        }
        let _lock = installation::lock(&self.installation_directory(), true)?;
        let entries: Vec<Value> =
            serde_json::from_slice(&fs::read(&file).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        let managed = self.installation_directory().join("plugins");
        let mut retained = Vec::new();
        for entry in &entries {
            let path = PathBuf::from(
                entry["directory"]
                    .as_str()
                    .ok_or("Retired plugin path missing")?,
            );
            let relative = path
                .strip_prefix(&managed)
                .map_err(|_| "Retired plugin path escapes installations")?;
            sloppy_protocol::setup::relative_path(&relative.to_string_lossy())?;
            if !path.exists() {
                continue;
            }
            if !path
                .canonicalize()
                .map_err(|e| e.to_string())?
                .starts_with(managed.canonicalize().map_err(|e| e.to_string())?)
            {
                return Err("Retired plugin path escapes installations".into());
            }
            let manifest = installation::load(&path)?;
            if entry["selector"]
                != sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version)
            {
                return Err("Retired plugin identity changed".into());
            }
            match installation::lease(&self.installation_directory(), &manifest, true) {
                Ok(_lease) => fs::remove_dir_all(&path).map_err(|e| e.to_string())?,
                Err(error) if error == installation::PLUGIN_RUNNING => retained.push(entry.clone()),
                Err(error) => return Err(error),
            }
        }
        if retained != entries {
            private_json(&file, &retained)?;
        }
        Ok(())
    }
}
