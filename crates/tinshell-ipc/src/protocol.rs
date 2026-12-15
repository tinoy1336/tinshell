//! Command-bus request, reply and exit-code types.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::frame::PROTOCOL_VERSION;

/// One command-bus request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub version: u16,
    pub id: u64,
    pub call: Call,
}

impl Request {
    pub fn new(id: u64, call: Call) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id,
            call,
        }
    }
}

/// Operation requested from an instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Call {
    /// Invoke a command as argv tokens; the first token is the app namespace.
    Invoke { argv: Vec<String> },
    /// List command namespaces served by the instance.
    ListNamespaces,
    /// Report loaded lazy apps without loading any.
    LazyStatus,
    /// Liveness check.
    Ping,
    /// Stop this instance cleanly.
    Quit,
}

/// One command-bus reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub version: u16,
    pub id: u64,
    pub reply: Reply,
}

impl Response {
    pub fn new(id: u64, reply: Reply) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id,
            reply,
        }
    }
}

/// Reply body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Reply {
    /// Text command result, printed verbatim.
    Text { text: String },
    /// Structured JSON result, printed compactly. Common for envelopes whose
    /// own `ok` field does not change the process exit code.
    Json { value: Value },
    /// Command failure rendered as `error: <message>` with exit code 1.
    Error { error: ErrorKind, message: String },
}

impl Reply {
    pub fn text(text: impl Into<String>) -> Self {
        Reply::Text { text: text.into() }
    }

    pub fn json(value: Value) -> Self {
        Reply::Json { value }
    }

    pub fn error(error: ErrorKind, message: impl Into<String>) -> Self {
        Reply::Error {
            error,
            message: message.into(),
        }
    }

    /// Text written to stdout, or `None` when stdout stays empty.
    pub fn stdout(&self) -> Option<String> {
        match self {
            Reply::Text { text } if text.is_empty() => None,
            Reply::Text { text } => Some(format!("{text}\n")),
            Reply::Json { value } => Some(format!("{value}\n")),
            Reply::Error { message, .. } => Some(format!("error: {message}\n")),
        }
    }
}

/// Machine-readable error categories for command replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorKind {
    Usage,
    UnknownCommand,
    UnknownPath,
    InvalidValue,
    Cancelled,
    Busy,
    Unavailable,
    Denied,
    Internal,
}

/// Exit code for a command reply: text and JSON exit 0, error exits 1.
pub fn exit_code_for_reply(reply: &Reply) -> i32 {
    match reply {
        Reply::Text { .. } | Reply::Json { .. } => 0,
        Reply::Error { .. } => 1,
    }
}

/// Validate a command namespace token.
///
/// Namespaces start with a lowercase letter and continue with lowercase
/// letters, digits or hyphens. App names, `applets` and `lazy` follow this
/// form; instance quit is `Call::Quit`, not a namespace.
pub fn validate_namespace(namespace: &str) -> bool {
    let mut chars = namespace.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Validate an invoke argv.
pub fn validate_invoke(argv: &[String]) -> Result<(), (ErrorKind, String)> {
    let Some(namespace) = argv.first() else {
        return Err((ErrorKind::Usage, "empty command".to_string()));
    };
    if !validate_namespace(namespace) {
        return Err((
            ErrorKind::Usage,
            format!("invalid command namespace '{namespace}'"),
        ));
    }
    if argv.len() < 2 {
        return Err((
            ErrorKind::Usage,
            format!("missing command for '{namespace}'"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_and_response_round_trip_through_json() {
        let request = Request::new(
            4,
            Call::Invoke {
                argv: vec!["notes".into(), "open".into(), "foo.md".into()],
            },
        );
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(
            json,
            json!({
                "version": 1,
                "id": 4,
                "call": {"type": "invoke", "argv": ["notes", "open", "foo.md"]}
            })
        );
        assert_eq!(serde_json::from_value::<Request>(json).unwrap(), request);

        let response = Response::new(4, Reply::text("ok"));
        let json = serde_json::to_value(&response).unwrap();
        assert_eq!(
            json,
            json!({"version": 1, "id": 4, "reply": {"kind": "text", "text": "ok"}})
        );
        assert_eq!(serde_json::from_value::<Response>(json).unwrap(), response);
    }

    #[test]
    fn call_variants_serialize_with_type_tag() {
        assert_eq!(
            serde_json::to_value(Call::ListNamespaces).unwrap(),
            json!({"type": "list-namespaces"})
        );
        assert_eq!(
            serde_json::to_value(Call::LazyStatus).unwrap(),
            json!({"type": "lazy-status"})
        );
        assert_eq!(
            serde_json::to_value(Call::Ping).unwrap(),
            json!({"type": "ping"})
        );
        assert_eq!(
            serde_json::to_value(Call::Quit).unwrap(),
            json!({"type": "quit"})
        );
    }

    #[test]
    fn reply_stdout_and_exit_codes_match_rules() {
        let text = Reply::text("hello");
        assert_eq!(text.stdout(), Some("hello\n".to_string()));
        assert_eq!(exit_code_for_reply(&text), 0);
        assert_eq!(Reply::text("").stdout(), None);

        let json = Reply::json(json!({"ok": false, "error": {"kind": "denied"}}));
        assert_eq!(
            json.stdout(),
            Some("{\"ok\":false,\"error\":{\"kind\":\"denied\"}}\n".to_string())
        );
        assert_eq!(exit_code_for_reply(&json), 0);

        let error = Reply::error(ErrorKind::Cancelled, "cancelled");
        assert_eq!(error.stdout(), Some("error: cancelled\n".to_string()));
        assert_eq!(exit_code_for_reply(&error), 1);
    }

    #[test]
    fn reply_error_kind_serializes_kebab_case() {
        let value = serde_json::to_value(Reply::error(ErrorKind::UnknownPath, "x")).unwrap();
        assert_eq!(
            value,
            json!({"kind": "error", "error": "unknown-path", "message": "x"})
        );
    }

    #[test]
    fn namespace_validation_enforces_lowercase_prefix() {
        assert!(validate_namespace("dock"));
        assert!(validate_namespace("notes"));
        assert!(validate_namespace("media-preview"));
        assert!(validate_namespace("applets"));
        assert!(validate_namespace("a1"));
        assert!(!validate_namespace(""));
        assert!(!validate_namespace("Dock"));
        assert!(!validate_namespace("1dock"));
        assert!(!validate_namespace("dock_menu"));
        assert!(!validate_namespace("dock menu"));
    }

    #[test]
    fn invoke_validation_requires_namespace_and_command() {
        assert_eq!(
            validate_invoke(&[]),
            Err((ErrorKind::Usage, "empty command".into()))
        );
        assert_eq!(
            validate_invoke(&["Bad".into(), "ping".into()]),
            Err((ErrorKind::Usage, "invalid command namespace 'Bad'".into()))
        );
        assert_eq!(
            validate_invoke(&["dock".into()]),
            Err((ErrorKind::Usage, "missing command for 'dock'".into()))
        );
        assert_eq!(validate_invoke(&["dock".into(), "ping".into()]), Ok(()));
    }
}
