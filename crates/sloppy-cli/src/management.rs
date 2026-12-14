use serde_json::{Value, json};
use sloppy_manager::PluginHost;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    thread,
    time::Duration,
};

pub fn handles(args: &[String]) -> bool {
    args.first().is_some_and(|s| {
        matches!(
            s.as_str(),
            "install"
                | "load"
                | "update"
                | "remove"
                | "uninstall"
                | "enable"
                | "disable"
                | "use"
                | "browse"
                | "refresh"
                | "add-catalogue"
                | "remove-catalogue"
                | "sync"
                | "manage"
        )
    })
}
fn wait(host: &mut PluginHost, id: &str, cancel: &AtomicBool) -> Result<Value, String> {
    let mut previous = String::new();
    let mut cancelling = false;
    loop {
        if cancel.load(Ordering::Acquire) && !cancelling {
            host.command(json!({"op":"plugins_cancel","id":id}))?;
            cancelling = true;
        }
        let snapshot = host.command(json!({"op":"plugins_snapshot"}))?;
        let job = snapshot["jobs"]
            .as_array()
            .and_then(|j| j.iter().find(|j| j["id"] == id))
            .ok_or("Installation job disappeared")?;
        let detail = job["detail"]
            .as_str()
            .unwrap_or("")
            .lines()
            .rev()
            .find_map(|line| {
                let line = line.trim();
                if line.is_empty() {
                    return None;
                }
                if line.starts_with('{') {
                    return serde_json::from_str::<Value>(line)
                        .ok()
                        .and_then(|v| v["message"].as_str().map(String::from));
                }
                Some(line.chars().take(500).collect::<String>())
            })
            .unwrap_or_default();
        let progress = format!("{} {}", job["phase"].as_str().unwrap_or(""), detail);
        if progress != previous {
            eprintln!("{}", progress.trim());
            previous = progress;
        }
        match job["state"].as_str() {
            Some("ready" | "succeeded") => return Ok(job.clone()),
            Some("failed" | "cancelled") => {
                return Err(job["error"]
                    .as_str()
                    .unwrap_or("Plugin setup cancelled")
                    .into());
            }
            _ => thread::sleep(Duration::from_millis(200)),
        }
    }
}
fn confirm(plan: &Value, yes: bool) -> Result<(), String> {
    for (field, label) in [
        ("kept", "Actions to migrate"),
        ("removed", "Actions to remove"),
    ] {
        if let Some(items) = plan[field].as_array().filter(|v| !v.is_empty()) {
            eprintln!(
                "{label}: {}",
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    if yes {
        return Ok(());
    }
    if !io::stdin().is_terminal() {
        return Err(
            "Review the change interactively, or pass --yes to accept the listed changes.".into(),
        );
    }
    eprint!("Continue? [yes/no] ");
    io::stderr().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if answer.trim() == "yes" {
        Ok(())
    } else {
        Err("Cancelled; no plugin change committed.".into())
    }
}
pub fn command(
    connection_file: PathBuf,
    mut args: Vec<String>,
    cancel: Arc<AtomicBool>,
) -> Result<(), String> {
    let yes = args.iter().any(|a| a == "--yes");
    args.retain(|a| a != "--yes");
    let force = args.iter().any(|a| a == "--force-disconnect");
    args.retain(|a| a != "--force-disconnect");
    if args.first().is_some_and(|a| a == "manage") {
        if args.len() != 1 {
            return Err("usage: sloppy plugins manage".into());
        }
        #[cfg(target_os = "macos")]
        {
            let status = std::process::Command::new("open")
                .args(["-b", "dev.sloppy.plugins-management"])
                .status()
                .map_err(|e| e.to_string())?;
            return if status.success() {
                Ok(())
            } else {
                Err("Install Sloppy Plugins Management from the CLI release downloads.".into())
            };
        }
        #[cfg(not(target_os="macos"))]
        return Err("Sloppy Plugins Management is a macOS application. Use the CLI commands on this platform.".into());
    }
    let mut host = PluginHost::new(
        sloppy_protocol::connection::data_directory()?,
        connection_file,
    )?;
    host.command(json!({"op":"plugins_configure"}))?;
    match args.first().map(String::as_str) {
        Some("sync") if args.len() == 1 => loop {
            let pending = host.command(json!({"op":"manager_sync"}))?;
            if pending["pending"] == 0 {
                println!("Plugin registrations are up to date.");
                break;
            }
            confirm(&pending["plan"], yes)?;
            host.command(json!({"op":"manager_sync","id":pending["id"],"confirm_token":pending["plan"]["token"],"force_disconnect":force}))?;
        },
        Some("refresh" | "add-catalogue") => {
            let adding = args[0] == "add-catalogue";
            if args.len() != if adding { 2 } else { 1 } {
                return Err("usage: sloppy plugins refresh | add-catalogue URL".into());
            }
            let result = host.command(if adding {
                json!({"op":"plugins_add_catalogue","url":args[1]})
            } else {
                json!({"op":"plugins_refresh"})
            })?;
            wait(
                &mut host,
                result["id"].as_str().ok_or("Refresh job missing")?,
                &cancel,
            )?;
            println!("Catalogues refreshed.");
        }
        Some("remove-catalogue") if args.len() == 2 => {
            host.command(json!({"op":"plugins_remove_catalogue","id":args[1]}))?;
        }
        Some("browse") if args.len() == 1 => {
            let snapshot = host.command(json!({"op":"plugins_snapshot"}))?;
            for release in snapshot["releases"].as_array().into_iter().flatten() {
                println!(
                    "{}@{}{} — {}",
                    release["plugin_id"].as_str().unwrap_or(""),
                    release["release"]["version"].as_str().unwrap_or(""),
                    if release["latest"] == true {
                        " (latest)"
                    } else {
                        ""
                    },
                    release["name"].as_str().unwrap_or("")
                );
            }
        }
        Some("enable" | "disable" | "use") if args.len() == 2 => {
            let op = if args[0] == "use" {
                "plugins_set_default"
            } else {
                "plugins_set_enabled"
            };
            host.command(json!({"op":op,"selector":super::plugins::resolve_selection(&args[1])?,"enabled":args[0]=="enable"}))?;
        }
        Some(operation @ ("install" | "load" | "update" | "remove" | "uninstall")) => {
            let removing = matches!(operation, "remove" | "uninstall");
            let updating = operation == "update";
            if args.len() != if updating { 3 } else { 2 } {
                return Err("usage: sloppy plugins install ID[@VERSION] | load DIRECTORY | update ID@VERSION TO_VERSION | remove ID@VERSION [--yes] [--force-disconnect]".into());
            }
            let mut request = json!({"op":"plugins_change_plan","current_actions":host.command(json!({"op":"manager_actions"}))?,"force_disconnect":force});
            if removing || updating {
                request["from"] = json!(args[1]);
            }
            let mut job_id = None;
            if !removing {
                let preparation = if operation == "load"
                    || operation == "install" && PathBuf::from(&args[1]).is_dir()
                {
                    json!({"op":"plugins_prepare_local","directory":PathBuf::from(&args[1]).canonicalize().map_err(|e|e.to_string())?})
                } else {
                    let (id, version) = sloppy_protocol::plugin::split_selector(&args[1])?;
                    let wanted = if updating {
                        Some(args[2].as_str())
                    } else {
                        version
                    };
                    let snapshot = host.command(json!({"op":"plugins_snapshot"}))?;
                    let release=snapshot["releases"].as_array().into_iter().flatten().find(|r| r["plugin_id"]==id && wanted.map_or(r["latest"]==true,|v|r["release"]["version"]==v)).ok_or("Plugin/version not found. Run `sloppy plugins refresh`, then `sloppy plugins browse`.")?;
                    json!({"op":"plugins_prepare_release","id":release["catalogue_id"],"plugin_id":id,"version":release["release"]["version"]})
                };
                let result = host.command(preparation)?;
                let id = result["id"]
                    .as_str()
                    .ok_or("Installation job missing")?
                    .to_owned();
                wait(&mut host, &id, &cancel)?;
                request["job_id"] = json!(id);
                job_id = Some(id);
            }
            let result: Result<(), String> = (|| {
                request["current_actions"] = host.command(json!({"op":"manager_actions"}))?;
                let plan = host.command(request.clone())?;
                if updating || removing {
                    confirm(&plan, yes)?;
                }
                if plan["blocked_by_sessions"] == true && !force {
                    return Err("Sessions are still connected. Stop them, or review again with --force-disconnect.".into());
                }
                request["op"] = json!("plugins_commit");
                request["token"] = plan["token"].clone();
                let result = host.command(request)?;
                println!(
                    "Plugin change saved.{}",
                    if result["registration_pending"] == true {
                        " Registration is pending; connect Sloppy and run `sloppy plugins sync`."
                    } else {
                        " Registered with Sloppy."
                    }
                );
                Ok(())
            })();
            if result.is_err()
                && let Some(id) = job_id
            {
                let _ = host.command(json!({"op":"plugins_cancel","id":id}));
            }
            result?;
        }
        _ => return Err("Unknown plugin management command; run sloppy --help.".into()),
    }
    Ok(())
}
