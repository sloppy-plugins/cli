use std::{
    fs,
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
};

use reqwest::Client;
use serde_json::{Value, json};
use sloppy_protocol::{
    connection::{Connection, default_connection_file},
    plugin::{PluginManifest, PluginRuntime, platform_key},
};
use tokio::process::Command;

mod management;
mod plugins;
mod security;
mod terminal;

#[tokio::main]
async fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("sloppy: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(mut args: Vec<String>) -> Result<ExitCode, String> {
    let mut connection_file = default_connection_file()?;
    let mut service_url = std::env::var("SLOPPY_SERVICE_URL").ok();
    let mut profile = std::env::var("SLOPPY_IDENTITY_PROFILE").ok();
    while args
        .first()
        .is_some_and(|argument| argument.starts_with('-'))
    {
        match args.remove(0).as_str() {
            "--connection-file" => {
                if args.is_empty() {
                    return Err("--connection-file requires a path".into());
                }
                connection_file = args.remove(0).into();
            }
            "--service-url" => {
                if args.is_empty() {
                    return Err("--service-url requires an HTTPS URL".into());
                }
                service_url = Some(sloppy_security::canonical_endpoint(&args.remove(0))?);
            }
            "--identity-profile" => {
                if args.is_empty() {
                    return Err("--identity-profile requires a name".into());
                }
                profile = Some(args.remove(0));
            }
            "--help" | "-h" => {
                help();
                return Ok(ExitCode::SUCCESS);
            }
            "--version" | "-V" => {
                println!("sloppy {}", env!("CARGO_PKG_VERSION"));
                return Ok(ExitCode::SUCCESS);
            }
            argument => return Err(format!("unknown option: {argument}")),
        }
    }
    if args.is_empty() {
        help();
        return Ok(ExitCode::SUCCESS);
    }
    let operation = args.remove(0);
    if operation == "trust" {
        security::TrustContext::new(profile.as_deref().unwrap_or("cli"), "Sloppy CLI")?
            .command(&args)
            .await?;
        return Ok(ExitCode::SUCCESS);
    }
    if operation == "pair" {
        let endpoint = args
            .first()
            .cloned()
            .or(service_url)
            .unwrap_or_else(|| "https://127.0.0.1:8787".into());
        if args.len() > 1 {
            return Err("usage: sloppy pair [https://HOST:PORT]".into());
        }
        let trust = security::TrustContext::new("cli", "Sloppy CLI")?;
        let endpoint = sloppy_security::canonical_endpoint(&endpoint)?;
        let client = trust
            .http_client(&endpoint, true)
            .await
            .map_err(|e| e.to_string())?;
        eprintln!("Approve Sloppy CLI in Sloppy's connection bubble if prompted…");
        let response = client
            .post(format!("{endpoint}/v1/pair"))
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "Pairing was denied (HTTP {}). Review the CLI in Sloppy Sessions.",
                response.status()
            ));
        }
        let mut connection: Connection = response.json().await.map_err(|e| e.to_string())?;
        connection.base_url = endpoint;
        Connection::parse(&serde_json::to_vec(&connection).map_err(|e| e.to_string())?)?;
        sloppy_protocol::storage::private_json(&absolute_file(connection_file)?, &connection)?;
        println!("Paired with Sloppy. Use `sloppy plugins sync` to register installed plugins.");
        return Ok(ExitCode::SUCCESS);
    }
    if operation == "plugins" {
        let connection_file = absolute_file(connection_file)?;
        if let Some(endpoint) = &service_url {
            let discovery = Connection::read(&connection_file)?;
            if sloppy_security::canonical_endpoint(endpoint)? != discovery.base_url {
                return Err("plugin administration requires the endpoint in local discovery; --service-url must match it".into());
            }
        }
        let trust = security::TrustContext::new(profile.as_deref().unwrap_or("cli"), "Sloppy CLI")?;
        if management::handles(&args) {
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let mut worker = tokio::task::spawn_blocking(move || {
                management::command(connection_file, args, worker_cancel)
            });
            tokio::select! {
                result = &mut worker => result.map_err(|e| e.to_string())??,
                _ = tokio::signal::ctrl_c() => {
                    cancel.store(true,std::sync::atomic::Ordering::Release);
                    eprintln!("Cancelling plugin setup…");
                    if tokio::time::timeout(std::time::Duration::from_secs(8),&mut worker).await.is_err() { std::process::exit(130); }
                    return Err("Cancelled.".into());
                }
            }
        } else {
            plugins::command(&connection_file, &args, &trust).await?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.first().is_some_and(|argument| argument == "--") {
        args.remove(0);
    }
    let connection_file = absolute_file(connection_file)?;
    let (manifest, directory, _version_lease) = plugins::installed(&operation)?;
    // Registration belongs to the external tools. Never make the receiver load code.
    let profile_cli = security::TrustContext::new("cli", "Sloppy CLI")?;
    if let Ok(connection) = Connection::read(&connection_file) {
        let plugin_trust =
            security::TrustContext::new(&plugins::identity_profile(&manifest), "Sloppy plugin")?;
        if sloppy_security::TrustStore::new(profile_cli.directory())
            .get(&connection.base_url)?
            .is_some()
        {
            plugin_trust.inherit_service_pin(&profile_cli, &connection.base_url)?;
        }
    }
    let profile = profile.unwrap_or_else(|| plugins::identity_profile(&manifest));
    let trust = security::TrustContext::new(
        &profile,
        &format!("{} {}", manifest.plugin.name, manifest.plugin.version),
    )?;
    prepare_descriptor(&connection_file, service_url.as_deref(), &manifest, &trust).await?;
    let execution = Execution::create()?;
    match &manifest.runtime {
        PluginRuntime::Process {
            executables,
            interpreter,
        } => {
            let relative = executables
                .get(&platform_key())
                .ok_or_else(|| format!("plugin does not support {}", platform_key()))?;
            let executable = directory
                .join(relative)
                .canonicalize()
                .map_err(|error| error.to_string())?;
            let root = directory
                .canonicalize()
                .map_err(|error| error.to_string())?;
            if !executable.starts_with(root) {
                return Err("plugin executable escapes package".into());
            }
            let installed_index = sloppy_protocol::installation::index(
                &std::env::var_os("SLOPPY_CLI_DATA_DIR")
                    .map(PathBuf::from)
                    .unwrap_or(sloppy_protocol::connection::data_directory()?.join("cli")),
            )?;
            let managed_interpreter = installed_index
                [sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version)]
                ["resolved_interpreter"]
                .as_str()
                .map(String::from);
            let interpreter = managed_interpreter.or(interpreter.clone());
            let mut command = if let Some(interpreter) = interpreter {
                let mut command = Command::new(interpreter);
                command.arg(&executable);
                command
            } else {
                Command::new(&executable)
            };
            let terminal = terminal::Recovery::capture();
            let status = command
                .args(&args)
                .env("SLOPPY_PLUGIN_ID", &manifest.plugin.id)
                .env("SLOPPY_PLUGIN_VERSION", &manifest.plugin.version)
                .env("SLOPPY_CONNECTION_FILE", &connection_file)
                .env("SLOPPY_PLUGIN_MANIFEST", directory.join("plugin.json"))
                .env("SLOPPY_EXECUTION_ID", &execution.id)
                .env("SLOPPY_EXECUTION_DIR", &execution.directory)
                .env("SLOPPY_IDENTITY_PROFILE", &trust.profile)
                .env("SLOPPY_IDENTITY_DIRECTORY", trust.directory())
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .envs(service_url.as_ref().map(|url| ("SLOPPY_SERVICE_URL", url)))
                .status()
                .await
                .map_err(|error| format!("Cannot start plugin '{}': {error}. Check that its configured runtime is installed and the plugin files are executable.", manifest.plugin.id))?;
            terminal.restore(!status.success());
            Ok(terminal::exit_code(status, &manifest.plugin.id))
        }
    }
}

fn absolute_file(file: PathBuf) -> Result<PathBuf, String> {
    if file.is_absolute() {
        Ok(file)
    } else {
        Ok(std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(file))
    }
}

fn help() {
    println!(
        "sloppy [--connection-file PATH] <PLUGIN> [--] [AGENT_ARGS...]\n\
        sloppy [--service-url https://HOST:PORT] [--identity-profile PROFILE] <PLUGIN> [--] [AGENT_ARGS...]\n\
        sloppy pair [https://HOST:PORT]\n\
        sloppy plugins browse|refresh|add-catalogue URL|install ID[@VERSION]|load DIRECTORY|update ID@VERSION TO_VERSION|remove ID@VERSION|sync [--yes]|manage\n\
        sloppy plugins list|inspect DIRECTORY|register DIRECTORY|profile ID[@VERSION]|path ID[@VERSION]|install DIRECTORY|use ID@VERSION|enable ID[@VERSION]|disable ID[@VERSION]|uninstall ID@VERSION\n\n\
        sloppy [--identity-profile PROFILE] trust list|fingerprint|regenerate-certificate\n\
        sloppy [--identity-profile PROFILE] trust approve URL SHA|replace URL OLD_SHA NEW_SHA|remove URL SHA\n\n\
        Use sloppy plugins list to see installed plugins.\n\
        Native TUI is preserved; mirroring pauses non-fatally if SloppyService is unavailable."
    );
}

async fn prepare_descriptor(
    file: &Path,
    endpoint: Option<&str>,
    manifest: &PluginManifest,
    trust: &security::TrustContext,
) -> Result<(), String> {
    let bytes = if endpoint.is_none() {
        match fs::read(file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!(
                    "sloppy: Mirroring is off; the plugin will still run. Enable the service server in Sloppy Settings."
                );
                return Ok(());
            }
            Err(error) => return Err(format!("cannot read Sloppy discovery: {error}")),
        }
    } else {
        Vec::new()
    };
    let connection = if endpoint.is_none() {
        Some(Connection::parse(&bytes)
        .map_err(|error| format!("cannot validate Sloppy protocol: {error}; update Sloppy and the plugin to compatible versions"))?)
    } else {
        None
    };
    let endpoint = endpoint
        .or_else(|| {
            connection
                .as_ref()
                .map(|connection| connection.base_url.as_str())
        })
        .ok_or("service endpoint missing")?;
    let client = match trust.http_client(endpoint, false).await {
        Ok(client) => client,
        Err(security::SecurityError::Unavailable(error)) => {
            eprintln!("sloppy: Mirroring is unavailable; the plugin will still run. {error}");
            return Ok(());
        }
        Err(error) => return Err(error.to_string()),
    };
    let response = match client
        .get(format!("{endpoint}/v1/identity"))
        .timeout(std::time::Duration::from_secs(3))
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            eprintln!(
                "sloppy: protocol compatibility check unavailable: {}; native adapter will still run",
                error.without_url()
            );
            return Ok(());
        }
        Err(error) => {
            return Err(format!(
                "encrypted protocol preflight failed after certificate pinning; the certificate may have changed or TLS failed: {}",
                error.without_url()
            ));
        }
    };
    if !response.status().is_success() {
        return Err(format!("Sloppy health check failed: {}", response.status()));
    }
    let health: Value = response
        .json()
        .await
        .map_err(|error| format!("invalid Sloppy health response: {error}"))?;
    if health["service"] != "SloppyService"
        || connection
            .as_ref()
            .is_some_and(|connection| health["instance_id"] != connection.instance_id.to_string())
    {
        return Err(
            "Sloppy health response does not match its discovery; restart Sloppy and retry".into(),
        );
    }
    let versions: Vec<u32> = serde_json::from_value(health["supported_protocol_versions"].clone())
        .map_err(|_| "Sloppy does not advertise valid supported protocol versions; update and restart Sloppy before running plugins".to_owned())?;
    if versions.is_empty() || versions.contains(&0) {
        return Err("Sloppy advertises an invalid supported protocol version list; update and restart Sloppy".into());
    }
    if !versions.contains(&manifest.protocol_version) {
        return Err(format!(
            "protocol version mismatch: plugin '{}' requires version {}, but Sloppy supports {:?}; update the plugin to a version compatible with Sloppy",
            manifest.plugin.id, manifest.protocol_version, versions,
        ));
    }
    let installed = health["installed_plugin_versions"].as_array().ok_or(
        "Sloppy did not advertise its installed plugin versions; update and restart Sloppy",
    )?;
    let exact = sloppy_protocol::plugin::selector(&manifest.plugin.id, &manifest.plugin.version);
    if !installed.contains(&json!(exact)) {
        let available = installed
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|item| sloppy_protocol::plugin::split_selector(item).ok())
            .filter(|(id, _)| *id == manifest.plugin.id)
            .filter_map(|(_, version)| version.map(String::from))
            .collect::<Vec<_>>();
        return Err(sloppy_protocol::plugin::version_mismatch_message(
            &manifest.plugin.id,
            Some(&manifest.plugin.version),
            &available,
        ));
    }
    if let Some(actions) = &manifest.actions
        && !health["supported_actions_versions"]
            .as_array()
            .is_some_and(|versions| versions.contains(&json!(actions.catalog.actions_version)))
    {
        return Err(
            "Sloppy does not support this plugin's Actions protocol; update and restart Sloppy"
                .into(),
        );
    }
    Ok(())
}

pub(crate) async fn register_descriptor(
    client: &Client,
    connection: &Connection,
    manifest: &PluginManifest,
) -> Result<(), String> {
    if manifest.actions.is_some() {
        request(
            client,
            connection,
            "/v1/plugins/manifest",
            serde_json::to_value(manifest).map_err(|e| e.to_string())?,
        )
        .await?;
        return Ok(());
    }
    let descriptor = serde_json::to_value(&manifest.plugin).map_err(|error| error.to_string())?;
    let response = client
        .get(format!("{}/v1/plugins", connection.base_url))
        .bearer_auth(&connection.token)
        .send()
        .await
        .map_err(service_transport_error)?;
    if !response.status().is_success() {
        return Err(service_status_error(response.status(), None));
    }
    let catalog: Value = response.json().await.map_err(|_| "Sloppy returned an unreadable plugin list. Restart Sloppy and check that the CLI and service versions are compatible.")?;
    let records = catalog.as_array().ok_or("Sloppy returned an invalid plugin list. Restart Sloppy and check that the CLI and service versions are compatible.")?;
    if records.iter().any(|record| record["plugin"] == descriptor) {
        return Ok(());
    }
    request(client, connection, "/v1/plugins", descriptor).await?;
    Ok(())
}

pub(crate) async fn request(
    client: &Client,
    connection: &Connection,
    path: &str,
    body: Value,
) -> Result<Value, String> {
    let response = client
        .post(format!("{}{path}", connection.base_url))
        .bearer_auth(&connection.token)
        .json(&body)
        .send()
        .await
        .map_err(service_transport_error)?;
    let status = response.status();
    let reply: Value = response
        .json()
        .await
        .map_err(|_| {
            if status.is_success() {
                "Sloppy accepted the plugin update but returned an unreadable confirmation. Check the plugin's setting in Sloppy before retrying.".into()
            } else {
                service_status_error(status, Some("Sloppy returned an unreadable response. Check that the CLI and service versions are compatible."))
            }
        })?;
    if !status.is_success() {
        return Err(service_status_error(status, reply["error"].as_str()));
    }
    Ok(reply)
}

fn service_transport_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "Sloppy did not confirm the service update before the connection timed out. Check the service, then retry the same enable or disable command.".into()
    } else {
        "The connection to the Sloppy service failed while updating plugin settings. Check that the service is running and its configured address is reachable, then retry the same command.".into()
    }
}

fn service_status_error(status: reqwest::StatusCode, detail: Option<&str>) -> String {
    match status.as_u16() {
        401 => "Sloppy rejected the local service credentials. Restart Sloppy to refresh its connection file, then retry. If using a custom connection file, check that it belongs to the running service.".into(),
        403 => "Sloppy denied this plugin update. Review the CLI client's approval and permissions in Sloppy, then retry.".into(),
        404 => "The Sloppy service does not recognize this plugin operation. Check that the CLI and service versions are compatible.".into(),
        _ => format!("Sloppy could not complete the plugin update (HTTP {status}): {}", detail.unwrap_or("check the service and retry")),
    }
}

struct Execution {
    id: String,
    directory: PathBuf,
}

impl Execution {
    fn create() -> Result<Self, String> {
        let id = uuid::Uuid::new_v4().to_string();
        let path = std::env::temp_dir().join(format!("sloppy-execution-{id}"));
        fs::create_dir(&path).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .map_err(|error| error.to_string())?;
        }
        Ok(Self {
            id,
            directory: path,
        })
    }
}

impl Drop for Execution {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.directory) {
            eprintln!("sloppy: execution directory cleanup failed: {error}");
        }
    }
}
