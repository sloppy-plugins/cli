use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sloppy_protocol::{now_ms, storage::private_json};
use url::Url;

pub mod tls;

pub fn fingerprint(certificate_der: &[u8]) -> String {
    format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(Sha256::digest(certificate_der))
    )
}

pub fn validate_fingerprint(value: &str) -> Result<(), String> {
    let valid = value.strip_prefix("SHA256:").is_some_and(|encoded| {
        STANDARD_NO_PAD
            .decode(encoded)
            .is_ok_and(|bytes| bytes.len() == 32 && STANDARD_NO_PAD.encode(bytes) == encoded)
    });
    if !valid {
        return Err(
            "client fingerprint must be SHA256: followed by an unpadded Base64 SHA-256 digest"
                .into(),
        );
    }
    Ok(())
}

pub fn certificate_pem(certificate_der: &[u8]) -> String {
    let encoded = STANDARD.encode(certificate_der);
    let lines = encoded
        .as_bytes()
        .chunks(64)
        .map(|line| String::from_utf8_lossy(line).into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    format!("-----BEGIN CERTIFICATE-----\n{lines}\n-----END CERTIFICATE-----\n")
}

pub fn certificate_name(certificate_der: &[u8]) -> Result<String, String> {
    let (remaining, certificate) = x509_parser::parse_x509_certificate(certificate_der)
        .map_err(|error| format!("invalid peer certificate: {error}"))?;
    if !remaining.is_empty() {
        return Err("unexpected data after peer certificate".into());
    }
    let name = certificate
        .subject()
        .iter_common_name()
        .next()
        .and_then(|attribute| attribute.as_str().ok())
        .unwrap_or("Unnamed client");
    Ok(name
        .chars()
        .filter(|ch| !ch.is_control())
        .take(256)
        .collect())
}

pub fn profile_name(application: &str, plugin: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(application.as_bytes());
    digest.update([0]);
    digest.update(plugin.as_bytes());
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn canonical_endpoint(endpoint: &str) -> Result<String, String> {
    let url = Url::parse(endpoint).map_err(|error| format!("invalid service endpoint: {error}"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || url.port() == Some(0)
        || endpoint.chars().any(|ch| ch.is_control() || ch == ' ')
    {
        return Err(
            "service endpoint must be an HTTPS authority without credentials or a path".into(),
        );
    }
    Ok(url.origin().ascii_serialization())
}

// Not Debug: an identity contains private key material.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub version: u32,
    pub name: String,
    pub certificate_pem: String,
    pub private_key_pem: String,
}

impl Identity {
    pub fn generate(name: &str) -> Result<Self, String> {
        if name.trim().is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            return Err(
                "certificate name must be nonempty, at most 64 bytes, and contain no controls"
                    .into(),
            );
        }
        let key = KeyPair::generate().map_err(|error| error.to_string())?;
        let mut params =
            CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into(), "::1".into()])
                .map_err(|error| error.to_string())?;
        params.distinguished_name.push(DnType::CommonName, name);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![
            ExtendedKeyUsagePurpose::ClientAuth,
            ExtendedKeyUsagePurpose::ServerAuth,
        ];
        let certificate = params
            .self_signed(&key)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            version: 1,
            name: name.into(),
            certificate_pem: certificate.pem(),
            private_key_pem: key.serialize_pem(),
        })
    }

    pub fn certificate(&self) -> Result<CertificateDer<'static>, String> {
        CertificateDer::from_pem_slice(self.certificate_pem.as_bytes())
            .map_err(|error| format!("invalid identity certificate: {error}"))
    }

    pub fn private_key(&self) -> Result<PrivateKeyDer<'static>, String> {
        PrivateKeyDer::from_pem_slice(self.private_key_pem.as_bytes())
            .map_err(|error| format!("invalid identity private key: {error}"))
    }

    pub fn fingerprint(&self) -> Result<String, String> {
        Ok(fingerprint(self.certificate()?.as_ref()))
    }

    fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("unsupported identity version".into());
        }
        rustls::sign::CertifiedKey::from_der(
            vec![self.certificate()?],
            self.private_key()?,
            &rustls::crypto::ring::default_provider(),
        )
        .map_err(|error| format!("invalid identity key pair: {error}"))?;
        Ok(())
    }

    pub fn load_or_create(directory: &Path, name: &str) -> Result<Self, String> {
        let _lock = DirectoryLock::acquire(directory)?;
        let file = directory.join("identity.json");
        match fs::read(&file) {
            Ok(bytes) => {
                let identity: Self = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("invalid identity file: {error}"))?;
                identity.validate()?;
                Ok(identity)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let identity = Self::generate(name)?;
                private_json(&file, &identity)?;
                Ok(identity)
            }
            Err(error) => Err(format!("cannot read identity: {error}")),
        }
    }

    pub fn regenerate(directory: &Path, name: &str) -> Result<Self, String> {
        let _lock = DirectoryLock::acquire(directory)?;
        let identity = Self::generate(name)?;
        private_json(&directory.join("identity.json"), &identity)?;
        Ok(identity)
    }
}

// Shared with the SDKs: mkdir is atomic across processes and languages. Never steal
// an old lock by age: its owner could be paused in the middle of a trust update.
struct DirectoryLock(PathBuf);

impl DirectoryLock {
    fn acquire(directory: &Path) -> Result<Self, String> {
        fs::create_dir_all(directory)
            .map_err(|error| format!("cannot create identity directory: {error}"))?;
        let path = directory.join(".security-lock");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "security storage is locked: {}; if its owner exited, remove this empty lock directory",
                            path.display()
                        ));
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(error) => return Err(format!("cannot lock security storage: {error}")),
            }
        }
    }
}

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir(&self.0) {
            eprintln!(
                "cannot release security storage lock {}: {error}",
                self.0.display()
            );
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct KnownService {
    pub endpoint: String,
    pub fingerprint: String,
    pub certificate_pem: String,
    pub name: String,
    pub created_at_ms: u128,
    pub last_connected_at_ms: Option<u128>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct KnownServices {
    version: u32,
    services: BTreeMap<String, KnownService>,
}

pub struct TrustStore {
    directory: PathBuf,
}

impl TrustStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    fn read(&self) -> Result<KnownServices, String> {
        match fs::read(self.directory.join("known_sloppy")) {
            Ok(bytes) => {
                let known: KnownServices = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("invalid known_sloppy: {error}"))?;
                if known.version != 1 {
                    return Err("unsupported known_sloppy version".into());
                }
                for (endpoint, entry) in &known.services {
                    let cert = CertificateDer::from_pem_slice(entry.certificate_pem.as_bytes())
                        .map_err(|error| format!("invalid known service certificate: {error}"))?;
                    if canonical_endpoint(endpoint)? != *endpoint
                        || entry.endpoint != *endpoint
                        || fingerprint(cert.as_ref()) != entry.fingerprint
                    {
                        return Err("inconsistent known_sloppy entry".into());
                    }
                }
                Ok(known)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(KnownServices {
                version: 1,
                services: BTreeMap::new(),
            }),
            Err(error) => Err(format!("cannot read known_sloppy: {error}")),
        }
    }

    pub fn list(&self) -> Result<Vec<KnownService>, String> {
        let _lock = DirectoryLock::acquire(&self.directory)?;
        Ok(self.read()?.services.into_values().collect())
    }

    pub fn get(&self, endpoint: &str) -> Result<Option<KnownService>, String> {
        let endpoint = canonical_endpoint(endpoint)?;
        let _lock = DirectoryLock::acquire(&self.directory)?;
        Ok(self.read()?.services.remove(&endpoint))
    }

    pub fn remember(
        &self,
        endpoint: &str,
        certificate_pem: &str,
        name: &str,
        expected_old_fingerprint: Option<&str>,
    ) -> Result<KnownService, String> {
        let endpoint = canonical_endpoint(endpoint)?;
        let certificate = CertificateDer::from_pem_slice(certificate_pem.as_bytes())
            .map_err(|error| format!("invalid service certificate: {error}"))?;
        let fingerprint = fingerprint(certificate.as_ref());
        let _lock = DirectoryLock::acquire(&self.directory)?;
        let mut known = self.read()?;
        let old = known.services.get(&endpoint);
        if old.map(|entry| entry.fingerprint.as_str()) != expected_old_fingerprint {
            return Err(
                "known service changed; explicit approval of its current fingerprint is required"
                    .into(),
            );
        }
        let entry = KnownService {
            endpoint: endpoint.clone(),
            fingerprint,
            certificate_pem: certificate_pem.into(),
            name: name.into(),
            created_at_ms: old.map_or_else(now_ms, |entry| entry.created_at_ms),
            last_connected_at_ms: None,
        };
        known.services.insert(endpoint, entry.clone());
        private_json(&self.directory.join("known_sloppy"), &known)?;
        Ok(entry)
    }

    pub fn remove(&self, endpoint: &str, expected_fingerprint: &str) -> Result<(), String> {
        let endpoint = canonical_endpoint(endpoint)?;
        let _lock = DirectoryLock::acquire(&self.directory)?;
        let mut known = self.read()?;
        if known
            .services
            .get(&endpoint)
            .map(|entry| entry.fingerprint.as_str())
            != Some(expected_fingerprint)
        {
            return Err("known service changed; fingerprint does not match".into());
        }
        known.services.remove(&endpoint);
        private_json(&self.directory.join("known_sloppy"), &known)
    }
}

#[cfg(feature = "client")]
pub mod client;
#[cfg(test)]
mod tests;
