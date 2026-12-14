use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u32 = 1;
pub const LOCAL_SERVICE_HELP: &str = "Local Sloppy service is unavailable. Open Sloppy and turn on \"Enable Sloppy service server\" in Settings.";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub protocol_version: u32,
    pub service: String,
    pub instance_id: Uuid,
    pub base_url: String,
    pub token: String,
}

impl Connection {
    pub fn read(path: &Path) -> Result<Self, String> {
        let bytes = fs::read(path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!(
                "{LOCAL_SERVICE_HELP} No connection file was found at {}. If you configured a custom connection file, check its path.", path.display()
            ),
            std::io::ErrorKind::PermissionDenied => format!(
                "Cannot read the Sloppy connection file at {}: permission denied. Check the file's permissions and the configured connection path.", path.display()
            ),
            _ => format!("Cannot read the Sloppy connection file at {}: {error}. Check the configured path and that the file is readable.", path.display()),
        })?;
        Self::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let connection: Self = serde_json::from_slice(bytes).map_err(|_| {
            "The Sloppy connection file is not valid service discovery JSON. Restart Sloppy to recreate it, or check the configured connection file.".to_owned()
        })?;
        if connection.protocol_version != PROTOCOL_VERSION || connection.service != "SloppyService"
        {
            return Err("The Sloppy connection file uses an unsupported service protocol. Update Sloppy and the CLI to compatible versions, then restart Sloppy.".into());
        }
        let url = url::Url::parse(&connection.base_url).map_err(|_| "The Sloppy connection file has an invalid service address. Restart Sloppy to recreate it, or check the configured connection file.")?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || url.port_or_known_default() == Some(0)
            || connection.token.len() != 64
            || !connection
                .token
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(
                "The Sloppy connection file has an invalid HTTPS address or service credential. Restart Sloppy to recreate it, or check the configured connection file.".into(),
            );
        }
        Ok(connection)
    }
}

pub fn data_directory() -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(|path| PathBuf::from(path).join("Sloppy"))
            .ok_or_else(|| "APPDATA is not set".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        #[cfg(target_os = "macos")]
        {
            Ok(PathBuf::from(home).join("Library/Application Support/Sloppy"))
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(home).join(".local/share"))
                .join("sloppy"))
        }
    }
}

pub fn default_connection_file() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("SLOPPY_CONNECTION_FILE") {
        return Ok(path.into());
    }
    Ok(data_directory()?.join("connection.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn connection() -> Connection {
        Connection {
            protocol_version: 1,
            service: "SloppyService".into(),
            instance_id: Uuid::new_v4(),
            base_url: "https://127.0.0.1:8787".into(),
            token: "a".repeat(64),
        }
    }
    #[test]
    fn discovery_rejects_plaintext_urls_paths_and_wrong_protocol() {
        let mut value = connection();
        for url in [
            "http://127.0.0.1:8787",
            "http://example.com:8787",
            "https://127.0.0.1:0",
            "https://127.0.0.1:8787/path",
            "https://127.0.0.1:8787?token=x",
            "https://user@example.com",
            "https://example.com/#secret",
        ] {
            value.base_url = url.into();
            assert!(Connection::parse(&serde_json::to_vec(&value).unwrap()).is_err());
        }
        value = connection();
        assert_eq!(
            Connection::parse(&serde_json::to_vec(&value).unwrap()).unwrap(),
            value
        );
        value.protocol_version = 2;
        assert!(Connection::parse(&serde_json::to_vec(&value).unwrap()).is_err());
    }
    #[test]
    fn tokens_are_header_safe_and_never_part_of_urls() {
        let mut value = connection();
        value.token = "a".repeat(32);
        assert!(Connection::parse(&serde_json::to_vec(&value).unwrap()).is_err());
        value.token = "\r\n".repeat(32);
        assert!(Connection::parse(&serde_json::to_vec(&value).unwrap()).is_err());
    }

    #[test]
    fn missing_discovery_explains_service_setup_and_custom_paths() {
        let path = std::env::temp_dir().join(format!("sloppy-missing-{}.json", Uuid::new_v4()));
        let error = Connection::read(&path).unwrap_err();
        assert!(error.contains("Enable Sloppy service server"));
        assert!(error.contains("custom connection file"));
        assert!(!error.contains("os error"));
        assert!(!error.contains("Sloppy is not running"));
    }

    #[test]
    fn malformed_discovery_gives_recovery_without_echoing_credentials() {
        let error =
            Connection::parse(br#"{"token":"DO_NOT_ECHO_PRIVATE_TOKEN", broken}"#).unwrap_err();
        assert!(error.contains("Restart Sloppy"));
        assert!(!error.contains("DO_NOT_ECHO_PRIVATE_TOKEN"));
    }
}
