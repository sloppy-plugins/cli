//! Standalone plugin installation and receiver API client. No Sloppy receiver implementation.
use reqwest::StatusCode;
use serde_json::{Value, json};
use sloppy_protocol::{connection::Connection, storage::private_json};
use std::{fs, path::PathBuf};
use uuid::Uuid;
pub mod engine;
pub mod ffi;
mod host;
mod local;
pub mod migration;
pub mod transaction;
struct HostConfig {
    connection_file: PathBuf,
}
pub struct PluginHost {
    plugin_manager: engine::Manager,
    runtime: tokio::runtime::Runtime,
    config: HostConfig,
    management_remote: Option<PathBuf>,
    _instance_lock: fs::File,
}
impl Drop for PluginHost {
    fn drop(&mut self) {
        self.plugin_manager.shutdown();
        if let Some(directory) = self.config.connection_file.parent()
            && let Err(error) = fs::remove_dir_all(directory)
        {
            eprintln!("Management host cleanup: {error}");
        }
    }
}

#[cfg(test)]
mod tests;
