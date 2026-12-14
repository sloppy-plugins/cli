use serde_json::{Value, json};
use std::collections::BTreeMap;
pub fn migrate_actions(
    current: &Value,
    mapping: &BTreeMap<String, (Option<String>, Vec<String>)>,
) -> Result<(Value, Vec<String>, Vec<String>), String> {
    if current["schema_version"] != 1 {
        return Err("Restore compatible Actions settings before changing this plugin.".into());
    }
    let mut next = current.clone();
    let mut kept = Vec::new();
    let mut removed = Vec::new();
    let mut removed_bindings = Vec::new();
    for (id, binding) in next["bindings"]
        .as_object_mut()
        .ok_or("Invalid Actions bindings")?
        .iter_mut()
    {
        if binding["target"]["kind"] != "plugin" {
            continue;
        }
        let Some(provider) = binding["target"]["provider_id"].as_str() else {
            continue;
        };
        let Some((replacement, supported)) = mapping.get(provider) else {
            continue;
        };
        let key = binding["target"]["key"]
            .as_str()
            .ok_or("Action key is missing")?;
        let title = binding["title_override"].as_str().unwrap_or(key).to_owned();
        if let Some(replacement) = replacement
            && supported.iter().any(|s| s == key)
        {
            binding["target"]["provider_id"] = json!(replacement);
            kept.push(title);
        } else {
            removed.push(title);
            removed_bindings.push(id.clone());
        }
    }
    for id in &removed_bindings {
        next["bindings"]
            .as_object_mut()
            .ok_or("Invalid Actions bindings")?
            .remove(id);
    }
    let mut removed_nodes = next["nodes"]
        .as_object()
        .ok_or("Invalid Actions placements")?
        .iter()
        .filter(|(_, node)| {
            node["binding_id"]
                .as_str()
                .is_some_and(|id| removed_bindings.iter().any(|s| s == id))
                || node["kind"] == "provider_section"
                    && node["provider_id"]
                        .as_str()
                        .is_some_and(|id| mapping.contains_key(id))
        })
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    loop {
        let previous = removed_nodes.len();
        let descendants = removed_nodes
            .iter()
            .filter_map(|id| next["nodes"].get(id))
            .filter_map(|n| n["children"].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| !removed_nodes.iter().any(|s| s == id))
            .map(String::from)
            .collect::<Vec<_>>();
        removed_nodes.extend(descendants);
        removed_nodes.sort();
        removed_nodes.dedup();
        if removed_nodes.len() == previous {
            break;
        }
    }
    for id in &removed_nodes {
        next["nodes"]
            .as_object_mut()
            .ok_or("Invalid Actions placements")?
            .remove(id);
    }
    for node in next["nodes"]
        .as_object_mut()
        .ok_or("Invalid Actions placements")?
        .values_mut()
    {
        if let Some(children) = node["children"].as_array_mut() {
            children.retain(|id| {
                !id.as_str()
                    .is_some_and(|id| removed_nodes.iter().any(|s| s == id))
            });
        }
    }
    for dot in next["dots"]
        .as_array_mut()
        .ok_or("Invalid dot assignments")?
    {
        if dot
            .as_str()
            .is_some_and(|id| removed_nodes.iter().any(|s| s == id))
        {
            *dot = Value::Null;
        }
    }
    if let Some(legacy) = next
        .get_mut("legacy_shortcut_bindings")
        .and_then(Value::as_object_mut)
    {
        legacy.retain(|_, id| {
            !id.as_str()
                .is_some_and(|id| removed_bindings.iter().any(|s| s == id))
        });
    }
    if next != *current {
        let revision = current["revision"]
            .as_u64()
            .ok_or("Invalid Actions revision")?
            .checked_add(1)
            .ok_or("Actions revision exhausted")?;
        next["revision"] = json!(revision);
    }
    kept.sort();
    removed.sort();
    Ok((next, kept, removed))
}
