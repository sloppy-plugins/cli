//! External CLI/companion orchestration. This module is absent from the receiver.
use super::*;
use sloppy_protocol::{installation, plugin::PluginManifest};

fn empty_actions() -> Value {
    json!({"schema_version":1,"revision":0,"root":"00000000-0000-4000-8000-000000000001","bindings":{},"nodes":{"00000000-0000-4000-8000-000000000001":{"kind":"menu","title":"Actions","children":[]}},"dots":[null,null,null,null]})
}
impl PluginHost {
    /// Management state is shared, but each process has its own control host.
    /// There is no second network server and no access to Sloppy's container.
    pub fn new(root: PathBuf, connection_file: PathBuf) -> Result<Self, String> {
        let installations = std::env::var_os("SLOPPY_CLI_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| installation::root(&root));
        if !root.is_absolute() || !connection_file.is_absolute() || !installations.is_absolute() {
            return Err("Management, connection and CLI data paths must be absolute".into());
        }
        let hosts = root.join("management-hosts");
        fs::create_dir_all(&hosts).map_err(|e| e.to_string())?;
        let index_lock = installation::lock(&installations, false)?;
        for entry in fs::read_dir(&hosts).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                continue;
            }
            let path = entry.path();
            let lock = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path.join("service.lock"))
                .map_err(|e| e.to_string())?;
            if lock.try_lock().is_ok() {
                crate::transaction::recover_with_extra_root(&path, &root, Some(&installations))?;
                drop(lock);
                fs::remove_dir_all(path).map_err(|e| e.to_string())?;
            }
        }
        let control = hosts.join(Uuid::new_v4().to_string());
        fs::create_dir_all(&control).map_err(|e| e.to_string())?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(control.join("service.lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock()
            .map_err(|e| format!("Management host is already running: {e}"))?;
        let mut plugin_manager = engine::Manager::new(&root)?;
        plugin_manager.set_installation_directory(installations);
        let service = Self {
            plugin_manager,
            runtime: tokio::runtime::Runtime::new().map_err(|e| e.to_string())?,
            config: HostConfig {
                connection_file: control.join("connection.json"),
            },
            management_remote: Some(connection_file),
            _instance_lock: lock,
        };
        drop(index_lock);
        Ok(service)
    }
    fn remote(&self, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let file = self
            .management_remote
            .as_ref()
            .ok_or("Not a management host")?;
        let root = self.plugin_manager.root();
        let trust = sloppy_security::client::TrustContext::in_directory("cli", "Sloppy CLI", root)?;
        let connection = Connection::read(file).map_err(|_| {
            "Sloppy is not paired. Run `sloppy pair` in Terminal, then retry.".to_owned()
        })?;
        self.runtime.block_on(async {
            let client = trust
                .http_client(&connection.base_url, true)
                .await
                .map_err(|e| e.to_string())?;
            let mut connection = connection;
            let send = |connection: &Connection| {
                let request = if let Some(body) = body {
                    client
                        .post(format!("{}{path}", connection.base_url))
                        .json(body)
                } else {
                    client.get(format!("{}{path}", connection.base_url))
                };
                request
                    .bearer_auth(&connection.token)
                    .timeout(std::time::Duration::from_secs(5))
            };
            let mut response = send(&connection)
                .send()
                .await
                .map_err(|e| format!("Cannot reach paired Sloppy: {}", e.without_url()))?;
            // Restarting the receiver rotates its discovery token. A previously
            // approved client can refresh it over the same pinned mTLS channel.
            if response.status() == StatusCode::UNAUTHORIZED {
                let pair = client
                    .post(format!("{}/v1/pair", connection.base_url))
                    .timeout(std::time::Duration::from_secs(5))
                    .send()
                    .await
                    .map_err(|e| e.without_url().to_string())?;
                if !pair.status().is_success() {
                    return Err(
                        "The CLI is no longer approved in Sloppy. Run `sloppy pair` again.".into(),
                    );
                }
                let endpoint = connection.base_url.clone();
                connection = pair.json().await.map_err(|e| e.to_string())?;
                connection.base_url = endpoint;
                Connection::parse(&serde_json::to_vec(&connection).map_err(|e| e.to_string())?)?;
                private_json(file, &connection)?;
                response = send(&connection)
                    .send()
                    .await
                    .map_err(|e| e.without_url().to_string())?;
            }
            let status = response.status();
            let value: Value = response.json().await.map_err(|e| e.to_string())?;
            if !status.is_success() {
                return Err(value["error"]
                    .as_str()
                    .unwrap_or("Sloppy rejected the registration")
                    .into());
            }
            Ok(value)
        })
    }
    fn pending_file(&self) -> PathBuf {
        self.plugin_manager
            .root()
            .join("pending-plugin-registrations.json")
    }
    fn pending(&self) -> Result<Vec<Value>, String> {
        match fs::read(self.pending_file()) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("Cannot read pending registrations: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn queue(&self, request: Value) -> Result<String, String> {
        let _lock = installation::lock(&self.plugin_manager.installation_directory(), false)?;
        let mut pending = self.pending()?;
        let id = Uuid::new_v4().to_string();
        pending.push(json!({"id":id,"request":request}));
        private_json(&self.pending_file(), &pending)?;
        Ok(id)
    }
    fn finish_registration(&self, id: &str) -> Result<(), String> {
        let _lock = installation::lock(&self.plugin_manager.installation_directory(), false)?;
        let mut pending = self.pending()?;
        pending.retain(|p| p["id"] != id);
        private_json(&self.pending_file(), &pending)
    }
    fn registration_request(&self, body: &Value) -> Result<Value, String> {
        let mut request = json!({"current_actions":body["current_actions"],"force_disconnect":body["force_disconnect"] == true});
        if let Some(id) = body["job_id"].as_str() {
            let prepared = self
                .plugin_manager
                .prepared(Uuid::parse_str(id).map_err(|e| e.to_string())?)?;
            request["fingerprint"] = json!(self.plugin_fingerprint(&prepared.manifest)?);
            request["manifest"] = json!(prepared.manifest);
        }
        if let Some(from) = body["from"].as_str() {
            let index = installation::index(&self.plugin_manager.installation_directory())?;
            let manifest = installation::load(&PathBuf::from(
                index[from]["directory"]
                    .as_str()
                    .ok_or("Source version is no longer installed")?,
            ))?;
            request["from"] = json!(from);
            request["from_fingerprint"] = json!(self.plugin_fingerprint(&manifest)?);
            let enabled = index[from]["enabled"] != false;
            let target_enabled = request["manifest"]["plugin"]["id"]
                .as_str()
                .zip(request["manifest"]["plugin"]["version"].as_str())
                .is_some_and(|(id, v)| {
                    index[sloppy_protocol::plugin::selector(id, v)]["enabled"] == true
                });
            request["enabled"] = json!(enabled || target_enabled);
        }
        Ok(request)
    }
    pub fn command(&mut self, body: Value) -> Result<Value, String> {
        let op = body["op"].as_str().ok_or("Management command missing")?;
        match op {
            "manager_actions" => match self.remote("/v1/registrations", None) {
                Ok(snapshot) => Ok(snapshot["actions"].clone()),
                Err(_) => Ok(empty_actions()), // New installation works offline; replacements require a live plan below.
            },
            "manager_sync" => {
                let pending = self.pending()?;
                let Some(entry) = pending.first() else {
                    return Ok(json!({"pending":0}));
                };
                let mut request = entry["request"].clone();
                let index = installation::index(&self.plugin_manager.installation_directory())?;
                let manifest = &request["manifest"];
                let target_key = manifest["plugin"]["id"]
                    .as_str()
                    .zip(manifest["plugin"]["version"].as_str())
                    .map(|(id, v)| sloppy_protocol::plugin::selector(id, v));
                let target_present = if let Some(key) = &target_key {
                    index[key]["directory"].as_str().is_some_and(|p| {
                        installation::load(&PathBuf::from(p))
                            .is_ok_and(|m| serde_json::to_value(m).ok().as_ref() == Some(manifest))
                    })
                } else {
                    true
                };
                let source_removed = request["from"].as_str().is_none_or(|key| {
                    target_key.as_deref() == Some(key) || index.get(key).is_none()
                });
                if !target_present || !source_removed {
                    self.finish_registration(
                        entry["id"].as_str().ok_or("Invalid pending registration")?,
                    )?;
                    return Ok(
                        json!({"pending":pending.len()-1,"completed":true,"discarded_unpublished":true}),
                    );
                }
                request["current_actions"] =
                    self.remote("/v1/registrations", None)?["actions"].clone();
                let plan = self.remote("/v1/registrations/plan", Some(&request))?;
                if body["confirm_token"] != plan["token"] {
                    return Ok(json!({"pending":pending.len(),"id":entry["id"],"plan":plan}));
                }
                if body["id"] != entry["id"] {
                    return Err("Pending registration changed. Review it again.".into());
                }
                request["token"] = plan["token"].clone();
                request["force_disconnect"] = json!(body["force_disconnect"] == true);
                self.remote("/v1/registrations/commit", Some(&request))?;
                self.finish_registration(
                    entry["id"].as_str().ok_or("Invalid pending registration")?,
                )?;
                Ok(json!({"pending":pending.len()-1,"completed":true}))
            }
            "plugins_change_plan" | "plugins_commit" => {
                if body["from"].is_string() && !self.pending()?.is_empty() {
                    return Err(
                        "Synchronize pending registrations before replacing or removing a plugin."
                            .into(),
                    );
                }
                let mut local = body.clone();
                local["current_actions"] = empty_actions();
                let local_plan = self.plugin_change(&local, false)?;
                let mut registration = self.registration_request(&body)?;
                let remote_plan = self.remote("/v1/registrations/plan", Some(&registration));
                if body["from"].is_string() && remote_plan.is_err() {
                    return Err(format!(
                        "Sloppy must be connected to review affected Actions before replacing or removing a plugin. {}",
                        remote_plan.err().unwrap_or_default()
                    ));
                }
                let remote_plan = remote_plan.ok();
                let mut plan = remote_plan.clone().unwrap_or_else(|| json!({"actions":body["current_actions"],"kept":[],"removed":[],"registration_pending":true}));
                plan["merge"] = local_plan["merge"].clone();
                plan["blocked_by_sessions"] = json!(
                    local_plan["blocked_by_sessions"] == true
                        || plan["blocked_by_sessions"] == true
                );
                plan["can_force_disconnect"] = local_plan["can_force_disconnect"].clone();
                // Both installation and receiver revisions participate in review.
                let token = json!({"local":local_plan["token"],"remote":remote_plan.as_ref().map(|p| p["token"].clone())});
                plan["token"] = token.clone();
                if op == "plugins_change_plan" {
                    return Ok(plan);
                }
                if body["token"] != token {
                    return Err("Plugin or receiver state changed. Review the change again.".into());
                }
                local["token"] = local_plan["token"].clone();
                if let Some(p) = &remote_plan {
                    registration["token"] = p["token"].clone();
                }
                // Journal intent before publication. A crash or network failure
                // leaves a visible retry, never a silently forgotten registration.
                let id = self.queue(registration.clone())?;
                if let Err(error) = self.plugin_change(&local, true) {
                    self.finish_registration(&id)?;
                    return Err(error);
                }
                if remote_plan.is_some()
                    && self
                        .remote("/v1/registrations/commit", Some(&registration))
                        .is_ok()
                {
                    self.finish_registration(&id)?;
                }
                plan["registration_pending"] = json!(self.pending()?.iter().any(|e| e["id"] == id));
                Ok(plan)
            }
            "plugins_set_enabled" => {
                let key = body["selector"].as_str().ok_or("Plugin version missing")?;
                let index = installation::index(&self.plugin_manager.installation_directory())?;
                let manifest: PluginManifest = installation::load(&PathBuf::from(
                    index[key]["directory"]
                        .as_str()
                        .ok_or("Plugin is not installed")?,
                ))?;
                let desired = body["enabled"]
                    .as_bool()
                    .ok_or("Enablement must be a boolean")?;
                if index[key]["enabled"] == desired {
                    return self.plugin_manager.snapshot();
                }
                let mut registration = json!({"manifest":manifest,"fingerprint":self.plugin_fingerprint(&manifest)?,"enabled":desired});
                let plan = self
                    .remote("/v1/registrations", None)
                    .and_then(|snapshot| {
                        registration["current_actions"] = snapshot["actions"].clone();
                        self.remote("/v1/registrations/plan", Some(&registration))
                    })
                    .ok();
                if let Some(plan) = &plan {
                    registration["token"] = plan["token"].clone();
                }
                let id = self.queue(registration.clone())?;
                if let Err(error) = self.plugin_command(&body) {
                    self.finish_registration(&id)?;
                    return Err(error);
                }
                if plan.is_some()
                    && self
                        .remote("/v1/registrations/commit", Some(&registration))
                        .is_ok()
                {
                    self.finish_registration(&id)?;
                }
                let mut snapshot = self.plugin_manager.snapshot()?;
                snapshot["pending_registrations"] = json!(self.pending()?.len());
                Ok(snapshot)
            }
            "plugins_stop" => {
                let selection = body["selector"].as_str().ok_or("Choose a plugin version")?;
                let index = installation::index(&self.plugin_manager.installation_directory())?;
                let manifest = installation::load(&PathBuf::from(
                    index[selection]["directory"]
                        .as_str()
                        .ok_or("Plugin is not installed")?,
                ))?;
                self.plugin_manager.stop_plugin(selection)?;
                self.remote("/v1/registrations/stop",Some(&json!({"selector":selection,"fingerprint":self.plugin_fingerprint(&manifest)?})))?;
                self.plugin_manager.snapshot()
            }
            "plugins_start" => {
                let remote = self.remote("/v1/registrations", None)?;
                if !self.pending()?.is_empty() {
                    return Err(
                        "Synchronize pending registrations before starting background plugins."
                            .into(),
                    );
                }
                let key = body["selector"].as_str().ok_or("Choose a plugin version")?;
                let index = installation::index(&self.plugin_manager.installation_directory())?;
                let manifest = installation::load(&PathBuf::from(
                    index[key]["directory"]
                        .as_str()
                        .ok_or("Plugin is not installed")?,
                ))?;
                let trust = sloppy_security::client::TrustContext::in_directory(
                    "cli",
                    "Sloppy CLI",
                    self.plugin_manager.root(),
                )?;
                sloppy_security::client::TrustContext::in_directory(
                    &installation::identity_profile(&manifest),
                    "Sloppy plugin",
                    self.plugin_manager.root(),
                )?
                .inherit_service_pin(
                    &trust,
                    &Connection::read(self.management_remote.as_ref().ok_or("Pair Sloppy first")?)?
                        .base_url,
                )?;
                if remote["providers"].as_array().is_some_and(|providers| {
                    providers.iter().any(|p| {
                        p["online"] == true
                            && p["plugin_id"] == manifest.plugin.id
                            && p["plugin_version"] == manifest.plugin.version
                    })
                }) {
                    return Err("This plugin version is already connected from another launch. Close it before starting a background copy.".into());
                }
                self.plugin_manager.start_plugin(
                    key,
                    self.management_remote.as_ref().ok_or("Pair Sloppy first")?,
                )?;
                self.plugin_manager.snapshot()
            }
            "plugins_snapshot" | "plugins_poll" | "plugins_configure" => {
                let mut snapshot = self.plugin_command(&body)?;
                snapshot["pending_registrations"] = json!(self.pending()?.len());
                Ok(snapshot)
            }
            _ if op.starts_with("plugins_") => self.plugin_command(&body),
            _ => Err("This host only supports external plugin management operations.".into()),
        }
    }
}
