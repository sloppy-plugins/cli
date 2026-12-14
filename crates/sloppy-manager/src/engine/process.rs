use super::*;
use sloppy_protocol::setup::{Runtime, Step};
use std::{
    io::Read,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

struct SetupTools(PathBuf);
impl Drop for SetupTools {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("Plugin setup helper cleanup: {error}");
        }
    }
}

impl Manager {
    fn executable(&self, name: &str) -> Option<PathBuf> {
        let mut paths = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .collect::<Vec<_>>();
        paths.extend(
            ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"]
                .iter()
                .map(PathBuf::from),
        );
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            paths.extend([
                home.join(".local/bin"),
                home.join(".pyenv/shims"),
                home.join(".asdf/shims"),
            ]);
        }
        paths
            .into_iter()
            .map(|p| p.join(name))
            .find(|p| p.is_file())
    }
    fn runtime(&self, id: Uuid, kind: Runtime, minimum: &str) -> Result<PathBuf, String> {
        let names: &[&str] = match kind {
            Runtime::Python => &["python3", "python"],
            Runtime::Node => &["node"],
            Runtime::Git => &["git"],
        };
        let required = sloppy_protocol::setup::version(minimum)?;
        for name in names {
            if let Some(path) = self.executable(name) {
                let output = self.run_process(id, &path, &["--version".into()], &self.root);
                if let Ok(output) = output {
                    let number = output.split_whitespace().find_map(|word| {
                        let word = word.trim_start_matches('v');
                        if word.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                            sloppy_protocol::setup::version(word).ok()
                        } else {
                            None
                        }
                    });
                    if number.is_some_and(|version| version >= required) {
                        return Ok(path);
                    }
                }
            }
        }
        self.update(id, |j| j.dependency_url = Some(kind.download_url().into()));
        Err(format!(
            "Install {} {} or newer to use this plugin, then try again. {}",
            kind.name(),
            minimum,
            kind.download_url()
        ))
    }
    pub(super) fn check_dependencies(
        &self,
        id: Uuid,
        manifest: &PluginManifest,
    ) -> Result<Vec<(Runtime, PathBuf)>, String> {
        let mut runtimes = Vec::new();
        for requirement in &manifest.dependencies {
            self.check(id)?;
            self.update(id, |j| {
                j.phase = format!(
                    "Checking {} {} or newer…",
                    requirement.runtime.name(),
                    requirement.minimum_version
                )
            });
            runtimes.push((
                requirement.runtime,
                self.runtime(id, requirement.runtime, &requirement.minimum_version)?,
            ));
        }
        Ok(runtimes)
    }
    pub(super) fn initialize(
        &self,
        id: Uuid,
        directory: &Path,
        manifest: &PluginManifest,
        runtimes: &[(Runtime, PathBuf)],
    ) -> Result<Option<String>, String> {
        // The CLI and companion may prepare different plugins concurrently.
        // Never truncate a shared helper while another process is reading it.
        let helpers = self.root.join("plugin-setup-tools").join(id.to_string());
        fs::create_dir_all(&helpers).map_err(|e| e.to_string())?;
        let _tools = SetupTools(helpers.clone());
        let python_helper = helpers.join("plugin-setup.py");
        let node_helper = helpers.join("plugin-setup.mjs");
        fs::write(
            &python_helper,
            include_str!("../../../../vendor/sdk/plugin.py"),
        )
        .map_err(|e| e.to_string())?;
        fs::write(
            &node_helper,
            include_str!("../../../../vendor/sdk/plugin-setup.mjs"),
        )
        .map_err(|e| e.to_string())?;
        let mut interpreter = None;
        for (index, step) in manifest.initialization.iter().enumerate() {
            self.check(id)?;
            self.update(id, |j| {
                j.phase = format!(
                    "Initializing plugin · step {} of {}…",
                    index + 1,
                    manifest.initialization.len()
                )
            });
            match step {
                Step::PythonVenv {
                    directory: environment,
                    ..
                } => {
                    let python = &runtimes
                        .iter()
                        .find(|(k, _)| *k == Runtime::Python)
                        .ok_or("Python dependency is undeclared")?
                        .1;
                    self.run_process(
                        id,
                        python,
                        &[
                            python_helper.to_string_lossy().into(),
                            "prepare".into(),
                            directory.to_string_lossy().into(),
                            "--step".into(),
                            index.to_string(),
                        ],
                        directory,
                    )?;
                    interpreter = Some(
                        directory
                            .join(environment)
                            .join(if cfg!(windows) {
                                "Scripts/python.exe"
                            } else {
                                "bin/python"
                            })
                            .to_string_lossy()
                            .into(),
                    );
                }
                Step::NpmInstall { .. } => {
                    let node = &runtimes
                        .iter()
                        .find(|(k, _)| *k == Runtime::Node)
                        .ok_or("Node.js dependency is undeclared")?
                        .1;
                    if self
                        .executable(if cfg!(windows) { "npm.cmd" } else { "npm" })
                        .is_none()
                    {
                        self.update(id, |j| {
                            j.dependency_url = Some(Runtime::Node.download_url().into())
                        });
                        return Err("Install Node.js with npm, then try again.".into());
                    }
                    self.run_process(
                        id,
                        node,
                        &[
                            node_helper.to_string_lossy().into(),
                            "prepare".into(),
                            directory.to_string_lossy().into(),
                            "--step".into(),
                            index.to_string(),
                        ],
                        directory,
                    )?;
                }
                Step::Command {
                    program,
                    arguments,
                    directory: relative,
                    if_missing,
                } => {
                    if if_missing
                        .as_ref()
                        .is_some_and(|p| directory.join(p).exists())
                    {
                        continue;
                    }
                    let executable=self.executable(program).ok_or_else(||format!("The initialization command {program} is unavailable. Install it and try again."))?;
                    let cwd = directory.join(relative);
                    self.run_process(id, &executable, arguments, &cwd)?;
                }
            }
        }
        let sloppy_protocol::plugin::PluginRuntime::Process {
            interpreter: declared,
            ..
        } = &manifest.runtime;
        if let Some(name) = declared {
            if name == "node" {
                interpreter = runtimes
                    .iter()
                    .find(|(k, _)| *k == Runtime::Node)
                    .map(|(_, p)| p.to_string_lossy().into());
            } else if !["python", "python3"].contains(&name.as_str()) {
                interpreter = Some(
                    self.executable(name)
                        .ok_or_else(|| {
                            format!("Install the {name} runtime before starting this plugin")
                        })?
                        .to_string_lossy()
                        .into(),
                );
            }
        }
        Ok(interpreter)
    }
    pub(super) fn clone_repository(
        &self,
        id: Uuid,
        url: &str,
        commit: Option<&str>,
        destination: &Path,
    ) -> Result<(), String> {
        let git = self.runtime(id, Runtime::Git, "2.25")?;
        #[cfg(not(test))]
        sloppy_protocol::catalogue::repository_url(url)?;
        fs::create_dir_all(destination.parent().ok_or("Missing download directory")?)
            .map_err(|e| e.to_string())?;
        if let Some(commit) = commit {
            self.run_process(
                id,
                &git,
                &["init".into(), destination.to_string_lossy().into()],
                &self.root,
            )?;
            self.run_process(
                id,
                &git,
                &["remote".into(), "add".into(), "origin".into(), url.into()],
                destination,
            )?;
            self.run_process(
                id,
                &git,
                &[
                    "fetch".into(),
                    "--depth=1".into(),
                    "origin".into(),
                    commit.into(),
                ],
                destination,
            )?;
            self.run_process(
                id,
                &git,
                &["checkout".into(), "--detach".into(), "FETCH_HEAD".into()],
                destination,
            )?;
            let actual = self.git_output(id, destination, &["rev-parse", "HEAD"])?;
            if !actual.trim().eq_ignore_ascii_case(commit) {
                return Err("The downloaded Git commit does not match the selected version".into());
            }
        } else {
            self.run_process(
                id,
                &git,
                &[
                    "clone".into(),
                    "--depth=1".into(),
                    "--".into(),
                    url.into(),
                    destination.to_string_lossy().into(),
                ],
                &self.root,
            )?;
        }
        Ok(())
    }
    pub(super) fn git_output(
        &self,
        id: Uuid,
        directory: &Path,
        args: &[&str],
    ) -> Result<String, String> {
        let git = self.runtime(id, Runtime::Git, "2.25")?;
        self.run_process(
            id,
            &git,
            &args.iter().map(|s| (*s).into()).collect::<Vec<_>>(),
            directory,
        )
    }
    fn run_process(
        &self,
        id: Uuid,
        program: &Path,
        args: &[String],
        directory: &Path,
    ) -> Result<String, String> {
        self.check(id)?;
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut paths = program
            .parent()
            .into_iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        paths.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ]);
        command
            .env(
                "PATH",
                std::env::join_paths(paths).map_err(|e| e.to_string())?,
            )
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("PYTHONUNBUFFERED", "1")
            .env("PIP_NO_INPUT", "1")
            .env("npm_config_progress", "false")
            .env("npm_config_update_notifier", "false");
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", program.display()))?;
        let (tx, rx) = mpsc::sync_channel::<String>(64);
        fn reader(mut stream: impl Read + Send + 'static, tx: mpsc::SyncSender<String>) {
            thread::spawn(move || {
                let mut buffer = [0; 2048];
                let mut pending = Vec::new();
                loop {
                    let count = match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    pending.extend_from_slice(&buffer[..count]);
                    loop {
                        let end = pending.iter().position(|b| *b == b'\n' || *b == b'\r');
                        let length = match end {
                            Some(end) => end,
                            None if pending.len() > 4096 => 2048,
                            None => break,
                        };
                        let line = String::from_utf8_lossy(&pending[..length])
                            .chars()
                            .take(2048)
                            .collect::<String>();
                        pending.drain(..length + usize::from(end.is_some()));
                        if !line.is_empty() && tx.send(line).is_err() {
                            return;
                        }
                    }
                }
                if !pending.is_empty() {
                    let _ = tx.send(
                        String::from_utf8_lossy(&pending)
                            .chars()
                            .take(2048)
                            .collect(),
                    );
                }
            });
        }
        reader(
            child.stdout.take().ok_or("Missing command output")?,
            tx.clone(),
        );
        reader(
            child.stderr.take().ok_or("Missing command errors")?,
            tx.clone(),
        );
        drop(tx);
        let started = Instant::now();
        let mut output = String::new();
        let mut cancelled = false;
        let mut structured_error: Option<String> = None;
        let status = loop {
            for line in rx.try_iter() {
                if let Ok(value) = serde_json::from_str::<Value>(&line)
                    && value["type"] == "progress"
                    && let Some(message) = value["message"].as_str()
                {
                    self.update(id, |j| j.phase = message.into());
                }
                if let Ok(value) = serde_json::from_str::<Value>(&line)
                    && value["type"] == "error"
                    && let Some(message) = value["message"].as_str()
                {
                    structured_error = Some(message.to_owned());
                }
                output.push_str(&line);
                output.push('\n');
                if output.len() > 16384 {
                    output = output
                        .chars()
                        .rev()
                        .take(8192)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect();
                }
                self.update(id, |j| j.detail = output.clone());
            }
            if self.check(id).is_err() || started.elapsed() > Duration::from_secs(1800) {
                cancelled = true;
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                #[cfg(windows)]
                {
                    let _ = Command::new("taskkill")
                        .args(["/PID", &child.id().to_string(), "/T", "/F"])
                        .status();
                }
                let _ = child.kill();
                break child.wait().map_err(|e| e.to_string())?;
            }
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            thread::sleep(Duration::from_millis(30));
        };
        let drain = Instant::now();
        while drain.elapsed() < Duration::from_millis(150) {
            let Ok(line) = rx.recv_timeout(Duration::from_millis(20)) else {
                break;
            };
            if let Ok(value) = serde_json::from_str::<Value>(&line)
                && value["type"] == "error"
                && let Some(message) = value["message"].as_str()
            {
                structured_error = Some(message.to_owned());
            }
            output.push_str(&line);
            output.push('\n');
        }
        if cancelled {
            self.check(id)?;
            return Err(
                "Plugin initialization timed out. Its previous installation is unchanged.".into(),
            );
        }
        if !status.success() {
            if let Some(message) = structured_error {
                return Err(message);
            }
            return Err(format!(
                "{} failed ({}). {}",
                program.file_name().unwrap_or_default().to_string_lossy(),
                status.code().unwrap_or(-1),
                output
                    .chars()
                    .rev()
                    .take(3000)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
            ));
        }
        Ok(output)
    }
}
