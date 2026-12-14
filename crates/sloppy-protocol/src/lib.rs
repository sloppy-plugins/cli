use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub mod bubble;
pub mod connection;
pub mod plugin;
pub mod storage;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    Information,
    Success,
    Warning,
    Error,
    Progress,
    Approval,
    Question,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NotificationState {
    Pending,
    Submitted,
    Resolved,
    Cancelled,
}

impl NotificationState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Submitted => "submitted",
            Self::Resolved => "resolved",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResponseValueType {
    Boolean,
    SingleChoice,
    MultiChoice,
    Text,
    Number,
    Json,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Origin {
    pub application: String,
    pub plugin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
    pub instance: String,
    pub session_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ResponseChoice {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub value: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ResponseSpec {
    pub value_type: ResponseValueType,
    #[serde(default)]
    pub choices: Vec<ResponseChoice>,
    pub allow_custom: bool,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CreateNotification {
    pub origin: Origin,
    pub kind: NotificationKind,
    pub title: String,
    pub message: String,
    #[serde(default)]
    pub details: Value,
    pub requires_response: bool,
    pub response: Option<ResponseSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bubble: Option<bubble::BubbleContent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<bubble::AvatarOverride>,
}

impl CreateNotification {
    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty() {
            return Err("title must not be empty".into());
        }
        if self.requires_response && self.response.is_none() {
            return Err("response is required when requires_response is true".into());
        }
        if !self.requires_response && self.response.is_some() {
            return Err("response must be omitted when requires_response is false".into());
        }
        if let Some(spec) = &self.response {
            spec.validate()?;
        }
        if let Some(content) = &self.bubble {
            content.validate()?;
            if matches!(content, bubble::BubbleContent::Questionnaire { .. })
                && !self
                    .response
                    .as_ref()
                    .is_some_and(|s| s.value_type == ResponseValueType::Json && s.allow_custom)
            {
                return Err("questionnaire requires a JSON response with allow_custom=true".into());
            }
        }
        if let Some(avatar) = &self.avatar {
            avatar.validate()?;
        }
        Ok(())
    }

    pub fn validate_answer(&self, answer: &Answer) -> Result<(), String> {
        self.response
            .as_ref()
            .ok_or("response specification missing")?
            .validate_answer(answer)?;
        if let Some(bubble) = &self.bubble {
            bubble.validate_answer(answer)?;
        }
        Ok(())
    }
}

impl ResponseSpec {
    pub fn validate(&self) -> Result<(), String> {
        let spec = self;
        if spec.minimum.is_some_and(|value| !value.is_finite())
            || spec.maximum.is_some_and(|value| !value.is_finite())
            || matches!((spec.minimum, spec.maximum), (Some(low), Some(high)) if low > high)
        {
            return Err("numeric bounds must be finite and minimum cannot exceed maximum".into());
        }
        if spec.choices.is_empty() && !spec.allow_custom {
            return Err("response needs choices or allow_custom=true".into());
        }
        if matches!(
            spec.value_type,
            ResponseValueType::SingleChoice | ResponseValueType::MultiChoice
        ) && spec.choices.is_empty()
            && !spec.allow_custom
        {
            return Err("choice responses need choices or allow_custom=true".into());
        }
        let mut ids = std::collections::HashSet::new();
        if spec
            .choices
            .iter()
            .any(|choice| choice.id.is_empty() || !ids.insert(choice.id.as_str()))
        {
            return Err("choice ids must be non-empty and unique".into());
        }
        Ok(())
    }
}

impl ResponseSpec {
    pub fn validate_answer(&self, answer: &Answer) -> Result<(), String> {
        let mut ids = std::collections::HashSet::new();
        if answer.selected_choice_ids.iter().any(|id| !ids.insert(id)) {
            return Err("selected choice ids must be unique".into());
        }
        if answer.selected_choice_ids.is_empty() && !self.allow_custom {
            return Err("selected_choice_ids is required when custom values are disallowed".into());
        }
        for selected in &answer.selected_choice_ids {
            if !self.choices.iter().any(|choice| &choice.id == selected) {
                return Err(format!("unknown choice id: {selected}"));
            }
        }

        match self.value_type {
            ResponseValueType::Boolean if !answer.value.is_boolean() => {
                return Err("answer value must be a boolean".into());
            }
            ResponseValueType::Number => {
                let value = answer
                    .value
                    .as_f64()
                    .ok_or_else(|| "answer value must be a number".to_owned())?;
                if let Some(minimum) = self.minimum
                    && value < minimum
                {
                    return Err(format!("answer value must be at least {minimum}"));
                }
                if let Some(maximum) = self.maximum
                    && value > maximum
                {
                    return Err(format!("answer value must be at most {maximum}"));
                }
            }
            ResponseValueType::Text if !answer.value.is_string() => {
                return Err("answer value must be a string".into());
            }
            ResponseValueType::SingleChoice => {
                if answer.selected_choice_ids.len() > 1 {
                    return Err("single_choice accepts at most one selected choice".into());
                }
                if answer.selected_choice_ids.is_empty() && !self.allow_custom {
                    return Err("selected_choice_ids is required".into());
                }
            }
            ResponseValueType::MultiChoice => {
                if answer.selected_choice_ids.is_empty() && !self.allow_custom {
                    return Err("selected_choice_ids is required".into());
                }
            }
            ResponseValueType::Json | ResponseValueType::Boolean | ResponseValueType::Text => {}
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Answer {
    pub source: String,
    #[serde(default)]
    pub selected_choice_ids: Vec<String>,
    #[serde(default)]
    pub value: Value,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Resolution {
    pub answered_at_ms: u128,
    pub answer: Answer,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Acknowledgement {
    pub source: String,
    pub status: String,
    pub message: Option<String>,
    pub created_at_ms: u128,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Notification {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<Uuid>,
    #[serde(flatten)]
    pub content: CreateNotification,
    pub state: NotificationState,
    pub created_at_ms: u128,
    pub updated_at_ms: u128,
    pub resolution: Option<Resolution>,
    #[serde(default)]
    pub acknowledgements: Vec<Acknowledgement>,
    pub cancellation: Option<Cancellation>,
    #[serde(default)]
    pub presentation: plugin::BubbleLayout,
    #[serde(default)]
    pub plugin_name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AcknowledgementRequest {
    pub source: String,
    pub status: String,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CancellationRequest {
    pub source: String,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Cancellation {
    pub source: String,
    pub reason: String,
    pub cancelled_at_ms: u128,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ErrorResponse {
    pub error: String,
}

pub fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock must be after Unix epoch")
        .as_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval() -> CreateNotification {
        CreateNotification {
            origin: Origin {
                application: "test".into(),
                plugin: "demo".into(),
                plugin_version: None,
                instance: "local".into(),
                session_id: None,
            },
            kind: NotificationKind::Approval,
            title: "Approve?".into(),
            message: "Do the thing".into(),
            details: Value::Null,
            requires_response: true,
            response: Some(ResponseSpec {
                value_type: ResponseValueType::SingleChoice,
                choices: vec![ResponseChoice {
                    id: "yes".into(),
                    label: "Yes".into(),
                    description: None,
                    value: Value::String("yes".into()),
                }],
                allow_custom: false,
                minimum: None,
                maximum: None,
            }),
            bubble: None,
            avatar: None,
        }
    }

    #[test]
    fn validates_approval() {
        assert!(approval().validate().is_ok());
    }

    #[test]
    fn rejects_missing_response_spec() {
        let mut item = approval();
        item.response = None;
        assert_eq!(
            item.validate().unwrap_err(),
            "response is required when requires_response is true"
        );
    }

    #[test]
    fn rejects_duplicate_choice_ids() {
        let mut item = approval();
        let duplicate = item.response.as_ref().unwrap().choices[0].clone();
        item.response.as_mut().unwrap().choices.push(duplicate);
        assert_eq!(
            item.validate().unwrap_err(),
            "choice ids must be non-empty and unique"
        );
    }

    #[test]
    fn validates_numeric_range() {
        let spec = ResponseSpec {
            value_type: ResponseValueType::Number,
            choices: Vec::new(),
            allow_custom: true,
            minimum: Some(1.0),
            maximum: Some(5.0),
        };
        let answer = Answer {
            source: "test".into(),
            selected_choice_ids: Vec::new(),
            value: Value::from(7),
            note: None,
        };
        assert_eq!(
            spec.validate_answer(&answer).unwrap_err(),
            "answer value must be at most 5"
        );
    }

    #[test]
    fn json_choices_do_not_allow_unlisted_custom_values() {
        let mut spec = approval().response.unwrap();
        spec.value_type = ResponseValueType::Json;
        let mut answer = Answer {
            source: "test".into(),
            selected_choice_ids: Vec::new(),
            value: serde_json::json!({"custom":true}),
            note: None,
        };
        assert!(spec.validate_answer(&answer).is_err());
        answer.selected_choice_ids = vec!["yes".into(), "yes".into()];
        assert!(spec.validate_answer(&answer).is_err());
    }

    #[test]
    fn invalid_numeric_bounds_are_rejected_before_display() {
        let mut item = approval();
        item.response.as_mut().unwrap().minimum = Some(5.0);
        item.response.as_mut().unwrap().maximum = Some(1.0);
        assert!(item.validate().is_err());
    }
}
pub mod actions;
pub mod catalogue;
pub mod installation;
pub mod setup;

pub mod migration;
pub mod transaction;
