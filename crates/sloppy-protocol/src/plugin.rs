use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::NotificationKind;

pub const MANIFEST_VERSION: u32 = 1;

pub fn selector(id: &str, version: &str) -> String {
    format!("{id}@{version}")
}
pub fn split_selector(value: &str) -> Result<(&str, Option<&str>), String> {
    let (id, version) = value
        .split_once('@')
        .map_or((value, None), |(id, version)| (id, Some(version)));
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err("Plugin IDs contain lowercase letters, digits and hyphens".into());
    }
    if let Some(version) = version {
        validate_version(version)?;
    }
    Ok((id, version))
}
pub fn validate_version(version: &str) -> Result<(), String> {
    if version.is_empty()
        || version.len() > 64
        || matches!(version, "." | "..")
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
    {
        return Err("Plugin versions must contain 1–64 ASCII letters, digits, dots, underscores, plus signs or hyphens".into());
    }
    Ok(())
}
pub fn version_mismatch_message(id: &str, wanted: Option<&str>, installed: &[String]) -> String {
    let available = if installed.is_empty() {
        "none".into()
    } else {
        installed.join(", ")
    };
    match wanted {
        Some(version) => format!(
            "Plugin version mismatch: {id}@{version} is not installed in this Sloppy instance. Installed versions of {id}: {available}. Register the matching plugin manifest in Sloppy, or choose an installed version."
        ),
        None => format!(
            "Plugin version mismatch: specify which version of {id} to connect. Installed versions: {available}."
        ),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BubbleTemplate {
    #[default]
    Card,
    Command,
    Json,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BubbleAccent {
    #[default]
    Automatic,
    Blue,
    Green,
    Amber,
    Brown,
    Purple,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct BubbleLayout {
    pub template: BubbleTemplate,
    pub accent: BubbleAccent,
    pub width: u16,
    pub show_details: bool,
    pub input_placeholder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_submit_title: Option<String>,
}

impl Default for BubbleLayout {
    fn default() -> Self {
        Self {
            template: BubbleTemplate::Card,
            accent: BubbleAccent::Automatic,
            width: 430,
            show_details: false,
            input_placeholder: "Write your reply...".into(),
            input_submit_title: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginDescriptor {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Self-contained artwork, available even before a plugin is installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub layouts: BTreeMap<String, BubbleLayout>,
}

impl PluginDescriptor {
    pub fn validate(&self) -> Result<(), String> {
        validate_version(&self.version)?;
        if let Some(icon) = &self.icon {
            validate_icon(icon)?;
        }
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(
                "plugin id must contain 1-64 lowercase ASCII letters, digits, or hyphens".into(),
            );
        }
        if self.name.trim().is_empty() || self.name.len() > 120 || self.version.trim().is_empty() {
            return Err(
                "plugin name and version must be nonempty; name must be at most 120 bytes".into(),
            );
        }
        for (kind, layout) in &self.layouts {
            if !matches!(
                kind.as_str(),
                "default"
                    | "information"
                    | "success"
                    | "warning"
                    | "error"
                    | "progress"
                    | "approval"
                    | "question"
            ) {
                return Err(format!("unknown layout kind: {kind}"));
            }
            if !(320..=600).contains(&layout.width)
                || layout.input_placeholder.len() > 240
                || layout
                    .input_submit_title
                    .as_ref()
                    .is_some_and(|title| title.trim().is_empty() || title.len() > 240)
            {
                return Err(
                    "layout width must be 320-600 and placeholder at most 240 bytes".into(),
                );
            }
        }
        Ok(())
    }

    pub fn layout(&self, kind: &NotificationKind) -> BubbleLayout {
        let key = match kind {
            NotificationKind::Information => "information",
            NotificationKind::Success => "success",
            NotificationKind::Warning => "warning",
            NotificationKind::Error => "error",
            NotificationKind::Progress => "progress",
            NotificationKind::Approval => "approval",
            NotificationKind::Question => "question",
        };
        self.layouts
            .get(key)
            .or_else(|| self.layouts.get("default"))
            .cloned()
            .unwrap_or_default()
    }
}

pub fn validate_icon(icon: &str) -> Result<(), String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let invalid = || {
        "plugin icon must be a base64 PNG data URI, at most 64 KiB and 256×256 pixels".to_string()
    };
    if icon.len() > 87_406 {
        return Err(invalid());
    }
    let encoded = icon
        .strip_prefix("data:image/png;base64,")
        .ok_or_else(invalid)?;
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
    if bytes.len() < 33 || bytes.len() > 65_536 || &bytes[..16] != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"
    {
        return Err(invalid());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginRuntime {
    Process {
        executables: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interpreter: Option<String>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub manifest_version: u32,
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<crate::setup::Dependency>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub initialization: Vec<crate::setup::Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundLaunch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<PackagedActions>,
    pub plugin: PluginDescriptor,
    pub runtime: PluginRuntime,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BackgroundLaunch {
    pub arguments: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackagedActions {
    pub provider_key: String,
    pub catalog: crate::actions::ActionCatalog,
}

impl PluginManifest {
    pub fn validate(&self) -> Result<(), String> {
        crate::setup::validate(&self.dependencies, &self.initialization)?;
        if self.background.as_ref().is_some_and(|b| {
            b.arguments.len() > 64
                || b.arguments
                    .iter()
                    .any(|s| s.len() > 4096 || s.contains('\0'))
        }) {
            return Err("Background launch arguments exceed their limits".into());
        }
        if self.manifest_version != MANIFEST_VERSION {
            return Err(format!(
                "unsupported manifest version: {}",
                self.manifest_version
            ));
        }
        if self.protocol_version == 0 {
            return Err(
                "plugin protocol_version must be positive; update the plugin package".into(),
            );
        }
        if let Some(actions) = &self.actions {
            if actions.provider_key.is_empty() || actions.provider_key.len() > 64 {
                return Err("Actions providers require a bounded provider_key declaration".into());
            }
            actions.catalog.validate()?;
        }
        if ["plugins", "trust"].contains(&self.plugin.id.as_str()) {
            return Err("plugin id collides with a CLI command".into());
        }
        self.plugin.validate()?;
        match &self.runtime {
            PluginRuntime::Process {
                executables,
                interpreter,
            } => {
                if interpreter
                    .as_ref()
                    .is_some_and(|value| value.trim().is_empty())
                {
                    return Err("runtime interpreter must be nonempty".into());
                }
                if executables.is_empty() {
                    return Err("process runtime needs platform executables".into());
                }
                for path in executables.values() {
                    let path = std::path::Path::new(path);
                    if path.as_os_str().is_empty()
                        || path
                            .components()
                            .any(|part| !matches!(part, std::path::Component::Normal(_)))
                        || path.to_string_lossy().contains('\\')
                    {
                        return Err("runtime paths must be relative without parent components or backslashes".into());
                    }
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
fn copilot() -> Result<PluginManifest, String> {
    let manifest: PluginManifest =
        serde_json::from_str(include_str!("../../../tests/fixtures/copilot-plugin.json"))
            .map_err(|error| format!("invalid test plugin manifest: {error}"))?;
    manifest.validate()?;
    Ok(manifest)
}

pub fn platform_key() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn manifest_icons_are_bounded_self_contained_pngs() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut plugin = copilot().unwrap().plugin;
        assert!(plugin.icon.is_some());
        plugin.validate().unwrap();
        for invalid in [
            "https://example.com/icon.png",
            "data:image/svg+xml;base64,AAAA",
            "data:image/png;base64,AA==",
        ] {
            plugin.icon = Some(invalid.into());
            assert!(plugin.validate().is_err());
        }
        let mut png = STANDARD
            .decode(
                copilot()
                    .unwrap()
                    .plugin
                    .icon
                    .unwrap()
                    .split_once(',')
                    .unwrap()
                    .1,
            )
            .unwrap();
        png[16..20].copy_from_slice(&257_u32.to_be_bytes());
        plugin.icon = Some(format!("data:image/png;base64,{}", STANDARD.encode(png)));
        assert!(plugin.validate().is_err());
        plugin.icon = None;
        plugin.validate().unwrap();
        assert!(serde_json::to_value(plugin).unwrap().get("icon").is_none());
    }

    #[test]
    fn test_plugin_has_declarative_approval_layout() {
        let manifest = copilot().unwrap();
        assert_eq!(manifest.protocol_version, 1);
        assert_eq!(
            manifest.plugin.layout(&NotificationKind::Approval).width,
            460
        );
    }

    #[test]
    fn protocol_version_is_required_and_must_be_positive() {
        let mut value = serde_json::to_value(copilot().unwrap()).unwrap();
        value.as_object_mut().unwrap().remove("protocol_version");
        assert!(serde_json::from_value::<PluginManifest>(value.clone()).is_err());
        value["protocol_version"] = json!(0);
        assert!(
            serde_json::from_value::<PluginManifest>(value.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        value["protocol_version"] = json!(2);
        assert!(
            serde_json::from_value::<PluginManifest>(value)
                .unwrap()
                .validate()
                .is_ok()
        );
    }
    #[test]
    fn executable_paths_cannot_escape_package() {
        let mut manifest = copilot().unwrap();
        manifest.runtime = PluginRuntime::Process {
            executables: BTreeMap::from([(platform_key(), "../outside".into())]),
            interpreter: None,
        };
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn layouts_cannot_contain_executable_content() {
        assert!(
            serde_json::from_value::<BubbleLayout>(json!({
                "javascript": "execute()", "width": 430
            }))
            .is_err()
        );
        let mut manifest = copilot().unwrap();
        manifest.plugin.layouts.get_mut("approval").unwrap().width = 5000;
        assert!(manifest.validate().is_err());
    }
}
