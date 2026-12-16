//! Parsing of the polkit AuthenticationAgent D-Bus arguments.

use std::collections::BTreeMap;

use crate::dbus::wire::{Message, Value};

/// Introspection XML for the exported agent object.
pub const AGENT_INTROSPECTION_XML: &str = r#"<node>
  <interface name="org.freedesktop.PolicyKit1.AuthenticationAgent">
    <method name="BeginAuthentication">
      <arg type="s" name="action_id" direction="in"/>
      <arg type="s" name="message" direction="in"/>
      <arg type="s" name="icon_name" direction="in"/>
      <arg type="a{ss}" name="details" direction="in"/>
      <arg type="s" name="cookie" direction="in"/>
      <arg type="a(sa{sv})" name="identities" direction="in"/>
    </method>
    <method name="CancelAuthentication">
      <arg type="s" name="cookie" direction="in"/>
    </method>
  </interface>
</node>"#;

/// One polkit identity entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Identity {
    pub kind: String,
    pub details: Vec<(String, Value)>,
}

/// Parsed BeginAuthentication arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct BeginAuthentication {
    pub action_id: String,
    pub message: String,
    pub icon_name: String,
    pub details: BTreeMap<String, String>,
    pub cookie: String,
    pub identities: Vec<Identity>,
}

impl BeginAuthentication {
    /// Parse the method call body.
    ///
    /// D-Bus signature: `sssa{ss}sa(sa{sv})`.
    pub fn from_message(message: &Message) -> Result<Self, String> {
        if message.signature != "sssa{ss}sa(sa{sv})" {
            return Err(format!(
                "unexpected BeginAuthentication signature {}",
                message.signature
            ));
        }
        if message.body.len() != 6 {
            return Err("malformed BeginAuthentication argument count".to_string());
        }
        let action_id = string_arg(&message.body[0])?;
        let body = string_arg(&message.body[1])?;
        let icon_name = string_arg(&message.body[2])?;
        let details = string_map(&message.body[3])?;
        let cookie = string_arg(&message.body[4])?;
        let identities = identity_list(&message.body[5])?;
        Ok(Self {
            action_id,
            message: body,
            icon_name,
            details,
            cookie,
            identities,
        })
    }

    /// The uid of the first `unix-user` identity, with wrapped variants
    /// unpacked.
    pub fn unix_user_uid(&self) -> Option<u32> {
        unix_user_uid(&self.identities)
    }
}

/// The uid of the first `unix-user` identity.
pub fn unix_user_uid(identities: &[Identity]) -> Option<u32> {
    for identity in identities {
        if identity.kind != "unix-user" {
            continue;
        }
        for (key, value) in &identity.details {
            if key == "uid"
                && let Some(uid) = uid_from_value(value)
            {
                return Some(uid);
            }
        }
    }
    None
}

/// Unpack a uid that may arrive inside one or more D-Bus variant layers.
pub fn uid_from_value(value: &Value) -> Option<u32> {
    match value.deep_unwrap() {
        Value::Uint32(uid) => Some(*uid),
        Value::Uint64(uid) => u32::try_from(*uid).ok(),
        Value::Int32(uid) if *uid >= 0 => Some(*uid as u32),
        _ => None,
    }
}

/// Parse CancelAuthentication arguments.
///
/// D-Bus signature: `s`.
pub fn parse_cancel_authentication(message: &Message) -> Result<String, String> {
    if message.signature != "s" {
        return Err(format!(
            "unexpected CancelAuthentication signature {}",
            message.signature
        ));
    }
    match message.body.first() {
        Some(Value::String(cookie)) => Ok(cookie.clone()),
        _ => Err("malformed CancelAuthentication arguments".to_string()),
    }
}

fn string_arg(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        _ => Err("expected string argument".to_string()),
    }
}

fn string_map(value: &Value) -> Result<BTreeMap<String, String>, String> {
    let Value::Dict {
        key_sig,
        value_sig,
        entries,
    } = value
    else {
        return Err("expected string dictionary".to_string());
    };
    if key_sig != "s" || value_sig != "s" {
        return Err("expected string dictionary".to_string());
    }
    let mut map = BTreeMap::new();
    for (key, value) in entries {
        let Value::String(key) = key else {
            return Err("expected string dictionary key".to_string());
        };
        let Value::String(value) = value else {
            return Err("expected string dictionary value".to_string());
        };
        map.insert(key.clone(), value.clone());
    }
    Ok(map)
}

fn identity_list(value: &Value) -> Result<Vec<Identity>, String> {
    let Value::Array { items, .. } = value else {
        return Err("expected identity array".to_string());
    };
    let mut identities = Vec::with_capacity(items.len());
    for item in items {
        let Value::Struct(parts) = item else {
            return Err("expected identity struct".to_string());
        };
        if parts.len() != 2 {
            return Err("expected identity kind and details".to_string());
        }
        let Value::String(kind) = &parts[0] else {
            return Err("expected identity kind".to_string());
        };
        let Value::Dict { entries, .. } = &parts[1] else {
            return Err("expected identity details dictionary".to_string());
        };
        let mut details = Vec::with_capacity(entries.len());
        for (key, value) in entries {
            let Value::String(key) = key else {
                return Err("expected identity detail key".to_string());
            };
            details.push((key.clone(), value.clone()));
        }
        identities.push(Identity {
            kind: kind.clone(),
            details,
        });
    }
    Ok(identities)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbus::wire::Message;

    fn begin_message(uid_value: Value, kind: &str) -> Message {
        Message::method_call(
            5,
            "",
            "/org/freedesktop/PolicyKit1/AuthenticationAgent",
            "org.freedesktop.PolicyKit1.AuthenticationAgent",
            "BeginAuthentication",
            "sssa{ss}sa(sa{sv})",
            vec![
                Value::String("org.example.action".to_string()),
                Value::String("Authentication required".to_string()),
                Value::String("dialog-password".to_string()),
                Value::Dict {
                    key_sig: "s".to_string(),
                    value_sig: "s".to_string(),
                    entries: vec![(
                        Value::String("polkit.caller-pid".to_string()),
                        Value::String("12".to_string()),
                    )],
                },
                Value::String("cookie-9".to_string()),
                Value::Array {
                    element_sig: "(sa{sv})".to_string(),
                    items: vec![Value::Struct(vec![
                        Value::String(kind.to_string()),
                        Value::Dict {
                            key_sig: "s".to_string(),
                            value_sig: "v".to_string(),
                            entries: vec![(Value::String("uid".to_string()), uid_value)],
                        },
                    ])],
                },
            ],
        )
    }

    #[test]
    fn parses_begin_authentication_body() {
        let message = begin_message(Value::Variant(Box::new(Value::Uint32(1000))), "unix-user");
        let begin = BeginAuthentication::from_message(&message).unwrap();
        assert_eq!(begin.action_id, "org.example.action");
        assert_eq!(begin.message, "Authentication required");
        assert_eq!(begin.icon_name, "dialog-password");
        assert_eq!(begin.cookie, "cookie-9");
        assert_eq!(
            begin.details.get("polkit.caller-pid").map(String::as_str),
            Some("12")
        );
        assert_eq!(begin.unix_user_uid(), Some(1000));
    }

    #[test]
    fn wrapped_uid_variants_are_unpacked_recursively() {
        let wrapped = Value::Variant(Box::new(Value::Variant(Box::new(Value::Variant(
            Box::new(Value::Uint32(4242)),
        )))));
        assert_eq!(uid_from_value(&wrapped), Some(4242));
        let begin = begin_message(wrapped, "unix-user");
        assert_eq!(
            BeginAuthentication::from_message(&begin)
                .unwrap()
                .unix_user_uid(),
            Some(4242)
        );
        let bad = Value::Variant(Box::new(Value::String("1000".to_string())));
        assert_eq!(uid_from_value(&bad), None);
        assert_eq!(uid_from_value(&Value::Uint64(7)), Some(7));
    }

    #[test]
    fn missing_unix_user_identity_returns_none() {
        let message = begin_message(Value::Variant(Box::new(Value::Uint32(1000))), "unix-group");
        let begin = BeginAuthentication::from_message(&message).unwrap();
        assert_eq!(begin.unix_user_uid(), None);
        let empty = Message::method_call(
            1,
            "",
            "/a",
            "a.b",
            "BeginAuthentication",
            "sssa{ss}sa(sa{sv})",
            vec![
                Value::String("a".to_string()),
                Value::String("b".to_string()),
                Value::String("".to_string()),
                Value::Dict {
                    key_sig: "s".to_string(),
                    value_sig: "s".to_string(),
                    entries: vec![],
                },
                Value::String("c".to_string()),
                Value::Array {
                    element_sig: "(sa{sv})".to_string(),
                    items: vec![],
                },
            ],
        );
        assert_eq!(
            BeginAuthentication::from_message(&empty)
                .unwrap()
                .unix_user_uid(),
            None
        );
    }

    #[test]
    fn introspection_xml_names_both_agent_methods() {
        assert!(
            AGENT_INTROSPECTION_XML
                .contains("<interface name=\"org.freedesktop.PolicyKit1.AuthenticationAgent\">")
        );
        assert!(AGENT_INTROSPECTION_XML.contains("<method name=\"BeginAuthentication\">"));
        assert!(AGENT_INTROSPECTION_XML.contains("<method name=\"CancelAuthentication\">"));
        assert!(AGENT_INTROSPECTION_XML.contains("type=\"a(sa{sv})\""));
    }

    #[test]
    fn malformed_begin_and_cancel_bodies_report_errors() {
        let mut message = begin_message(Value::Variant(Box::new(Value::Uint32(1))), "unix-user");
        message.signature = "s".to_string();
        assert!(BeginAuthentication::from_message(&message).is_err());
        let mut body = begin_message(Value::Variant(Box::new(Value::Uint32(1))), "unix-user");
        body.body.truncate(5);
        assert!(BeginAuthentication::from_message(&body).is_err());

        let cancel = Message::method_call(
            1,
            "",
            "/a",
            "a.b",
            "CancelAuthentication",
            "s",
            vec![Value::String("cookie-1".to_string())],
        );
        assert_eq!(parse_cancel_authentication(&cancel).unwrap(), "cookie-1");
        let bad = Message::method_call(
            1,
            "",
            "/a",
            "a.b",
            "CancelAuthentication",
            "u",
            vec![Value::Uint32(1)],
        );
        assert!(parse_cancel_authentication(&bad).is_err());
    }
}
