use super::*;
use std::sync::Arc;

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("sloppy-security-{}", uuid::Uuid::new_v4())))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn identity_is_stable_and_rotation_changes_both_key_and_fingerprint() {
    let directory = TestDirectory::new();
    let first = Identity::load_or_create(&directory.0, "test client").unwrap();
    let second = Identity::load_or_create(&directory.0, "other name").unwrap();
    assert_eq!(first.fingerprint().unwrap(), second.fingerprint().unwrap());
    assert_eq!(first.private_key_pem, second.private_key_pem);
    let rotated = Identity::regenerate(&directory.0, "test client").unwrap();
    assert_ne!(first.fingerprint().unwrap(), rotated.fingerprint().unwrap());
    assert_ne!(first.private_key_pem, rotated.private_key_pem);
    rotated.validate().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(directory.0.join("identity.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn corrupt_or_mismatched_identity_is_not_silently_regenerated() {
    let directory = TestDirectory::new();
    let mut identity = Identity::load_or_create(&directory.0, "client").unwrap();
    identity.private_key_pem = Identity::generate("other").unwrap().private_key_pem;
    private_json(&directory.0.join("identity.json"), &identity).unwrap();
    assert!(Identity::load_or_create(&directory.0, "client").is_err());
    fs::write(directory.0.join("identity.json"), b"{").unwrap();
    assert!(Identity::load_or_create(&directory.0, "client").is_err());
}

#[test]
fn known_service_requires_explicit_compare_and_swap_for_replacement_and_removal() {
    let directory = TestDirectory::new();
    let store = TrustStore::new(&directory.0);
    let first = Identity::generate("service").unwrap();
    let second = Identity::generate("rotated service").unwrap();
    let endpoint = "https://127.0.0.1:8787";
    let initial = store
        .remember(endpoint, &first.certificate_pem, "local", None)
        .unwrap();
    assert!(
        store
            .remember(endpoint, &second.certificate_pem, "local", None)
            .is_err()
    );
    assert!(
        store
            .remember(endpoint, &second.certificate_pem, "local", Some("wrong"))
            .is_err()
    );
    assert_eq!(store.get(endpoint).unwrap().unwrap(), initial);
    let replacement = store
        .remember(
            endpoint,
            &second.certificate_pem,
            "local",
            Some(&initial.fingerprint),
        )
        .unwrap();
    assert_ne!(replacement.fingerprint, initial.fingerprint);
    assert!(store.remove(endpoint, &initial.fingerprint).is_err());
    store.remove(endpoint, &replacement.fingerprint).unwrap();
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn endpoints_cannot_downgrade_or_smuggle_credentials_or_paths() {
    for endpoint in [
        "http://localhost:8787",
        "https://user@localhost",
        "https://localhost/path",
        "https://localhost/?token=x",
        "https://localhost/#x",
        "wss://localhost:8787",
        "https://localhost:0",
        "https://local\nhost",
    ] {
        assert!(canonical_endpoint(endpoint).is_err(), "{endpoint}");
    }
    assert_eq!(
        canonical_endpoint("https://LOCALHOST:443/").unwrap(),
        "https://localhost"
    );
    assert_eq!(
        canonical_endpoint("https://[::1]:8787").unwrap(),
        "https://[::1]:8787"
    );
}

#[test]
fn certificate_names_are_limited_to_64_utf8_bytes() {
    assert!(Identity::generate(&"x".repeat(64)).is_ok());
    for name in ["x".repeat(65), "\u{e9}".repeat(33), "bad\nname".into()] {
        assert!(Identity::generate(&name).is_err());
    }
}

#[test]
fn fingerprint_matches_sha256_standard_base64_without_padding() {
    assert_eq!(
        fingerprint(b"abc"),
        "SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0"
    );
    assert_ne!(profile_name("ab", "c"), profile_name("a", "bc"));
}

#[test]
fn manual_fingerprints_require_canonical_full_sha256_digests() {
    let valid = fingerprint(b"abc");
    assert!(validate_fingerprint(&valid).is_ok());
    for invalid in [
        String::new(),
        valid.replace("SHA256:", ""),
        valid.to_lowercase(),
        format!("{valid}="),
        format!("{valid}\n"),
        "SHA256:abc".into(),
        "SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa1".into(),
    ] {
        assert!(validate_fingerprint(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn concurrent_initial_generation_uses_one_identity() {
    let directory = TestDirectory::new();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let path = directory.0.clone();
            thread::spawn(move || {
                Identity::load_or_create(&path, "client")
                    .unwrap()
                    .fingerprint()
                    .unwrap()
            })
        })
        .collect();
    let fingerprints: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert!(fingerprints.iter().all(|value| value == &fingerprints[0]));
}

fn handshake(
    client: rustls::ClientConfig,
    server: rustls::ServerConfig,
) -> Result<(rustls::ClientConnection, rustls::ServerConnection), rustls::Error> {
    use std::io::Cursor;
    let mut client =
        rustls::ClientConnection::new(Arc::new(client), "localhost".try_into().unwrap())?;
    let mut server = rustls::ServerConnection::new(Arc::new(server))?;
    for _ in 0..20 {
        let mut bytes = Vec::new();
        client.write_tls(&mut bytes).unwrap();
        server.read_tls(&mut Cursor::new(bytes)).unwrap();
        server.process_new_packets()?;
        let mut bytes = Vec::new();
        server.write_tls(&mut bytes).unwrap();
        client.read_tls(&mut Cursor::new(bytes)).unwrap();
        client.process_new_packets()?;
        if !server.is_handshaking() && !client.is_handshaking() {
            return Ok((client, server));
        }
    }
    panic!("handshake made no progress");
}

#[test]
fn mutual_tls_proves_identity_and_rejects_changed_server_certificate() {
    let service = Identity::generate("Sloppy").unwrap();
    let client = Identity::generate("test client").unwrap();
    let (connection, server) = handshake(
        tls::client_config(&client, &service.fingerprint().unwrap()).unwrap(),
        tls::server_config(&service).unwrap(),
    )
    .unwrap();
    assert_eq!(
        connection.protocol_version(),
        Some(rustls::ProtocolVersion::TLSv1_3)
    );
    assert_eq!(
        fingerprint(server.peer_certificates().unwrap()[0].as_ref()),
        client.fingerprint().unwrap()
    );
    assert_eq!(
        certificate_name(server.peer_certificates().unwrap()[0].as_ref()).unwrap(),
        "test client"
    );
    let changed = Identity::generate("changed").unwrap();
    assert!(
        handshake(
            tls::client_config(&client, &service.fingerprint().unwrap()).unwrap(),
            tls::server_config(&changed).unwrap(),
        )
        .is_err()
    );
}

#[test]
fn server_probe_captures_certificate_but_cannot_establish_a_connection() {
    let service = Identity::generate("Sloppy").unwrap();
    let (probe, captured) = tls::probe_config().unwrap();
    assert!(handshake(probe, tls::server_config(&service).unwrap()).is_err());
    assert_eq!(
        fingerprint(captured.lock().unwrap().as_ref().unwrap().as_ref()),
        service.fingerprint().unwrap()
    );
}
