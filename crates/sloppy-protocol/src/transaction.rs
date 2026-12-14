//! A durable intent journal makes installation, provider and Actions edits recoverable.
use crate::storage::private_json;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};
#[derive(Clone, Serialize, Deserialize)]
pub struct FileChange {
    pub path: PathBuf,
    pub before: Option<Value>,
    pub after: Option<Value>,
}
fn write(change: &FileChange, forward: bool) -> Result<(), String> {
    let value = if forward {
        &change.after
    } else {
        &change.before
    };
    if let Some(value) = value {
        private_json(&change.path, value)
    } else if change.path.exists() {
        fs::remove_file(&change.path).map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}
fn valid_path(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .ok()
        .is_some_and(|p| crate::setup::relative_path(&p.to_string_lossy()).is_ok())
}
pub fn commit_files(root: &Path, changes: Vec<FileChange>) -> Result<(), String> {
    commit_files_with_roots(root, root, changes)
}
pub fn commit_files_with_roots(
    root: &Path,
    management: &Path,
    changes: Vec<FileChange>,
) -> Result<(), String> {
    commit_with_extra_root(root, management, None, changes)
}
pub fn commit_with_extra_root(
    root: &Path,
    management: &Path,
    extra: Option<&Path>,
    changes: Vec<FileChange>,
) -> Result<(), String> {
    for change in &changes {
        if !valid_path(root, &change.path)
            && !valid_path(management, &change.path)
            && !extra.is_some_and(|p| valid_path(p, &change.path))
        {
            return Err("Plugin transaction path escapes Application Support".into());
        }
    }
    let journal = root.join("plugin-transaction.json");
    private_json(&journal, &changes)?;
    for change in &changes {
        if let Err(error) = write(change, true) {
            for previous in changes.iter().rev() {
                write(previous, false).map_err(|e| format!("{error}; rollback failed: {e}"))?;
            }
            fs::remove_file(&journal).map_err(|e| e.to_string())?;
            return Err(error);
        }
    }
    fs::remove_file(journal).map_err(|e| e.to_string())?;
    Ok(())
}
pub fn recover(root: &Path) -> Result<(), String> {
    recover_with_roots(root, root)
}
pub fn recover_with_roots(root: &Path, management: &Path) -> Result<(), String> {
    recover_with_extra_root(root, management, None)
}
pub fn recover_with_extra_root(
    root: &Path,
    management: &Path,
    extra: Option<&Path>,
) -> Result<(), String> {
    let journal = root.join("plugin-transaction.json");
    if !journal.exists() {
        return Ok(());
    }
    let changes: Vec<FileChange> =
        serde_json::from_slice(&fs::read(&journal).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Cannot recover plugin transaction: {e}"))?;
    for change in changes {
        if !valid_path(root, &change.path)
            && !valid_path(management, &change.path)
            && !extra.is_some_and(|p| valid_path(p, &change.path))
        {
            return Err("Invalid plugin transaction path".into());
        }
        write(&change, true)?;
    }
    fs::remove_file(journal).map_err(|e| e.to_string())?;
    Ok(())
}
