//! Payload shapes accepted by the promptd request commands.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use tinshell_app::base64;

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

/// Input field mode for `promptd input` and `promptd askpass`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InputMode {
    #[default]
    Masked,
    Text,
    Number,
}

/// Prompt request shared by the input dialog and the askpass bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptRequest {
    pub mode: InputMode,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
}

/// Payload for `promptd input`.
pub type InputPayload = PromptRequest;

/// Payload for `promptd confirm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmPayload {
    #[serde(default)]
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
    #[serde(default)]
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
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub fields: Vec<FormField>,
}

/// Result of an approval prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "kebab-case")]
pub enum ApproveResult {
    Approve {
        #[serde(
            rename = "passwordFile",
            skip_serializing_if = "Option::is_none",
            default
        )]
        password_file: Option<String>,
    },
    Deny,
    AuthFailed {
        error: String,
        attempts: u32,
    },
}

/// Payload decoding failure with its reply category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadError {
    Usage(String),
    Bad(String),
    Invalid(String),
}

/// Decode one base64 payload token into a JSON value.
pub fn decode_json_token(token: Option<&str>, usage: &str) -> Result<Value, PayloadError> {
    let Some(token) = token else {
        return Err(PayloadError::Usage(format!("usage: {usage} <payload-b64>")));
    };
    let decoded = base64::decode_text(token)
        .map_err(|error| PayloadError::Bad(format!("bad payload: {error}")))?;
    serde_json::from_str(&decoded)
        .map_err(|error| PayloadError::Bad(format!("bad payload: {error}")))
}

/// Decode the optional askpass prompt token.
pub fn decode_askpass_prompt(token: Option<&str>) -> Result<String, PayloadError> {
    match token {
        None => Ok("Password:".to_string()),
        Some(token) => base64::decode_text(token)
            .map_err(|error| PayloadError::Bad(format!("bad payload: {error}"))),
    }
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Parse and validate a `promptd input` payload.
pub fn parse_input(value: &Value) -> Result<InputPayload, PayloadError> {
    let title = string_field(value, "title").unwrap_or_default();
    let mode = match value.get("mode").and_then(Value::as_str) {
        Some("masked") => InputMode::Masked,
        Some("text") => InputMode::Text,
        Some("number") => InputMode::Number,
        _ => InputMode::Masked,
    };
    let valid_mode = matches!(
        value.get("mode").and_then(Value::as_str),
        Some("masked" | "text" | "number")
    );
    if title.is_empty() || !valid_mode {
        return Err(PayloadError::Invalid(
            "payload needs title and mode in [masked, text, number]".to_string(),
        ));
    }
    Ok(InputPayload {
        mode,
        title,
        body: string_field(value, "body"),
        placeholder: string_field(value, "placeholder"),
    })
}

/// Parse and validate a `promptd confirm` payload.
pub fn parse_confirm(value: &Value) -> Result<ConfirmPayload, PayloadError> {
    let title = string_field(value, "title").unwrap_or_default();
    if title.is_empty() {
        return Err(PayloadError::Invalid("payload needs a title".to_string()));
    }
    Ok(ConfirmPayload {
        title,
        body: string_field(value, "body"),
        ok_label: string_field(value, "okLabel"),
        cancel_label: string_field(value, "cancelLabel"),
    })
}

/// Parse and validate a `promptd choice` payload.
pub fn parse_choice(value: &Value) -> Result<ChoicePayload, PayloadError> {
    let title = string_field(value, "title").unwrap_or_default();
    let options = value.get("options").and_then(Value::as_array);
    if title.is_empty() || options.is_none_or(Vec::is_empty) {
        return Err(PayloadError::Invalid(
            "payload needs a title and a non-empty options array".to_string(),
        ));
    }
    let options = options
        .unwrap_or(&Vec::new())
        .iter()
        .map(|option| {
            option.as_str().map(ToString::to_string).ok_or_else(|| {
                PayloadError::Bad("bad payload: option must be a string".to_string())
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ChoicePayload {
        title,
        body: string_field(value, "body"),
        options,
    })
}

/// Parse and validate a `promptd form` payload.
pub fn parse_form(value: &Value) -> Result<FormPayload, PayloadError> {
    let title = string_field(value, "title").unwrap_or_default();
    let raw_fields = value.get("fields").and_then(Value::as_array);
    if title.is_empty() || raw_fields.is_none_or(Vec::is_empty) {
        return Err(PayloadError::Invalid(
            "payload needs a title and a non-empty fields array".to_string(),
        ));
    }
    let mut fields = Vec::new();
    for field in raw_fields.unwrap_or(&Vec::new()) {
        let key = string_field(field, "key").unwrap_or_default();
        let label = string_field(field, "label").unwrap_or_default();
        let masked = field
            .get("masked")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        fields.push(FormField { key, label, masked });
    }
    Ok(FormPayload {
        title,
        body: string_field(value, "body"),
        fields,
    })
}

/// Parse and validate a `promptd approve` payload.
pub fn parse_approve(value: &Value) -> Result<ApprovePayload, PayloadError> {
    let raw_commands = value.get("commands").and_then(Value::as_array);
    if raw_commands.is_none_or(Vec::is_empty) {
        return Err(PayloadError::Invalid(
            "payload needs a non-empty commands array".to_string(),
        ));
    }
    let commands = raw_commands
        .unwrap_or(&Vec::new())
        .iter()
        .map(|command| ApproveCommand {
            command: string_field(command, "command").unwrap_or_default(),
            justification: string_field(command, "justification"),
        })
        .collect();
    Ok(ApprovePayload {
        title: string_field(value, "title"),
        commands,
        justification: string_field(value, "justification"),
        error: string_field(value, "error"),
        cache_valid: value.get("cacheValid").and_then(Value::as_bool),
    })
}

/// Serialize form values in field order.
pub fn form_values_to_json(values: &[(String, String)]) -> Value {
    let mut map = serde_json::Map::new();
    for (key, value) in values {
        map.insert(key.clone(), Value::String(value.clone()));
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn payloads_round_trip_through_json() {
        let approve: ApprovePayload = serde_json::from_str(
            r#"{"title":"Run?","commands":[{"command":"pacman -Syu","justification":"update"}],"error":"Previous attempt failed","cacheValid":true}"#,
        )
        .unwrap();
        assert_eq!(approve.commands.len(), 1);
        assert_eq!(approve.error.as_deref(), Some("Previous attempt failed"));
        assert_eq!(approve.cache_valid, Some(true));
        let parsed = parse_approve(&json!({
            "commands": [{"command": "echo ok"}],
            "error": "Previous attempt failed"
        }))
        .unwrap();
        assert_eq!(parsed.error.as_deref(), Some("Previous attempt failed"));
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

    #[test]
    fn approve_result_serializes_the_documented_envelopes() {
        assert_eq!(
            serde_json::to_value(ApproveResult::Approve {
                password_file: None
            })
            .unwrap(),
            json!({"decision": "approve"})
        );
        assert_eq!(
            serde_json::to_value(ApproveResult::Approve {
                password_file: Some("/tmp/file".into())
            })
            .unwrap(),
            json!({"decision": "approve", "passwordFile": "/tmp/file"})
        );
        assert_eq!(
            serde_json::to_value(ApproveResult::Deny).unwrap(),
            json!({"decision": "deny"})
        );
        assert_eq!(
            serde_json::to_value(ApproveResult::AuthFailed {
                error: "Authentication failure".into(),
                attempts: 3
            })
            .unwrap(),
            json!({"decision": "auth-failed", "error": "Authentication failure", "attempts": 3})
        );
    }

    #[test]
    fn parsers_enforce_required_shape() {
        assert_eq!(
            parse_input(&json!({"title": "Name", "mode": "number"}))
                .unwrap()
                .mode,
            InputMode::Number
        );
        assert!(matches!(
            parse_input(&json!({"title": "", "mode": "text"})),
            Err(PayloadError::Invalid(_))
        ));
        assert!(matches!(
            parse_input(&json!({"title": "x", "mode": "other"})),
            Err(PayloadError::Invalid(_))
        ));
        assert!(matches!(
            parse_confirm(&json!({})),
            Err(PayloadError::Invalid(_))
        ));
        assert!(matches!(
            parse_choice(&json!({"title": "pick", "options": []})),
            Err(PayloadError::Invalid(_))
        ));
        assert!(matches!(
            parse_form(&json!({"title": "form", "fields": []})),
            Err(PayloadError::Invalid(_))
        ));
        assert!(matches!(
            parse_approve(&json!({"commands": []})),
            Err(PayloadError::Invalid(_))
        ));
        assert!(matches!(
            parse_choice(&json!({"title": "pick", "options": [1]})),
            Err(PayloadError::Bad(_))
        ));
    }

    #[test]
    fn payload_tokens_decode_base64_json() {
        let token = base64::encode(br#"{"title":"Continue?"}"#);
        let value = decode_json_token(Some(&token), "confirm").unwrap();
        assert_eq!(parse_confirm(&value).unwrap().title, "Continue?");
        assert_eq!(
            decode_json_token(None, "confirm"),
            Err(PayloadError::Usage("usage: confirm <payload-b64>".into()))
        );
        assert_eq!(decode_askpass_prompt(None).unwrap(), "Password:");
        assert_eq!(
            decode_askpass_prompt(Some(&base64::encode(b"Password:"))).unwrap(),
            "Password:"
        );
    }

    #[test]
    fn form_values_keep_field_order() {
        let value =
            form_values_to_json(&[("first".into(), "1".into()), ("second".into(), "2".into())]);
        assert_eq!(value, json!({"first": "1", "second": "2"}));
    }
}
