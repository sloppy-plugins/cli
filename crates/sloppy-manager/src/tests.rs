use super::*;
use std::{
    path::Path,
    time::{Duration, Instant},
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("sloppy-host-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn prepare(host: &mut PluginHost, root: &Path, version: &str) -> Value {
    let source = root.join(version);
    fs::create_dir_all(&source).unwrap();
    private_json(&source.join("plugin.json"), &json!({"manifest_version":1,"protocol_version":1,
        "plugin":{"id":"example","name":"Example","version":version},
        "runtime":{"kind":"process","executables":{sloppy_protocol::plugin::platform_key():"adapter.py"}}})).unwrap();
    fs::write(source.join("adapter.py"), "print('fixture')\n").unwrap();
    let job = host
        .command(json!({"op":"plugins_prepare_local","directory":source}))
        .unwrap()["id"]
        .clone();
    let start = Instant::now();
    loop {
        let status = host
            .plugin_manager
            .job_status(serde_json::from_value(job.clone()).unwrap())
            .unwrap();
        if status.state == "ready" {
            break;
        }
        assert_eq!(status.state, "running", "{:?}", status.error);
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    let actions = host.command(json!({"op":"manager_actions"})).unwrap();
    json!({"op":"plugins_change_plan","job_id":job,"current_actions":actions})
}
fn install(host: &mut PluginHost, mut request: Value) {
    let plan = host.command(request.clone()).unwrap();
    request["op"] = json!("plugins_commit");
    request["token"] = plan["token"].clone();
    assert_eq!(host.command(request).unwrap()["registration_pending"], true);
}

#[test]
fn offline_install_survives_restart_without_a_receiver_or_private_files() {
    let root = Directory::new();
    let source = Directory::new();
    let mut host = PluginHost::new(root.0.clone(), root.0.join("paired.json")).unwrap();
    let request = prepare(&mut host, &source.0, "1.0.0");
    install(&mut host, request);
    drop(host);
    let mut host = PluginHost::new(root.0.clone(), root.0.join("paired.json")).unwrap();
    let snapshot = host.command(json!({"op":"plugins_snapshot"})).unwrap();
    assert_eq!(snapshot["pending_registrations"], 1);
    assert_eq!(snapshot["installed"][0]["selector"], "example@1.0.0");
    assert!(!root.0.join("paired.json").exists());
    assert!(!root.0.join("service-identity").exists());
    assert_eq!(
        host.command(json!({"op":"start"})).unwrap_err(),
        "This host only supports external plugin management operations."
    );
}

#[test]
fn changing_the_installation_index_invalidates_a_review_without_publishing() {
    let root = Directory::new();
    let source = Directory::new();
    let mut host = PluginHost::new(root.0.clone(), root.0.join("paired.json")).unwrap();
    let request = prepare(&mut host, &source.0, "1.0.0");
    install(&mut host, request);
    let mut request = prepare(&mut host, &source.0, "2.0.0");
    let plan = host.command(request.clone()).unwrap();
    let cli = host.plugin_manager.installation_directory();
    let mut index = sloppy_protocol::installation::index(&cli).unwrap();
    index["example@1.0.0"]["enabled"] = json!(false);
    sloppy_protocol::installation::save_index(&cli, &index).unwrap();
    request["op"] = json!("plugins_commit");
    request["token"] = plan["token"].clone();
    assert!(host.command(request).unwrap_err().contains("changed"));
    assert!(
        sloppy_protocol::installation::index(&cli)
            .unwrap()
            .get("example@2.0.0")
            .is_none()
    );
    assert_eq!(
        host.command(json!({"op":"plugins_snapshot"})).unwrap()["pending_registrations"],
        1
    );
}
