use super::*;
use std::{
    io::Read,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
pub(super) struct Running {
    child: Child,
    _lease: fs::File,
    output: Arc<Mutex<String>>,
    log: PathBuf,
    readers: Vec<thread::JoinHandle<()>>,
}
impl Manager {
    pub(super) fn reap(&self) -> Result<(), String> {
        let mut running = self
            .running
            .lock()
            .map_err(|_| "Plugin process lock poisoned")?;
        let mut failures = Vec::new();
        running.retain(|key, process| match process.child.try_wait() {
            Ok(None) => true,
            result => {
                let output = process.finish_output();
                let _ = fs::write(&process.log, &output);
                if !matches!(&result, Ok(Some(status)) if status.success()) {
                    let message = if output.trim().is_empty() {
                        "The plugin stopped unexpectedly. Review its runtime and initialization requirements.".into()
                    } else {
                        output.chars().rev().take(3000).collect::<String>().chars().rev().collect()
                    };
                    failures.push((key.clone(), message));
                }
                false
            }
        });
        drop(running);
        let mut errors = self
            .last_run_errors
            .lock()
            .map_err(|_| "Plugin process lock poisoned")?;
        for (key, error) in failures {
            errors.insert(key, error);
        }
        Ok(())
    }
    pub fn start_plugin(&self, selection: &str, connection_file: &Path) -> Result<(), String> {
        self.reap()?;
        let mut running = self
            .running
            .lock()
            .map_err(|_| "Plugin process lock poisoned")?;
        if running.contains_key(selection) {
            return Err("This plugin version is already running.".into());
        }
        let cli = self.installation_directory();
        let _lock = installation::lock(&cli, true)?;
        let index = installation::index(&cli)?;
        let record = &index[selection];
        if record["enabled"] != true || record["removed"] == true {
            return Err("Enable this installed plugin before starting it.".into());
        }
        let directory = PathBuf::from(
            record["directory"]
                .as_str()
                .ok_or("This plugin is not installed")?,
        );
        let manifest = installation::load(&directory)?;
        let background=manifest.background.as_ref().ok_or("This plugin is launched by its application or terminal, rather than as a background service.")?;
        let lease = installation::lease(&cli, &manifest, false)?;
        let sloppy_protocol::plugin::PluginRuntime::Process {
            executables,
            interpreter,
        } = &manifest.runtime;
        let executable = directory.join(
            executables
                .get(&sloppy_protocol::plugin::platform_key())
                .ok_or("This computer's platform is unsupported")?,
        );
        let interpreter = record["resolved_interpreter"]
            .as_str()
            .map(String::from)
            .or_else(|| interpreter.clone());
        let mut command = if let Some(interpreter) = interpreter {
            let mut c = Command::new(interpreter);
            c.arg(&executable);
            c
        } else {
            Command::new(&executable)
        };
        let endpoint = sloppy_protocol::connection::Connection::read(connection_file)?.base_url;
        let data = self.root.join("plugin-data").join(selection);
        fs::create_dir_all(&data).map_err(|e| e.to_string())?;
        let log = data.join("latest-run.log");
        fs::write(&log, "").map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&log, fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        let output = Arc::new(Mutex::new(String::new()));
        command
            .args(&background.arguments)
            .current_dir(&directory)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("SLOPPY_PLUGIN_ID", &manifest.plugin.id)
            .env("SLOPPY_PLUGIN_VERSION", &manifest.plugin.version)
            .env("SLOPPY_PLUGIN_MANIFEST", directory.join("plugin.json"))
            .env("SLOPPY_CONNECTION_FILE", connection_file)
            .env("SLOPPY_SERVICE_URL", endpoint)
            .env(
                "SLOPPY_IDENTITY_PROFILE",
                installation::identity_profile(&manifest),
            )
            .env("SLOPPY_PLUGIN_DATA_DIR", &data)
            .env(
                "SLOPPY_IDENTITY_DIRECTORY",
                self.root
                    .join("identities")
                    .join(installation::identity_profile(&manifest)),
            );
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Could not start the plugin: {e}"))?;
        fn capture(
            mut stream: impl Read + Send + 'static,
            output: Arc<Mutex<String>>,
        ) -> thread::JoinHandle<()> {
            thread::spawn(move || {
                let mut bytes = [0; 2048];
                loop {
                    match stream.read(&mut bytes) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            if let Ok(mut text) = output.lock() {
                                text.push_str(&String::from_utf8_lossy(&bytes[..count]));
                                if text.len() > 16384 {
                                    *text = text
                                        .chars()
                                        .rev()
                                        .take(8192)
                                        .collect::<String>()
                                        .chars()
                                        .rev()
                                        .collect();
                                }
                            }
                        }
                    }
                }
            })
        }
        let stdout = capture(
            child.stdout.take().ok_or("Missing plugin output")?,
            output.clone(),
        );
        let stderr = capture(
            child.stderr.take().ok_or("Missing plugin errors")?,
            output.clone(),
        );
        self.last_run_errors
            .lock()
            .map_err(|_| "Plugin process lock poisoned")?
            .remove(selection);
        running.insert(
            selection.into(),
            Running {
                child,
                _lease: lease,
                output,
                log,
                readers: vec![stdout, stderr],
            },
        );
        Ok(())
    }
    pub fn stop_plugin(&self, selection: &str) -> Result<(), String> {
        let process = self
            .running
            .lock()
            .map_err(|_| "Plugin process lock poisoned")?
            .remove(selection);
        let Some(mut process) = process else {
            return Ok(());
        };
        #[cfg(unix)]
        unsafe {
            libc::kill(-(process.child.id() as i32), libc::SIGTERM);
        }
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/PID", &process.child.id().to_string(), "/T", "/F"])
                .status();
        }
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(500) {
            if process
                .child
                .try_wait()
                .map_err(|e| e.to_string())?
                .is_some()
            {
                let output = process.finish_output();
                fs::write(&process.log, output).map_err(|e| e.to_string())?;
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(-(process.child.id() as i32), libc::SIGKILL);
        }
        process.child.kill().map_err(|e| e.to_string())?;
        process.child.wait().map_err(|e| e.to_string())?;
        let output = process.finish_output();
        fs::write(&process.log, output).map_err(|e| e.to_string())?;
        Ok(())
    }
    pub(super) fn stop_all(&self) {
        let keys = self
            .running
            .lock()
            .map(|r| r.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for key in keys {
            let _ = self.stop_plugin(&key);
        }
    }
}

impl Running {
    fn finish_output(&mut self) -> String {
        let started = Instant::now();
        while self.readers.iter().any(|reader| !reader.is_finished())
            && started.elapsed() < Duration::from_millis(150)
        {
            thread::sleep(Duration::from_millis(5));
        }
        self.output.lock().map(|s| s.clone()).unwrap_or_default()
    }
}
