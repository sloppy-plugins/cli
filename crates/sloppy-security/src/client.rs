use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use crate::{Identity, KnownService, TrustStore, canonical_endpoint, certificate_pem, fingerprint};
use reqwest::Client;
use sloppy_protocol::connection::data_directory;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

pub enum SecurityError {
    Unavailable(String),
    Trust(String),
}

impl std::fmt::Display for SecurityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) => write!(
                formatter,
                "Cannot connect to the Sloppy service. Check that the server is running and its address is reachable. For a local service, open Sloppy Settings and turn on \"Enable Sloppy service server\". Details: {message}"
            ),
            Self::Trust(message) => formatter.write_str(message),
        }
    }
}

pub struct TrustContext {
    pub profile: String,
    directory: PathBuf,
    name: String,
}

impl TrustContext {
    pub fn new(profile: &str, name: &str) -> Result<Self, String> {
        if profile.is_empty()
            || profile.len() > 128
            || !profile
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(
                "identity profile must contain 1-128 letters, digits, underscores, or hyphens"
                    .into(),
            );
        }
        Self::in_directory(profile, name, &data_directory()?)
    }

    pub fn in_directory(profile: &str, name: &str, root: &std::path::Path) -> Result<Self, String> {
        if profile.is_empty()
            || profile.len() > 128
            || !profile
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("Invalid identity profile".into());
        }
        Ok(Self {
            profile: profile.into(),
            directory: root.join("identities").join(profile),
            name: name.into(),
        })
    }

    pub fn directory(&self) -> &std::path::Path {
        &self.directory
    }

    fn store(&self) -> TrustStore {
        TrustStore::new(&self.directory)
    }

    async fn probe(endpoint: &str) -> Result<(String, String, String), SecurityError> {
        let endpoint = canonical_endpoint(endpoint).map_err(SecurityError::Trust)?;
        let url =
            url::Url::parse(&endpoint).map_err(|error| SecurityError::Trust(error.to_string()))?;
        let host = url
            .host_str()
            .ok_or_else(|| SecurityError::Trust("service host missing".into()))?
            .trim_matches(['[', ']']);
        let stream = tokio::time::timeout(
            Duration::from_secs(5),
            TcpStream::connect((
                host,
                url.port_or_known_default()
                    .ok_or_else(|| SecurityError::Trust("service port missing".into()))?,
            )),
        )
        .await
        .map_err(|_| SecurityError::Unavailable("Sloppy TLS connection timed out".into()))?
        .map_err(|error| SecurityError::Unavailable(format!("cannot reach Sloppy: {error}")))?;
        let (config, captured) = crate::tls::probe_config().map_err(SecurityError::Trust)?;
        let server_name = rustls::pki_types::ServerName::try_from(host.to_owned())
            .map_err(|error| SecurityError::Trust(format!("invalid service host: {error}")))?;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            TlsConnector::from(Arc::new(config)).connect(server_name, stream),
        )
        .await;
        let certificate = captured.lock().map_err(|_| SecurityError::Trust("certificate probe lock poisoned".into()))?
            .clone().ok_or_else(|| match result {
                Err(_) => SecurityError::Unavailable("Sloppy TLS certificate probe timed out".into()),
                Ok(Err(error)) => SecurityError::Trust(format!("cannot obtain a Sloppy TLS certificate: {error}; update Sloppy if it still uses plaintext")),
                Ok(Ok(_)) => SecurityError::Trust("certificate probe unexpectedly completed without a certificate".into()),
            })?;
        let name = crate::certificate_name(certificate.as_ref()).map_err(SecurityError::Trust)?;
        Ok((
            fingerprint(certificate.as_ref()),
            certificate_pem(certificate.as_ref()),
            name,
        ))
    }

    async fn trusted(&self, endpoint: &str) -> Result<KnownService, SecurityError> {
        let endpoint = canonical_endpoint(endpoint).map_err(SecurityError::Trust)?;
        let (sha, pem, name) = Self::probe(&endpoint).await?;
        let store = self.store();
        if let Some(known) = store.get(&endpoint).map_err(SecurityError::Trust)? {
            if known.fingerprint != sha {
                return Err(SecurityError::Trust(format!(
                    "Sloppy certificate CHANGED at {endpoint}\nExpected: {}\nReceived: {sha}\nVerify the new fingerprint in Sloppy Settings, then explicitly replace it:\nsloppy --identity-profile {} trust replace '{endpoint}' '{}' '{sha}'",
                    known.fingerprint, self.profile, known.fingerprint
                )));
            }
            return Ok(known);
        }
        eprintln!(
            "Sloppy service: {endpoint}\nUnverified certificate name: {name}\nSHA-256: {sha}"
        );
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err(SecurityError::Trust(format!(
                "server certificate requires explicit approval from an interactive terminal; after verifying it, run:\nsloppy --identity-profile {} trust approve '{endpoint}' '{sha}'",
                self.profile
            )));
        }
        eprint!("Compare this fingerprint with Sloppy Settings. Trust and remember it? [yes/no] ");
        io::stderr()
            .flush()
            .map_err(|error| SecurityError::Trust(error.to_string()))?;
        let mut answer = String::new();
        io::stdin()
            .read_line(&mut answer)
            .map_err(|error| SecurityError::Trust(error.to_string()))?;
        if answer.trim() != "yes" {
            return Err(SecurityError::Trust(
                "server certificate was not approved".into(),
            ));
        }
        store
            .remember(&endpoint, &pem, &name, None)
            .map_err(SecurityError::Trust)
    }

    pub async fn http_client(&self, endpoint: &str, mutual: bool) -> Result<Client, SecurityError> {
        let identity =
            Identity::load_or_create(&self.directory, &self.name).map_err(SecurityError::Trust)?;
        let service = self.trusted(endpoint).await?;
        let config = if mutual {
            crate::tls::client_config(&identity, &service.fingerprint)
        } else {
            crate::tls::anonymous_client_config(&service.fingerprint)
        }
        .map_err(SecurityError::Trust)?;
        Client::builder()
            .no_proxy()
            .https_only(true)
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .tls_backend_preconfigured(config)
            .timeout(Duration::from_secs(125))
            .build()
            .map_err(|error| {
                SecurityError::Trust(format!("cannot create encrypted service client: {error}"))
            })
    }
    pub fn inherit_service_pin(&self, approved: &Self, endpoint: &str) -> Result<(), String> {
        let known = approved
            .store()
            .get(endpoint)?
            .ok_or("The service has not been approved by this CLI identity")?;
        if let Some(existing) = self.store().get(endpoint)? {
            if existing.fingerprint != known.fingerprint {
                return Err(format!(
                    "The existing server pin for profile '{}' differs; replace it explicitly before using this plugin version",
                    self.profile
                ));
            }
        } else {
            self.store()
                .remember(&known.endpoint, &known.certificate_pem, &known.name, None)?;
        }
        Ok(())
    }

    pub async fn command(&self, args: &[String]) -> Result<(), String> {
        let identity = Identity::load_or_create(&self.directory, &self.name)?;
        match args.first().map(String::as_str) {
            Some("fingerprint") if args.len() == 1 => println!("{}", identity.fingerprint()?),
            Some("regenerate-certificate") if args.len() == 1 => {
                println!("{}", Identity::regenerate(&self.directory, &self.name)?.fingerprint()?);
                eprintln!("Client identity regenerated. Restart clients using profile '{}' and approve the new fingerprint in Sloppy. Existing connections in other processes retain their old key until disconnected.", self.profile);
            }
            Some("list") if args.len() == 1 => {
                for service in self.store().list()? {
                    println!("{}\t{}\t{}", service.endpoint, service.fingerprint, service.name);
                }
            }
            Some("remove") if args.len() == 3 => self.store().remove(&args[1], &args[2])?,
            Some(operation @ ("approve" | "replace")) if (operation == "approve" && args.len() == 3) || (operation == "replace" && args.len() == 4) => {
                let endpoint = canonical_endpoint(&args[1])?;
                let (sha, pem, name) = Self::probe(&endpoint).await.map_err(|error| error.to_string())?;
                let expected_new = args.last().ok_or("new fingerprint missing")?;
                if &sha != expected_new { return Err(format!("presented service fingerprint is {sha}, not {expected_new}; nothing was changed")); }
                let previous = if operation == "replace" { Some(args[2].as_str()) } else { None };
                self.store().remember(&endpoint, &pem, &name, previous)?;
                println!("Remembered {endpoint} {sha}");
            }
            _ => return Err("usage: sloppy [--identity-profile PROFILE] trust list|fingerprint|regenerate-certificate|approve URL SHA|replace URL OLD_SHA NEW_SHA|remove URL SHA".into()),
        }
        Ok(())
    }
}
