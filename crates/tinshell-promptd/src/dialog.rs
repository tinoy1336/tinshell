//! Payload shapes accepted by the promptd request commands.

use serde::{Deserialize, Serialize};

/// Command entry in an approval payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApproveCommand {
    pub command: String,
    #[serde(default)]
    pub justification: Option<String>,
}

/// Payload for `promptd approve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ApprovePayload {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub commands: Vec<ApproveCommand>,
    #[serde(default)]
    pub justification: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub cache_valid: Option<bool>,
}

/// Input field mode for `promptd input`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InputMode {
    #[default]
    Masked,
    Text,
    Number,
}

/// Payload for `promptd input`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputPayload {
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub mode: InputMode,
    #[serde(default)]
    pub placeholder: Option<String>,
}

/// Payload for `promptd confirm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmPayload {
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub ok_label: Option<String>,
    #[serde(default)]
    pub cancel_label: Option<String>,
}

/// Payload for `promptd choice`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoicePayload {
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub options: Vec<String>,
}

/// One form field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormField {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub masked: bool,
}

/// Payload for `promptd form`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormPayload {
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub fields: Vec<FormField>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_round_trip_through_json() {
        let approve: ApprovePayload = serde_json::from_str(
            r#"{"title":"Run?","commands":[{"command":"pacman -Syu","justification":"update"}],"cacheValid":true}"#,
        )
        .unwrap();
        assert_eq!(approve.commands.len(), 1);
        assert_eq!(approve.cache_valid, Some(true));
        let input: InputPayload =
            serde_json::from_str(r#"{"title":"Password","mode":"masked"}"#).unwrap();
        assert_eq!(input.mode, InputMode::Masked);
        let confirm: ConfirmPayload =
            serde_json::from_str(r#"{"title":"Continue?","okLabel":"Yes"}"#).unwrap();
        assert_eq!(confirm.ok_label.as_deref(), Some("Yes"));
        let choice: ChoicePayload =
            serde_json::from_str(r#"{"title":"Pick","options":["a","b"]}"#).unwrap();
        assert_eq!(choice.options.len(), 2);
        let form: FormPayload = serde_json::from_str(
            r#"{"title":"Details","fields":[{"key":"name","label":"Name","masked":false}]}"#,
        )
        .unwrap();
        assert_eq!(form.fields[0].key, "name");
    }
}
