//! Local installation preparation. Workers never publish partially initialized code.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sloppy_protocol::{
    catalogue::{Catalogue, Release},
    installation,
    plugin::{PluginManifest, selector},
    storage::private_json,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use uuid::Uuid;
mod packages;
mod process;
mod retired;
mod running;
#[cfg(test)]
mod tests;
pub use crate::migration::migrate_actions;
pub use crate::transaction::FileChange;
#[cfg(test)]
pub use crate::transaction::{commit_files, recover};

#[derive(Clone, Serialize, Deserialize)]
pub struct Source {
    pub id: Uuid,
    pub url: String,
    pub catalogue: Option<Catalogue>,
    pub updated_at_ms: Option<u128>,
    pub commit: Option<String>,
    pub error: Option<String>,
}
#[derive(Clone, Serialize)]
pub struct Prepared {
    pub directory: PathBuf,
    pub manifest: PluginManifest,
    pub source: Value,
    pub interpreter: Option<String>,
    pub existing: bool,
}
#[derive(Clone, Serialize)]
pub struct Job {
    pub id: Uuid,
    pub operation: String,
    pub state: String,
    pub phase: String,
    pub detail: String,
    pub error: Option<String>,
    pub dependency_url: Option<String>,
    pub prepared: Option<Prepared>,
    #[serde(skip)]
    cancel: Arc<AtomicBool>,
}
#[derive(Clone)]
pub struct Manager {
    root: PathBuf,
    installation_directory: PathBuf,
    sources: Arc<Mutex<Vec<Source>>>,
    jobs: Arc<Mutex<BTreeMap<Uuid, Job>>>,
    running: Arc<Mutex<BTreeMap<String, running::Running>>>,
    last_run_errors: Arc<Mutex<BTreeMap<String, String>>>,
}
impl Manager {
    pub fn job_status(&self, id: Uuid) -> Result<Job, String> {
        self.jobs
            .lock()
            .map_err(|_| "Job lock poisoned")?
            .get(&id)
            .cloned()
            .ok_or_else(|| "Installation job disappeared".into())
    }

    /// Presentation metadata can come from a trusted catalogue when an older
    /// immutable installation predates icons. Never rewrite its manifest/code.
    pub fn display_icon(
        &self,
        manifest: &PluginManifest,
        source: &Value,
    ) -> Result<Option<String>, String> {
        if let Some(icon) = &manifest.plugin.icon {
            return Ok(Some(icon.clone()));
        }
        let sources = self.sources.lock().map_err(|_| "Catalogue lock poisoned")?;
        let preferred = source["catalogue_id"].as_str();
        let repository = source["repository"].as_str();
        Ok(sources
            .iter()
            .filter(|s| preferred.is_none_or(|id| s.id.to_string() == id))
            .flat_map(|s| s.catalogue.iter().flat_map(|c| &c.plugins))
            .filter(|p| p.id == manifest.plugin.id && repository.is_none_or(|r| p.repository == r))
            .flat_map(|p| &p.versions)
            .filter(|v| v.manifest.plugin.icon.is_some())
            .max_by_key(|v| {
                (
                    v.version == manifest.plugin.version,
                    semver::Version::parse(&v.version).ok(),
                )
            })
            .and_then(|v| v.manifest.plugin.icon.clone()))
    }
    pub fn display_icons(&self) -> Result<BTreeMap<String, String>, String> {
        let index = installation::index(&self.installation_directory())?;
        let mut icons = BTreeMap::new();
        for (key, record) in index
            .as_object()
            .ok_or("Invalid plugin index")?
            .iter()
            .filter(|(k, r)| !k.starts_with('_') && r["removed"] != true)
        {
            let manifest = installation::load(Path::new(
                record["directory"].as_str().ok_or("Plugin path missing")?,
            ))?;
            if let Some(icon) = self.display_icon(&manifest, &record["source"])? {
                icons.insert(key.clone(), icon);
            }
        }
        Ok(icons)
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn installation_directory(&self) -> PathBuf {
        self.installation_directory.clone()
    }
    pub fn set_installation_directory(&mut self, directory: PathBuf) {
        self.installation_directory = directory;
    }
    pub fn new(root: &Path) -> Result<Self, String> {
        let file = root.join("plugin-catalogues.json");
        let sources = if file.exists() {
            serde_json::from_slice(&fs::read(file).map_err(|e| e.to_string())?)
                .map_err(|e| format!("Invalid saved catalogue sources: {e}"))?
        } else {
            Vec::new()
        };
        Ok(Self {
            root: root.into(),
            installation_directory: installation::root(root),
            sources: Arc::new(Mutex::new(sources)),
            jobs: Arc::new(Mutex::new(BTreeMap::new())),
            running: Arc::new(Mutex::new(BTreeMap::new())),
            last_run_errors: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }
    fn catalogue_lock(&self) -> Result<fs::File, String> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("plugin-catalogues.lock"))
            .map_err(|e| e.to_string())?;
        file.lock().map_err(|e| e.to_string())?;
        Ok(file)
    }
    fn reload_sources(&self, sources: &mut Vec<Source>) -> Result<(), String> {
        match fs::read(self.root.join("plugin-catalogues.json")) {
            Ok(bytes) => {
                *sources = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("Invalid saved catalogue sources: {e}"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        Ok(())
    }
    pub fn configure(&self, default_url: &str) -> Result<(), String> {
        let url = sloppy_protocol::catalogue::repository_url(default_url)?;
        let _lock = self.catalogue_lock()?;
        let mut sources = self.sources.lock().map_err(|_| "Catalogue lock poisoned")?;
        self.reload_sources(&mut sources)?;
        let marker = self.root.join("plugin-catalogue-default.json");
        let initial = sources.is_empty() && !self.root.join("plugin-catalogues.json").exists();
        // Add the new public default once for users of the former development default.
        // A persisted marker lets a later explicit removal remain removed.
        let upgrade = !marker.exists()
            && url == sloppy_protocol::catalogue::PRODUCTION_URL
            && sources.iter().any(|s| {
                url::Url::parse(&s.url)
                    .ok()
                    .and_then(|u| {
                        u.host_str()
                            .map(|h| h.ends_with(".local") || h == "localhost")
                    })
                    .unwrap_or(false)
            })
            && !sources.iter().any(|s| s.url == url);
        if initial || upgrade {
            sources.push(Source {
                id: Uuid::new_v4(),
                url,
                catalogue: None,
                updated_at_ms: None,
                commit: None,
                error: None,
            });
            private_json(&self.root.join("plugin-catalogues.json"), &*sources)?;
        }
        if !marker.exists() {
            private_json(&marker, &json!({"version":1}))?;
        }
        Ok(())
    }
    pub fn snapshot(&self) -> Result<Value, String> {
        self.reload_sources(&mut *self.sources.lock().map_err(|_| "Catalogue lock poisoned")?)?;
        self.collect_retired()?;
        self.reap()?;
        let directory = self.installation_directory();
        let index = installation::index(&directory)?;
        let mut installed = Vec::new();
        let mut paths = BTreeMap::new();
        for (key, record) in index
            .as_object()
            .ok_or("Invalid plugin index")?
            .iter()
            .filter(|(k, _)| !k.starts_with('_'))
        {
            if record["removed"] == true {
                paths.remove(key);
                continue;
            }
            paths.insert(
                key.clone(),
                (
                    PathBuf::from(record["directory"].as_str().ok_or("Plugin path missing")?),
                    record.clone(),
                ),
            );
        }
        let sources = self
            .sources
            .lock()
            .map_err(|_| "Catalogue lock poisoned")?
            .clone();
        let releases=sources.iter().flat_map(|source| source.catalogue.iter().flat_map(move |c|c.plugins.iter().flat_map(move |plugin|plugin.versions.iter().map(move |release|json!({"catalogue_id":source.id,"catalogue_name":c.name,"plugin_id":plugin.id,"name":plugin.name,"description":plugin.description,"repository":plugin.repository,"display_icon":release.manifest.plugin.icon.as_ref().or_else(|| plugin.versions.iter().filter(|v|v.manifest.plugin.icon.is_some()).max_by_key(|v|semver::Version::parse(&v.version).ok()).and_then(|v|v.manifest.plugin.icon.as_ref())),"release":release,"latest":plugin.latest().is_some_and(|latest|latest.version==release.version)}))))).collect::<Vec<_>>();
        for (key, (path, record)) in paths {
            let manifest = installation::load(&path)?;
            let profile = installation::identity_profile(&manifest);
            let identity_path = self.root.join("identities").join(profile);
            let fingerprint = if identity_path.join("identity.json").exists() {
                Some(
                    sloppy_security::Identity::load_or_create(&identity_path, "Sloppy plugin")?
                        .fingerprint()?,
                )
            } else {
                None
            };
            let preferred = record["source"]["catalogue_id"].as_str();
            let latest = releases
                .iter()
                .filter(|r| {
                    r["plugin_id"] == manifest.plugin.id
                        && r["latest"] == true
                        && preferred.is_none_or(|s| r["catalogue_id"] == s)
                })
                .max_by_key(|r| {
                    r["release"]["version"]
                        .as_str()
                        .and_then(|s| semver::Version::parse(s).ok())
                });
            let update_available = latest.is_some_and(|r| {
                r["release"]["version"]
                    .as_str()
                    .and_then(|s| semver::Version::parse(s).ok())
                    > semver::Version::parse(&manifest.plugin.version).ok()
            });
            let display_icon = self.display_icon(&manifest, &record["source"])?;
            installed.push(json!({"display_icon":display_icon,"selector":key,"last_run_error":self.last_run_errors.lock().map_err(|_|"Plugin process lock poisoned")?.get(&key),"running":self.running.lock().map_err(|_|"Plugin process lock poisoned")?.contains_key(&key),"manifest":manifest,"directory":path,"enabled":record["enabled"]==true,"update_available":update_available,"latest":latest,
                "source":record.get("source"),"fingerprint":fingerprint,"default":index["_defaults"][&manifest.plugin.id]==manifest.plugin.version}));
        }
        Ok(
            json!({"installed":installed,"catalogues":sources,"releases":releases,
            "jobs":self.jobs.lock().map_err(|_|"Plugin job lock poisoned")?.values().cloned().collect::<Vec<_>>(),"directory":directory.join("plugins")}),
        )
    }
    pub fn poll(&self, known: &str) -> Result<Value, String> {
        self.collect_retired()?;
        self.reap()?;
        fn stamp(path: &Path) -> String {
            fs::metadata(path)
                .ok()
                .map(|m| {
                    format!(
                        "{}:{}",
                        m.len(),
                        m.modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_nanos())
                            .unwrap_or(0)
                    )
                })
                .unwrap_or_default()
        }
        let processes = self
            .running
            .lock()
            .map_err(|_| "Plugin process lock poisoned")?
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        let signature = format!(
            "{}|{}|{}|{}",
            stamp(&self.root.join("cli/plugins.json")),
            stamp(&self.root.join("plugin-catalogues.json")),
            processes.join(","),
            serde_json::to_string(
                &*self
                    .last_run_errors
                    .lock()
                    .map_err(|_| "Plugin process lock poisoned")?
            )
            .map_err(|e| e.to_string())?
        );
        if signature == known {
            Ok(
                json!({"changed":false,"jobs":self.jobs.lock().map_err(|_|"Plugin job lock poisoned")?.values().cloned().collect::<Vec<_>>()}),
            )
        } else {
            let mut snapshot = self.snapshot()?;
            snapshot["signature"] = json!(signature);
            snapshot["changed"] = json!(true);
            Ok(snapshot)
        }
    }
    fn job(&self, operation: &str) -> Result<Uuid, String> {
        let mut jobs = self.jobs.lock().map_err(|_| "Plugin job lock poisoned")?;
        if jobs
            .values()
            .any(|j| matches!(j.state.as_str(), "running" | "ready"))
        {
            return Err("Finish or cancel the current plugin operation first.".into());
        }
        jobs.retain(|_, j| j.state == "running" || j.state == "ready");
        let id = Uuid::new_v4();
        jobs.insert(
            id,
            Job {
                id,
                operation: operation.into(),
                state: "running".into(),
                phase: "Preparing…".into(),
                detail: String::new(),
                error: None,
                dependency_url: None,
                prepared: None,
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        Ok(id)
    }
    fn update(&self, id: Uuid, f: impl FnOnce(&mut Job)) {
        if let Ok(mut jobs) = self.jobs.lock()
            && let Some(job) = jobs.get_mut(&id)
        {
            f(job);
        }
    }
    fn check(&self, id: Uuid) -> Result<(), String> {
        let jobs = self.jobs.lock().map_err(|_| "Plugin job lock poisoned")?;
        if jobs
            .get(&id)
            .is_none_or(|j| j.cancel.load(Ordering::Acquire))
        {
            Err("Cancelled".into())
        } else {
            Ok(())
        }
    }
    fn finish(&self, id: Uuid, result: Result<(), String>) {
        self.update(id, |j| match result {
            Ok(()) => {
                j.state = "succeeded".into();
                j.phase = "Done".into();
            }
            Err(e) => {
                j.state = if e == "Cancelled" {
                    "cancelled"
                } else {
                    "failed"
                }
                .into();
                j.error = Some(e);
            }
        });
    }
    pub fn cancel(&self, id: Uuid) -> Result<(), String> {
        let prepared = {
            let mut jobs = self.jobs.lock().map_err(|_| "Plugin job lock poisoned")?;
            let j = jobs
                .get_mut(&id)
                .ok_or("Plugin operation no longer exists")?;
            j.cancel.store(true, Ordering::Release);
            if j.state == "ready" {
                j.state = "cancelled".into();
                j.prepared.take()
            } else {
                None
            }
        };
        if let Some(p) = prepared
            && !p.existing
        {
            fs::remove_dir_all(p.directory).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    pub fn prepared(&self, id: Uuid) -> Result<Prepared, String> {
        self.jobs
            .lock()
            .map_err(|_| "Plugin job lock poisoned")?
            .get(&id)
            .filter(|j| j.state == "ready")
            .and_then(|j| j.prepared.clone())
            .ok_or_else(|| "This installation is not ready. Prepare it again.".into())
    }
    pub fn complete(&self, id: Uuid) {
        self.update(id, |j| {
            j.state = "succeeded".into();
            j.phase = "Installed".into();
            j.prepared = None;
        });
    }
    pub fn remove_source(&self, id: Uuid) -> Result<(), String> {
        let _lock = self.catalogue_lock()?;
        let mut sources = self.sources.lock().map_err(|_| "Catalogue lock poisoned")?;
        self.reload_sources(&mut sources)?;
        let mut next = sources.clone();
        next.retain(|s| s.id != id);
        private_json(&self.root.join("plugin-catalogues.json"), &next)?;
        *sources = next;
        Ok(())
    }
    pub fn refresh(&self, add: Option<&str>) -> Result<Uuid, String> {
        let addition = add
            .map(sloppy_protocol::catalogue::repository_url)
            .transpose()?;
        if let Some(url) = &addition
            && self
                .sources
                .lock()
                .map_err(|_| "Catalogue lock poisoned")?
                .iter()
                .any(|s| s.url == *url)
        {
            return Err("This catalogue has already been added.".into());
        }
        let id = self.job(if addition.is_some() {
            "add_catalogue"
        } else {
            "refresh"
        })?;
        let manager = self.clone();
        thread::spawn(move || {
            let result = manager.refresh_worker(id, addition);
            manager.finish(id, result);
        });
        Ok(id)
    }
    fn refresh_worker(&self, id: Uuid, addition: Option<String>) -> Result<(), String> {
        let adding = addition.is_some();
        let sources = if let Some(url) = addition {
            vec![Source {
                id: Uuid::new_v4(),
                url,
                catalogue: None,
                updated_at_ms: None,
                commit: None,
                error: None,
            }]
        } else {
            self.sources
                .lock()
                .map_err(|_| "Catalogue lock poisoned")?
                .clone()
        };
        let mut errors = Vec::new();
        for mut source in sources {
            self.check(id)?;
            self.update(id, |j| j.phase = format!("Refreshing {}…", source.url));
            let folder = self
                .root
                .join("plugin-work")
                .join(format!("catalogue-{id}"));
            let result = (|| {
                fs::create_dir_all(folder.parent().ok_or("Missing work directory")?)
                    .map_err(|e| e.to_string())?;
                self.clone_repository(id, &source.url, None, &folder)?;
                let metadata = fs::symlink_metadata(folder.join("catalogue.json"))
                    .map_err(|_| "This repository has no catalogue.json at its root")?;
                if !metadata.file_type().is_file() || metadata.len() > 8 * 1024 * 1024 {
                    return Err("catalogue.json must be a regular file of at most 8 MB".into());
                }
                let value =
                    Catalogue::parse(&fs::read(folder.join("catalogue.json")).map_err(|_| {
                        "This repository has no catalogue.json at its root".to_owned()
                    })?)?;
                let commit = self.git_output(id, &folder, &["rev-parse", "HEAD"])?;
                source.catalogue = Some(value);
                source.commit = Some(commit.trim().into());
                source.updated_at_ms = Some(sloppy_protocol::now_ms());
                source.error = None;
                Ok::<(), String>(())
            })();
            if folder.exists() {
                fs::remove_dir_all(&folder).map_err(|e| e.to_string())?;
            }
            self.check(id)?;
            if let Err(e) = result {
                source.error = Some(e.clone());
                errors.push(format!("{}: {e}", source.url));
            }
            let _lock = self.catalogue_lock()?;
            let mut saved = self.sources.lock().map_err(|_| "Catalogue lock poisoned")?;
            self.reload_sources(&mut saved)?;
            let mut next = saved.clone();
            if let Some(old) = next
                .iter_mut()
                .find(|s| s.id == source.id || s.url == source.url)
            {
                source.id = old.id;
                *old = source;
            } else if adding && source.catalogue.is_some() {
                next.push(source);
            }
            private_json(&self.root.join("plugin-catalogues.json"), &next)?;
            *saved = next;
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }
    pub fn prepare_local(&self, source: PathBuf) -> Result<Uuid, String> {
        let manifest = installation::load(&source)?;
        let id = self.job("install")?;
        let manager = self.clone();
        thread::spawn(move || {
            let result = manager.prepare_worker(
                id,
                Some(source.clone()),
                None,
                manifest,
                json!({"kind":"local","directory":source}),
            );
            if let Err(e) = result {
                manager.finish(id, Err(e));
            }
        });
        Ok(id)
    }
    pub fn prepare_existing(&self, selection: &str) -> Result<Uuid, String> {
        let cli = self.installation_directory();
        let _lock = installation::lock(&cli, true)?;
        let index = installation::index(&cli)?;
        let record = index
            .get(selection)
            .filter(|r| r["removed"] != true)
            .ok_or("This version is not installed")?;
        let directory = PathBuf::from(record["directory"].as_str().ok_or("Plugin path missing")?);
        let manifest = installation::load(&directory)?;
        let id = self.job("install")?;
        self.update(id, |j| {
            j.state = "ready".into();
            j.phase = "Installed version is ready to merge".into();
            j.prepared = Some(Prepared {
                directory,
                manifest,
                source: index[selection]["source"].clone(),
                interpreter: index[selection]["resolved_interpreter"]
                    .as_str()
                    .map(String::from),
                existing: true,
            });
        });
        Ok(id)
    }
    pub fn prepare_release(
        &self,
        source_id: Uuid,
        plugin_id: &str,
        version: &str,
    ) -> Result<Uuid, String> {
        let (repository, release) = {
            let sources = self.sources.lock().map_err(|_| "Catalogue lock poisoned")?;
            let source = sources
                .iter()
                .find(|s| s.id == source_id)
                .ok_or("Catalogue was removed")?;
            let plugin = source
                .catalogue
                .as_ref()
                .ok_or("Refresh this catalogue first")?
                .plugins
                .iter()
                .find(|p| p.id == plugin_id)
                .ok_or("Plugin is no longer in the catalogue")?;
            (
                plugin.repository.clone(),
                plugin
                    .versions
                    .iter()
                    .find(|r| r.version == version)
                    .ok_or("Version is no longer in this catalogue")?
                    .clone(),
            )
        };
        let id = self.job("install")?;
        let manager = self.clone();
        thread::spawn(move || {
            let result=manager.prepare_worker(id,None,Some((repository.clone(),release.clone())),release.manifest.clone(),json!({"kind":"catalogue","catalogue_id":source_id,"repository":repository,"commit":release.commit,"package":release.source}));
            if let Err(e) = result {
                manager.finish(id, Err(e));
            }
        });
        Ok(id)
    }
    fn prepare_worker(
        &self,
        id: Uuid,
        local: Option<PathBuf>,
        release: Option<(String, Release)>,
        manifest: PluginManifest,
        source: Value,
    ) -> Result<(), String> {
        let cli = self.installation_directory();
        fs::create_dir_all(cli.join("plugins")).map_err(|e| e.to_string())?;
        let key = selector(&manifest.plugin.id, &manifest.plugin.version);
        {
            let _lock = installation::lock(&cli, true)?;
            let index = installation::index(&cli)?;
            if let Some(record) = index
                .get(&key)
                .filter(|r| r["removed"] != true && local.is_none())
            {
                let directory =
                    PathBuf::from(record["directory"].as_str().ok_or("Plugin path missing")?);
                let installed = installation::load(&directory)?;
                if serde_json::to_value(&installed).map_err(|e| e.to_string())?
                    != serde_json::to_value(&manifest).map_err(|e| e.to_string())?
                {
                    return Err("This version is already installed with a different manifest. Use a new plugin version or remove the old copy first.".into());
                }
                self.update(id, |j| {
                    j.state = "ready".into();
                    j.phase = "Existing version is ready to merge".into();
                    j.prepared = Some(Prepared {
                        directory,
                        manifest,
                        source: record["source"].clone(),
                        interpreter: record["resolved_interpreter"].as_str().map(String::from),
                        existing: true,
                    });
                });
                return Ok(());
            }
        }
        // This is its final path: virtualenv scripts contain absolute paths.
        let destination = cli.join("plugins").join(format!("{key}--{id}"));
        let work = self.root.join("plugin-work").join(id.to_string());
        let result = (|| {
            let runtimes = self.check_dependencies(id, &manifest)?;
            let package = if let Some(local) = local {
                local
            } else {
                let (repository, release) = release.as_ref().ok_or("Plugin source missing")?;
                if let Some(source) = &release.source {
                    self.prepare_archive(id, source, &work)?;
                } else {
                    self.update(id, |j| {
                        j.phase = "Downloading the selected plugin commit…".into()
                    });
                    self.clone_repository(id, repository, Some(&release.commit), &work)?;
                }
                let package = work
                    .join(&release.package_directory)
                    .canonicalize()
                    .map_err(|e| e.to_string())?;
                if !package.starts_with(work.canonicalize().map_err(|e| e.to_string())?) {
                    return Err(
                        "The package directory follows a link outside its Git checkout".into(),
                    );
                }
                package
            };
            let actual = installation::load(&package)?;
            if serde_json::to_value(&actual).map_err(|e| e.to_string())?
                != serde_json::to_value(&manifest).map_err(|e| e.to_string())?
            {
                return Err("The downloaded plugin.json does not match the catalogue manifest. The plugin was not installed.".into());
            }
            self.update(id, |j| {
                j.phase = "Copying the plugin into Application Support…".into()
            });
            fs::create_dir_all(&destination).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&destination, fs::Permissions::from_mode(0o700))
                    .map_err(|e| e.to_string())?;
            }
            fs::write(destination.join(".sloppy-preparing"), b"preparing")
                .map_err(|e| e.to_string())?;
            let mut bytes = 0;
            self.copy_package(id, &package, &destination, &mut bytes)?;
            fs::write(destination.join(".sloppy-preparing"), b"preparing")
                .map_err(|e| e.to_string())?;
            let interpreter = self.initialize(id, &destination, &manifest, &runtimes)?;
            if serde_json::to_value(installation::load(&destination)?).map_err(|e| e.to_string())?
                != serde_json::to_value(&manifest).map_err(|e| e.to_string())?
            {
                return Err("Initialization changed plugin.json. The copied plugin was not installed; keep the declared manifest unchanged during setup.".into());
            }
            self.check(id)?;
            let platform = sloppy_protocol::plugin::platform_key();
            let sloppy_protocol::plugin::PluginRuntime::Process { executables, .. } =
                &manifest.runtime;
            let executable = destination.join(
                executables
                    .get(&platform)
                    .ok_or("This plugin does not support this computer's platform")?,
            );
            if !executable.is_file() {
                return Err(
                    "Initialization finished but the plugin's declared executable is missing"
                        .into(),
                );
            }
            self.update(id, |j| {
                j.state = "ready".into();
                j.phase = "Ready to install".into();
                j.prepared = Some(Prepared {
                    directory: destination.clone(),
                    manifest: manifest.clone(),
                    source,
                    interpreter,
                    existing: false,
                });
            });
            Ok(())
        })();
        if work.exists() {
            fs::remove_dir_all(work).map_err(|e| e.to_string())?;
        }
        if result.is_err() && destination.exists() {
            fs::remove_dir_all(destination).map_err(|e| e.to_string())?;
        }
        result
    }
    fn copy_package(
        &self,
        id: Uuid,
        source: &Path,
        destination: &Path,
        bytes: &mut u64,
    ) -> Result<(), String> {
        self.check(id)?;
        fs::create_dir_all(destination).map_err(|e| e.to_string())?;
        for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
            self.check(id)?;
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            if [
                ".git",
                ".venv",
                "node_modules",
                "__pycache__",
                ".ruff_cache",
                ".pytest_cache",
                "build",
                ".DS_Store",
                ".sloppy-preparing",
                ".sloppy-sdk-source",
            ]
            .iter()
            .any(|s| name == *s)
            {
                continue;
            }
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            let path = destination.join(name);
            if kind.is_symlink() {
                return Err(format!(
                    "The plugin contains a symbolic link: {}. Include regular files instead.",
                    entry.path().display()
                ));
            }
            if kind.is_dir() {
                self.copy_package(id, &entry.path(), &path, bytes)?;
            } else if kind.is_file() {
                *bytes += entry.metadata().map_err(|e| e.to_string())?.len();
                if *bytes > 1024 * 1024 * 1024 {
                    return Err("Plugin files exceed the 1 GB limit".into());
                }
                fs::copy(entry.path(), path).map_err(|e| e.to_string())?;
            } else {
                return Err("The plugin contains a non-regular file".into());
            }
        }
        Ok(())
    }
    pub fn shutdown(&self) {
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.values() {
                job.cancel.store(true, Ordering::Release);
            }
        }
        self.stop_all();
    }
}
