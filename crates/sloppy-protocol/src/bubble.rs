use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Answer, ResponseSpec, ResponseValueType};

#[cfg(test)]
#[path = "bubble_tests.rs"]
mod tests;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(
    tag = "type",
    content = "parameters",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum BubbleContent {
    Message {
        text: String,
    },
    Diff {
        files: Vec<DiffFile>,
    },
    Command {
        command: String,
        working_directory: Option<String>,
    },
    Questionnaire {
        questions: Vec<BubbleQuestion>,
    },
    Resources {
        resources: Vec<BubbleResource>,
    },
    Plan {
        steps: Vec<String>,
        #[serde(default)]
        cautions: Vec<String>,
    },
    Progress {
        label: String,
        fraction: Option<f64>,
        #[serde(default)]
        steps: Vec<ProgressStep>,
    },
    Report {
        sections: Vec<ReportSection>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DiffFile {
    pub path: String,
    pub operation: String,
    pub diff: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BubbleQuestion {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "required")]
    pub required: bool,
    pub response: ResponseSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

fn required() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BubbleResource {
    pub kind: String,
    pub name: String,
    pub access: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_mode: Option<ResourceAccessMode>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ResourceAccessMode {
    Read,
    Write,
    Shell,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProgressStep {
    pub label: String,
    pub status: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReportSection {
    pub heading: String,
    pub body: String,
    #[serde(default)]
    pub code: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AvatarOverride {
    pub state: Option<String>,
    pub red_eye_intensity: Option<f64>,
}

impl AvatarOverride {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(state) = &self.state
            && !matches!(
                state.as_str(),
                "neutral"
                    | "surprised"
                    | "thinking"
                    | "happy"
                    | "angry"
                    | "frightened"
                    | "sad"
                    | "hello"
                    | "talking"
                    | "celebrate"
                    | "blink"
            )
        {
            return Err(format!("unknown avatar state: {state}"));
        }
        if self
            .red_eye_intensity
            .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err("red_eye_intensity must be finite and between 0 and 1".into());
        }
        Ok(())
    }
}

fn bounded(text: &str, maximum: usize) -> Result<(), String> {
    if text.len() > maximum {
        Err(format!("bubble text exceeds {maximum} bytes"))
    } else {
        Ok(())
    }
}

impl BubbleContent {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Message { text } => bounded(text, 65_536)?,
            Self::Diff { files } => {
                if files.is_empty() || files.len() > 32 {
                    return Err("diff needs 1-32 files".into());
                }
                let mut total = 0;
                for file in files {
                    if file.path.trim().is_empty()
                        || !matches!(
                            file.operation.as_str(),
                            "create" | "edit" | "delete" | "rename"
                        )
                    {
                        return Err(
                            "diff needs a path and create/edit/delete/rename operation".into()
                        );
                    }
                    bounded(&file.path, 4096)?;
                    total += file.diff.len();
                }
                if total > 524_288 {
                    return Err("diff exceeds 512 KiB".into());
                }
            }
            Self::Command {
                command,
                working_directory,
            } => {
                if command.trim().is_empty() {
                    return Err("command must not be empty".into());
                }
                bounded(command, 65_536)?;
                if let Some(path) = working_directory {
                    bounded(path, 4096)?;
                }
            }
            Self::Questionnaire { questions } => {
                if questions.is_empty() || questions.len() > 32 {
                    return Err("questionnaire needs 1-32 questions".into());
                }
                let mut ids = std::collections::HashSet::new();
                for question in questions {
                    if let Some(placeholder) = &question.placeholder {
                        bounded(placeholder, 240)?;
                    }
                    if question.id.trim().is_empty()
                        || question.id.len() > 128
                        || !ids.insert(&question.id)
                        || question.title.trim().is_empty()
                    {
                        return Err(
                            "question IDs must be nonempty and unique; titles must be nonempty"
                                .into(),
                        );
                    }
                    bounded(&question.title, 512)?;
                    bounded(&question.description, 4096)?;
                    question.response.validate()?;
                    for choice in &question.response.choices {
                        bounded(&choice.id, 128)?;
                        bounded(&choice.label, 512)?;
                        if let Some(description) = &choice.description {
                            bounded(description, 4096)?;
                        }
                    }
                    if question.response.choices.len() > 64 {
                        return Err("question has too many choices".into());
                    }
                }
            }
            Self::Resources { resources } => {
                if resources.is_empty() || resources.len() > 64 {
                    return Err("resources needs 1-64 entries".into());
                }
                for resource in resources {
                    if !matches!(
                        resource.kind.as_str(),
                        "file" | "directory" | "path" | "network" | "tool" | "capability"
                    ) || resource.name.trim().is_empty()
                    {
                        return Err("resource needs a supported kind and nonempty name".into());
                    }
                    if resource.kind == "path" && resource.access_mode.is_none() {
                        return Err("path resources need a structured access_mode".into());
                    }
                    if resource.access_mode.is_some()
                        && !matches!(resource.kind.as_str(), "file" | "directory" | "path")
                    {
                        return Err("access_mode is only supported for filesystem resources".into());
                    }
                    bounded(&resource.name, 4096)?;
                    bounded(&resource.access, 512)?;
                }
            }
            Self::Plan { steps, cautions } => {
                if steps.is_empty() || steps.len() > 64 || cautions.len() > 32 {
                    return Err("plan needs 1-64 steps and at most 32 cautions".into());
                }
                for text in steps.iter().chain(cautions) {
                    bounded(text, 4096)?;
                }
            }
            Self::Progress {
                label,
                fraction,
                steps,
            } => {
                bounded(label, 512)?;
                if fraction.is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
                    || steps.len() > 64
                {
                    return Err(
                        "progress fraction must be between 0 and 1; at most 64 steps".into(),
                    );
                }
                for step in steps {
                    bounded(&step.label, 512)?;
                    if !matches!(
                        step.status.as_str(),
                        "pending" | "active" | "done" | "failed"
                    ) {
                        return Err("unknown progress step status".into());
                    }
                }
            }
            Self::Report { sections } => {
                if sections.is_empty() || sections.len() > 32 {
                    return Err("report needs 1-32 sections".into());
                }
                for section in sections {
                    bounded(&section.heading, 512)?;
                    bounded(&section.body, 16_384)?;
                }
            }
        }
        Ok(())
    }

    pub fn validate_answer(&self, answer: &Answer) -> Result<(), String> {
        let Self::Questionnaire { questions } = self else {
            return Ok(());
        };
        if !answer.selected_choice_ids.is_empty() {
            return Ok(());
        }
        let values = answer
            .value
            .as_object()
            .ok_or("questionnaire answer must be an object keyed by question ID")?;
        for id in values.keys() {
            if !questions.iter().any(|q| &q.id == id) {
                return Err(format!("unknown question ID: {id}"));
            }
        }
        for question in questions {
            match values.get(&question.id) {
                None if question.required => {
                    return Err(format!("answer required: {}", question.title));
                }
                None => {}
                Some(value) => {
                    if question.required
                        && ((question.response.value_type == ResponseValueType::Text
                            && value.as_str().is_some_and(|v| v.trim().is_empty()))
                            || (question.response.value_type == ResponseValueType::MultiChoice
                                && value.as_array().is_some_and(Vec::is_empty)))
                    {
                        return Err(format!("answer required: {}", question.title));
                    }
                    question
                        .response
                        .validate_value(value)
                        .map_err(|error| format!("{}: {error}", question.title))?;
                }
            }
        }
        Ok(())
    }
}

impl ResponseSpec {
    pub fn validate_value(&self, value: &Value) -> Result<(), String> {
        let choice = |v: &Value| self.choices.iter().any(|c| &c.value == v);
        match self.value_type {
            ResponseValueType::SingleChoice if !self.allow_custom && !choice(value) => {
                Err("answer is not one of the provided choices".into())
            }
            ResponseValueType::MultiChoice => {
                let values = value
                    .as_array()
                    .ok_or("multiple-choice answer must be an array")?;
                if values
                    .iter()
                    .enumerate()
                    .any(|(i, v)| values[..i].contains(v))
                {
                    return Err("multiple-choice answers must be unique".into());
                }
                if !self.allow_custom && values.iter().any(|v| !choice(v)) {
                    return Err("answer contains an unknown choice".into());
                }
                Ok(())
            }
            ResponseValueType::SingleChoice => Ok(()),
            _ => self.validate_answer(&Answer {
                source: "form".into(),
                selected_choice_ids: self
                    .choices
                    .iter()
                    .filter(|c| &c.value == value)
                    .map(|c| c.id.clone())
                    .collect(),
                value: value.clone(),
                note: None,
            }),
        }
    }
}
