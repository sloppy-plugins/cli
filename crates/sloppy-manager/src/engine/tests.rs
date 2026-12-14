use super::*;
use std::time::{Duration, Instant};
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("sloppy-manager-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn manifest(version: &str, keys: &[&str]) -> Value {
    json!({"manifest_version":1,"protocol_version":1,"plugin":{"id":"example","name":"Example","version":version},
    "runtime":{"kind":"process","executables":{sloppy_protocol::plugin::platform_key():"adapter.py"}},
    "actions":{"provider_key":"default","catalog":{"actions_version":1,"actions":keys.iter().map(|key|json!({"key":key,"title":key,"input_schema":{"type":"object","properties":{},"additionalProperties":false}})).collect::<Vec<_>>()}}})
}
fn package(root: &Path, version: &str, keys: &[&str]) -> PathBuf {
    let dir = root.join(version);
    fs::create_dir_all(&dir).unwrap();
    private_json(&dir.join("plugin.json"), &manifest(version, keys)).unwrap();
    fs::write(dir.join("adapter.py"), "print('ready')\n").unwrap();
    dir
}
fn ready(manager: &Manager, id: Uuid) -> Job {
    let start = Instant::now();
    loop {
        let job = manager.jobs.lock().unwrap().get(&id).unwrap().clone();
        if job.state != "running" {
            return job;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "Timed out: {} {}",
            job.phase,
            job.detail
        );
        thread::sleep(Duration::from_millis(15));
    }
}
#[test]
fn cancellation_and_failed_initialization_preserve_the_index_and_delete_private_work() {
    let root = Directory::new();
    let source = Directory::new();
    let manager = Manager::new(&root.0).unwrap();
    let package = package(&source.0, "1.0.0", &[]);
    let mut manifest = manifest("1.0.0", &[]);
    manifest["initialization"] =
        json!([{"kind":"command","program":"sloppy-this-program-does-not-exist","arguments":[]}]);
    private_json(&package.join("plugin.json"), &manifest).unwrap();
    let id = manager.prepare_local(package.clone()).unwrap();
    let job = ready(&manager, id);
    assert_eq!(job.state, "failed");
    assert!(job.error.unwrap().contains("unavailable"));
    assert!(
        !root
            .0
            .join("cli/plugins")
            .read_dir()
            .unwrap()
            .any(|e| e.unwrap().path().is_dir())
    );
    assert!(!root.0.join("cli/plugins.json").exists());
    manifest["initialization"] = json!([]);
    private_json(&package.join("plugin.json"), &manifest).unwrap();
    let id = manager.prepare_local(package).unwrap();
    let job = ready(&manager, id);
    assert_eq!(job.state, "ready");
    let path = job.prepared.unwrap().directory;
    manager.cancel(id).unwrap();
    assert!(!path.exists());
    assert!(!root.0.join("cli/plugins.json").exists());
}
#[test]
fn accepted_transaction_finishes_after_a_crash_and_invalid_paths_are_refused() {
    let root = Directory::new();
    let path = root.0.join("actions.json");
    private_json(&path, &json!({"revision":1})).unwrap();
    private_json(
        &root.0.join("plugin-transaction.json"),
        &vec![FileChange {
            path: path.clone(),
            before: Some(json!({"revision":1})),
            after: Some(json!({"revision":2})),
        }],
    )
    .unwrap();
    recover(&root.0).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["revision"],
        2
    );
    assert!(
        commit_files(
            &root.0,
            vec![FileChange {
                path: root.0.join("../escape"),
                before: None,
                after: Some(json!({}))
            }]
        )
        .is_err()
    );
}

fn git_at(path: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}
fn commit_repo(path: &Path) -> String {
    git_at(path, &["add", "."]);
    git_at(
        path,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-m",
            "Fixture",
        ],
    );
    git_at(path, &["rev-parse", "HEAD"])
}
#[test]
fn catalogue_refresh_keeps_the_last_valid_snapshot_and_orders_semantic_releases() {
    let root = Directory::new();
    let repository = Directory::new();
    git_at(&repository.0, &["init"]);
    let catalogue = json!({"catalogue_version":1,"type":"sloppy.plugin-catalogue","name":"Fixture catalogue","plugins":[{"id":"example","name":"Example","repository":"https://example.invalid/plugins/example","versions":[
        {"version":"1.9.0","commit":"a".repeat(40),"manifest":manifest("1.9.0",&["run"])},
        {"version":"1.10.0","commit":"b".repeat(40),"manifest":manifest("1.10.0",&["run"])},
        {"version":"99.0.0-beta.1","commit":"c".repeat(40),"manifest":manifest("99.0.0-beta.1",&["run"])}]}]});
    private_json(&repository.0.join("catalogue.json"), &catalogue).unwrap();
    commit_repo(&repository.0);
    let manager = Manager::new(&root.0).unwrap();
    let source = Source {
        id: Uuid::new_v4(),
        url: repository.0.to_string_lossy().into(),
        catalogue: None,
        updated_at_ms: None,
        commit: None,
        error: None,
    };
    manager.sources.lock().unwrap().push(source);
    let job = ready(&manager, manager.refresh(None).unwrap());
    assert_eq!(job.state, "succeeded", "{:?}", job.error);
    assert_eq!(
        manager.sources.lock().unwrap()[0]
            .catalogue
            .as_ref()
            .unwrap()
            .plugins[0]
            .latest()
            .unwrap()
            .version,
        "1.10.0"
    );
    private_json(
        &repository.0.join("catalogue.json"),
        &json!({"not_a_catalogue":true}),
    )
    .unwrap();
    commit_repo(&repository.0);
    let job = ready(&manager, manager.refresh(None).unwrap());
    assert_eq!(job.state, "failed");
    let sources = manager.sources.lock().unwrap();
    assert_eq!(
        sources[0].catalogue.as_ref().unwrap().name,
        "Fixture catalogue"
    );
    assert!(sources[0].error.is_some());
    drop(sources);
    assert!(
        manager
            .refresh(Some("https://user:secret@example.invalid/catalogue"))
            .is_err()
    );
    assert!(
        manager
            .refresh(Some("http://example.invalid/catalogue"))
            .is_err()
    );
}
#[test]
fn a_pinned_git_release_is_checked_against_its_advertised_manifest() {
    let root = Directory::new();
    let repository = Directory::new();
    git_at(&repository.0, &["init"]);
    private_json(
        &repository.0.join("plugin.json"),
        &manifest("1.0.0", &["run"]),
    )
    .unwrap();
    fs::write(repository.0.join("adapter.py"), "print('fixture')").unwrap();
    let commit = commit_repo(&repository.0);
    let manager = Manager::new(&root.0).unwrap();
    let advertised: PluginManifest = serde_json::from_value(manifest("2.0.0", &["run"])).unwrap();
    let release = Release {
        version: "2.0.0".into(),
        source: None,
        commit,
        package_directory: ".".into(),
        manifest: advertised.clone(),
    };
    let id = manager.job("install").unwrap();
    let error = manager
        .prepare_worker(
            id,
            None,
            Some((repository.0.to_string_lossy().into(), release)),
            advertised,
            json!({}),
        )
        .unwrap_err();
    assert!(error.contains("does not match"));
    assert!(!root.0.join("cli/plugins.json").exists());
    assert!(
        root.0
            .join("cli/plugins")
            .read_dir()
            .unwrap()
            .next()
            .is_none()
    );
}
#[cfg(unix)]
#[test]
fn cancellation_stops_an_initialization_process_and_preserves_the_previous_index() {
    let root = Directory::new();
    let source = Directory::new();
    let package = package(&source.0, "1.0.0", &[]);
    let mut value = manifest("1.0.0", &[]);
    value["initialization"] = json!([{"kind":"command","program":"sh","arguments":["-c","printf 'started\\n'; sleep 30"],"directory":"."}]);
    private_json(&package.join("plugin.json"), &value).unwrap();
    let manager = Manager::new(&root.0).unwrap();
    let id = manager.prepare_local(package).unwrap();
    let started = Instant::now();
    loop {
        if manager.jobs.lock().unwrap()[&id].detail.contains("started") {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    manager.cancel(id).unwrap();
    let job = ready(&manager, id);
    assert_eq!(job.state, "cancelled");
    assert!(!root.0.join("cli/plugins.json").exists());
    assert!(
        root.0
            .join("cli/plugins")
            .read_dir()
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn old_installs_use_scoped_catalogue_artwork_without_rewriting_their_manifest() {
    let directory = Directory::new();
    let manager = Manager::new(&directory.0).unwrap();
    let old = package(&directory.0, "1.0.0", &[]);
    let original = fs::read(old.join("plugin.json")).unwrap();
    let source_id = Uuid::new_v4();
    let icon = serde_json::from_str::<Value>(include_str!(
        "../../../../tests/fixtures/copilot-plugin.json"
    ))
    .unwrap()["plugin"]["icon"]
        .clone();
    let mut newer = manifest("2.0.0", &[]);
    newer["plugin"]["icon"] = icon.clone();
    let catalogue = json!({"catalogue_version":1,"type":"sloppy.plugin-catalogue","name":"Icons","plugins":[{"id":"example","name":"Example","repository":"https://example.invalid/plugin.git","versions":[{"version":"2.0.0","commit":"a".repeat(40),"manifest":newer}]}]});
    manager.sources.lock().unwrap().push(Source {
        id: source_id,
        url: "https://example.invalid/catalogue.git".into(),
        catalogue: Some(
            sloppy_protocol::catalogue::Catalogue::parse(&serde_json::to_vec(&catalogue).unwrap())
                .unwrap(),
        ),
        updated_at_ms: Some(1),
        commit: None,
        error: None,
    });
    let cli = installation::root(&directory.0);
    fs::create_dir_all(&cli).unwrap();
    installation::save_index(&cli, &json!({"_defaults":{},"example@1.0.0":{"directory":old,"enabled":true,"source":{"catalogue_id":source_id,"repository":"https://example.invalid/plugin.git"}}})).unwrap();
    let snapshot = manager.snapshot().unwrap();
    assert_eq!(snapshot["installed"][0]["display_icon"], icon);
    assert_eq!(snapshot["releases"][0]["display_icon"], icon);
    assert_eq!(
        manager.display_icons().unwrap()["example@1.0.0"],
        icon.as_str().unwrap()
    );
    assert_eq!(fs::read(old.join("plugin.json")).unwrap(), original);
    let installed = installation::load(&old).unwrap();
    assert_eq!(
        manager
            .display_icon(&installed, &json!({"catalogue_id":Uuid::new_v4()}))
            .unwrap(),
        None
    );
    assert_eq!(
        manager
            .display_icon(
                &installed,
                &json!({"repository":"https://other.invalid/plugin.git"})
            )
            .unwrap(),
        None
    );
}

fn registry_archive(format: sloppy_protocol::catalogue::ArchiveFormat, path: &str) -> Vec<u8> {
    use std::io::{Cursor, Write};
    let content = b"print('archive fixture')\n";
    match format {
        sloppy_protocol::catalogue::ArchiveFormat::Zip => {
            let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
            writer
                .start_file(
                    path,
                    zip::write::SimpleFileOptions::default().unix_permissions(0o755),
                )
                .unwrap();
            writer.write_all(content).unwrap();
            writer.finish().unwrap().into_inner()
        }
        sloppy_protocol::catalogue::ArchiveFormat::TarGz => {
            let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            let mut builder = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            header.set_path("package/adapter.py").unwrap();
            if path != "package/adapter.py" {
                header.as_mut_bytes()[..100].fill(0);
                header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
            }
            header.set_cksum();
            builder.append(&header, content.as_slice()).unwrap();
            builder.into_inner().unwrap().finish().unwrap()
        }
    }
}

#[test]
fn package_archives_verify_hash_paths_cancellation_and_executable_modes() {
    use sha2::{Digest, Sha256};
    use sloppy_protocol::catalogue::ArchiveFormat;
    for format in [ArchiveFormat::TarGz, ArchiveFormat::Zip] {
        let root = Directory::new();
        let manager = Manager::new(&root.0).unwrap();
        let id = manager.job("install").unwrap();
        let bytes = registry_archive(format, "package/adapter.py");
        let digest = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let output = root.0.join("archive");
        assert!(
            manager
                .unpack_archive(id, &bytes, &"0".repeat(64), format, &output)
                .unwrap_err()
                .contains("SHA-256")
        );
        assert!(!output.exists());
        manager
            .unpack_archive(id, &bytes, &digest, format, &output)
            .unwrap();
        assert_eq!(
            fs::read(output.join("package/adapter.py")).unwrap(),
            b"print('archive fixture')\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(output.join("package/adapter.py"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
        }
        let malicious = registry_archive(format, "../escaped.py");
        let hash = Sha256::digest(&malicious)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert!(
            manager
                .unpack_archive(id, &malicious, &hash, format, &root.0.join("unsafe"))
                .unwrap_err()
                .contains("Unsafe")
        );
        assert!(!root.0.parent().unwrap().join("escaped.py").exists());
        manager.cancel(id).unwrap();
        assert!(
            manager
                .unpack_archive(id, &bytes, &digest, format, &root.0.join("cancelled"))
                .is_err()
        );
        assert!(!root.0.join("cancelled").exists());
    }
}

#[test]
fn public_catalogue_is_default_and_legacy_upgrade_respects_later_removal() {
    use sloppy_protocol::catalogue::PRODUCTION_URL;
    const DEVELOPMENT_URL: &str = "https://catalogue.local/development.git";
    let root = Directory::new();
    let manager = Manager::new(&root.0).unwrap();
    manager.configure(PRODUCTION_URL).unwrap();
    assert_eq!(manager.sources.lock().unwrap()[0].url, PRODUCTION_URL);
    let legacy = Directory::new();
    let old = Source {
        id: Uuid::new_v4(),
        url: DEVELOPMENT_URL.into(),
        catalogue: None,
        updated_at_ms: None,
        commit: None,
        error: None,
    };
    private_json(&legacy.0.join("plugin-catalogues.json"), &vec![old.clone()]).unwrap();
    let manager = Manager::new(&legacy.0).unwrap();
    manager.configure(PRODUCTION_URL).unwrap();
    assert_eq!(manager.sources.lock().unwrap().len(), 2);
    let public_id = manager
        .sources
        .lock()
        .unwrap()
        .iter()
        .find(|s| s.url == PRODUCTION_URL)
        .unwrap()
        .id;
    manager.remove_source(public_id).unwrap();
    manager.configure(PRODUCTION_URL).unwrap();
    assert_eq!(manager.sources.lock().unwrap().len(), 1);
    assert_eq!(manager.sources.lock().unwrap()[0].id, old.id);
}

#[test]
fn registry_network_wait_is_cancellable_without_waiting_for_server_timeouts() {
    let root = Directory::new();
    let manager = Manager::new(&root.0).unwrap();
    let id = manager.job("install").unwrap();
    let pending = std::future::pending::<Result<(), reqwest::Error>>();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = runtime.block_on(async {
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            manager.cancel(id).unwrap();
        };
        let request = tokio::time::timeout(Duration::from_secs(2), manager.network(id, pending));
        let (result, ()) = tokio::join!(request, cancel);
        result.expect("Cancelled network wait did not stop")
    });
    assert!(result.is_err());
}

#[test]
fn registry_archives_refuse_symbolic_links() {
    use sha2::{Digest, Sha256};
    use sloppy_protocol::catalogue::ArchiveFormat;
    use std::io::Cursor;
    for format in [ArchiveFormat::TarGz, ArchiveFormat::Zip] {
        let bytes = match format {
            ArchiveFormat::Zip => {
                let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
                writer
                    .add_symlink(
                        "package/alias",
                        "../escape",
                        zip::write::SimpleFileOptions::default(),
                    )
                    .unwrap();
                writer.finish().unwrap().into_inner()
            }
            ArchiveFormat::TarGz => {
                let encoder =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                let mut builder = tar::Builder::new(encoder);
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o777);
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name("../escape").unwrap();
                header.set_cksum();
                builder
                    .append_data(&mut header, "package/alias", std::io::empty())
                    .unwrap();
                builder.into_inner().unwrap().finish().unwrap()
            }
        };
        let hash = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let root = Directory::new();
        let manager = Manager::new(&root.0).unwrap();
        let id = manager.job("install").unwrap();
        assert!(
            manager
                .unpack_archive(id, &bytes, &hash, format, &root.0.join("unpack"))
                .unwrap_err()
                .contains("links")
        );
    }
}
