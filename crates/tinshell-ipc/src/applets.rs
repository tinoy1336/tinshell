//! Typed applets socket protocol.
//!
//! The applets backend socket keeps the length-prefixed JSON framing and one
//! request/reply correlation per frame. A client sends one `Hello` frame per
//! connection, then any number of `Request` frames, each carrying a client id
//! that the server echoes. Replies use the structured envelope with the same
//! error kinds as the previous protocol: `unknown-path`, `bad-arg`,
//! `call-failed`, `no-sample` and `denied`.

use serde::de::{self, Deserializer};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

/// Request namespace served by the applets backend.
pub const APPLETS_NAMESPACE: &str = "applets";

/// Applets socket protocol version.
pub const APPLETS_SOCKET_PROTO: u16 = 1;

/// Largest applets frame body.
pub const MAX_APPLETS_FRAME_BYTES: usize = 256 * 1024;

/// Correlation id used for a reply the server cannot attribute.
pub const UNCORRELATED_ID: &str = "0";

/// Largest accepted correlation id.
pub const MAX_ID_LEN: usize = 64;

/// Frames sent by a client to the applets backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ClientFrame {
    Hello {
        id: String,
        proto: u16,
    },
    Request {
        id: String,
        domain: String,
        member: String,
        #[serde(default)]
        args: Vec<Value>,
    },
}

/// Frames sent by the applets backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ServerFrame {
    Hello {
        id: String,
        proto: u16,
        pid: u32,
        user: String,
        build: Option<String>,
    },
    Reply {
        id: String,
        envelope: AppletEnvelope,
    },
}

/// Structured applet error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppletError {
    pub kind: AppletErrorKind,
    pub message: String,
}

/// Machine-readable applet error categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppletErrorKind {
    UnknownPath,
    BadArg,
    CallFailed,
    NoSample,
    Denied,
}

/// Applet reply envelope: either `{"ok":true,"value":...}` or
/// `{"ok":false,"error":{"kind":...,"message":...}}`.
#[derive(Debug, Clone, PartialEq)]
pub enum AppletEnvelope {
    Ok(Value),
    Error(AppletError),
}

impl AppletEnvelope {
    pub fn ok(value: Value) -> Self {
        AppletEnvelope::Ok(value)
    }

    pub fn error(kind: AppletErrorKind, message: impl Into<String>) -> Self {
        AppletEnvelope::Error(AppletError {
            kind,
            message: message.into(),
        })
    }
}

impl Serialize for AppletEnvelope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        match self {
            AppletEnvelope::Ok(value) => {
                map.serialize_entry("ok", &true)?;
                map.serialize_entry("value", value)?;
            }
            AppletEnvelope::Error(error) => {
                map.serialize_entry("ok", &false)?;
                map.serialize_entry("error", error)?;
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for AppletEnvelope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawEnvelope::deserialize(deserializer)?;
        match raw.ok {
            true => Ok(AppletEnvelope::Ok(raw.value.unwrap_or(Value::Null))),
            false => raw
                .error
                .map(AppletEnvelope::Error)
                .ok_or_else(|| de::Error::custom("error envelope has no error object")),
        }
    }
}

#[derive(Deserialize)]
struct RawEnvelope {
    ok: bool,
    #[serde(default)]
    value: Option<Value>,
    #[serde(default)]
    error: Option<AppletError>,
}

/// Validation failure on an applets frame.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AppletFrameError {
    #[error("invalid id: {0}")]
    InvalidId(String),
    #[error("unsupported applets protocol version {0}")]
    VersionMismatch(u16),
    #[error("invalid domain: {0}")]
    InvalidDomain(String),
    #[error("invalid member: {0}")]
    InvalidMember(String),
}

/// Validate a correlation id: non-empty, at most 64 bytes, no whitespace.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

/// Validate a client hello frame.
pub fn validate_hello(id: &str, proto: u16) -> Result<(), AppletFrameError> {
    if !valid_id(id) {
        return Err(AppletFrameError::InvalidId(id.to_string()));
    }
    if proto != APPLETS_SOCKET_PROTO {
        return Err(AppletFrameError::VersionMismatch(proto));
    }
    Ok(())
}

/// Validate a client request frame.
pub fn validate_request(id: &str, domain: &str, member: &str) -> Result<(), AppletFrameError> {
    if !valid_id(id) {
        return Err(AppletFrameError::InvalidId(id.to_string()));
    }
    if !valid_token(domain) {
        return Err(AppletFrameError::InvalidDomain(domain.to_string()));
    }
    if !valid_token(member) {
        return Err(AppletFrameError::InvalidMember(member.to_string()));
    }
    Ok(())
}

fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ok_and_error_envelopes_match_wire_shape() {
        let ok = AppletEnvelope::ok(json!({"value": 1}));
        assert_eq!(
            serde_json::to_value(&ok).unwrap(),
            json!({"ok": true, "value": {"value": 1}})
        );
        let decoded: AppletEnvelope = serde_json::from_str(r#"{"ok":true}"#).unwrap();
        assert_eq!(decoded, AppletEnvelope::Ok(Value::Null));

        let err = AppletEnvelope::error(AppletErrorKind::UnknownPath, "no such member");
        assert_eq!(
            serde_json::to_value(&err).unwrap(),
            json!({"ok": false, "error": {"kind": "unknown-path", "message": "no such member"}})
        );
        let decoded: AppletEnvelope = serde_json::from_value(serde_json::json!({
            "ok": false,
            "error": {"kind": "call-failed", "message": "boom"}
        }))
        .unwrap();
        assert_eq!(
            decoded,
            AppletEnvelope::error(AppletErrorKind::CallFailed, "boom")
        );
    }

    #[test]
    fn error_kind_strings_are_exact() {
        for (kind, text) in [
            (AppletErrorKind::UnknownPath, "unknown-path"),
            (AppletErrorKind::BadArg, "bad-arg"),
            (AppletErrorKind::CallFailed, "call-failed"),
            (AppletErrorKind::NoSample, "no-sample"),
            (AppletErrorKind::Denied, "denied"),
        ] {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(text));
        }
        let bad = serde_json::from_value::<AppletErrorKind>(json!("bogus"));
        assert!(bad.is_err());
    }

    #[test]
    fn client_and_server_frames_round_trip() {
        let hello = ClientFrame::Hello {
            id: "1".into(),
            proto: APPLETS_SOCKET_PROTO,
        };
        assert_eq!(
            serde_json::to_value(&hello).unwrap(),
            json!({"type": "hello", "id": "1", "proto": 1})
        );
        let request = ClientFrame::Request {
            id: "2".into(),
            domain: "volume".into(),
            member: "get".into(),
            args: vec![json!({"step": 5})],
        };
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({"type": "request", "id": "2", "domain": "volume", "member": "get", "args": [{"step": 5}]})
        );
        let decoded: ClientFrame =
            serde_json::from_value(serde_json::to_value(&request).unwrap()).unwrap();
        assert_eq!(decoded, request);

        let reply = ServerFrame::Reply {
            id: "2".into(),
            envelope: AppletEnvelope::ok(json!(42)),
        };
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            json!({"type": "reply", "id": "2", "envelope": {"ok": true, "value": 42}})
        );
        let decoded: ServerFrame =
            serde_json::from_value(serde_json::to_value(&reply).unwrap()).unwrap();
        assert_eq!(decoded, reply);
    }

    #[test]
    fn hello_and_request_validation_catch_bad_frames() {
        assert_eq!(validate_hello("1", 1), Ok(()));
        assert_eq!(
            validate_hello("", 1),
            Err(AppletFrameError::InvalidId(String::new()))
        );
        assert_eq!(
            validate_hello("bad id", 1),
            Err(AppletFrameError::InvalidId("bad id".into()))
        );
        assert_eq!(
            validate_hello("1", 2),
            Err(AppletFrameError::VersionMismatch(2))
        );
        assert_eq!(validate_request("1", "volume", "get"), Ok(()));
        assert_eq!(
            validate_request("1", "", "get"),
            Err(AppletFrameError::InvalidDomain(String::new()))
        );
        assert_eq!(
            validate_request("1", "volume", "bad member"),
            Err(AppletFrameError::InvalidMember("bad member".into()))
        );
    }

    #[test]
    fn ids_are_bounded() {
        assert!(valid_id(&"a".repeat(MAX_ID_LEN)));
        assert!(!valid_id(&"a".repeat(MAX_ID_LEN + 1)));
        assert!(valid_id(UNCORRELATED_ID));
    }
}
