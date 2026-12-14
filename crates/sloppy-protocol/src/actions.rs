//! Static, inspectable provider surfaces shared by manifests and runtime catalogs.
use crate::bubble::BubbleContent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ActionInteraction {
    #[default]
    Immediate,
    InputBubble,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActionDefinition {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub input_schema: Value,
    #[serde(default)]
    pub interaction: ActionInteraction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<BubbleContent>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
}
fn default_timeout() -> u64 {
    60_000
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActionCatalog {
    pub actions_version: u32,
    pub actions: Vec<ActionDefinition>,
    #[serde(default)]
    pub categories: Vec<ActionCategory>,
    #[serde(default)]
    pub menus: Vec<Value>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActionCategory {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
}
impl ActionCatalog {
    pub fn validate(&self) -> Result<(), String> {
        let mut categories = std::collections::BTreeSet::new();
        if self.categories.len() > 32 {
            return Err("Too many action categories".into());
        }
        for category in &self.categories {
            if category.key.is_empty()
                || category.key.len() > 128
                || !categories.insert(category.key.as_str())
                || category.title.trim().is_empty()
                || category.title.len() > 120
                || category.title.chars().any(char::is_control)
                || category.description.len() > 4096
            {
                return Err("Action categories require unique keys and bounded titles".into());
            }
        }
        if self.actions_version != 1
            || !self.menus.is_empty()
            || self.actions.len() > 256
            || serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > 240 * 1024
        {
            return Err("Unsupported or oversized action catalog; this version supports up to 256 direct actions".into());
        }
        let mut keys = std::collections::BTreeSet::new();
        for action in &self.actions {
            if action
                .category
                .as_ref()
                .is_some_and(|key| !categories.contains(key.as_str()))
            {
                return Err("Action refers to an undeclared category".into());
            }
            if action.key.is_empty()
                || action.key.len() > 128
                || !keys.insert(&action.key)
                || action.key.chars().any(char::is_control)
                || action.title.trim().is_empty()
                || action.title.len() > 240
                || action.title.chars().any(char::is_control)
                || action.description.len() > 4096
                || !(1000..=1_800_000).contains(&action.timeout_ms)
                || action.input_schema
                    != json!({"type":"object","properties":{},"additionalProperties":false})
            {
                return Err(
                    "Actions require stable unique keys, titles and parameterless input schemas"
                        .into(),
                );
            }
            match (&action.interaction, &action.prompt) {
                (ActionInteraction::Immediate, None) => {},
                (ActionInteraction::InputBubble, Some(prompt @ BubbleContent::Questionnaire{..})) => prompt.validate()?,
                _ => return Err("Input-bubble actions must declare their questionnaire; immediate actions cannot have a prompt".into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_lists_the_whole_testing_surface_without_installation() {
        let manifest: crate::plugin::PluginManifest =
            serde_json::from_str(include_str!("../../../tests/fixtures/testing-plugin.json"))
                .unwrap();
        manifest.validate().unwrap();
        assert_eq!(manifest.manifest_version, 1);
        let catalog = manifest.actions.unwrap().catalog;
        assert_eq!(catalog.actions.len(), 4);
        assert_eq!(
            catalog
                .actions
                .iter()
                .filter(|a| a.interaction == ActionInteraction::InputBubble)
                .count(),
            2
        );
        for action in &catalog.actions {
            if action.interaction == ActionInteraction::InputBubble {
                assert!(matches!(
                    action.prompt,
                    Some(BubbleContent::Questionnaire { .. })
                ));
            }
        }
        let mut duplicate = catalog.clone();
        duplicate.actions.push(catalog.actions[0].clone());
        assert!(duplicate.validate().is_err());
        let mut hidden_input = catalog.clone();
        hidden_input.actions[2].prompt = None;
        assert!(hidden_input.validate().is_err());
        let mut remote_schema = catalog;
        remote_schema.actions[0].input_schema = json!({"$ref":"https://example.test/input.json"});
        assert!(remote_schema.validate().is_err());
    }
}
