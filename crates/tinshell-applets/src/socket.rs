//! Applets socket frame dispatch for the pre-login greeter and in-repo
//! clients.

use tinshell_ipc::applets::{
    APPLETS_SOCKET_PROTO, AppletEnvelope, AppletError, AppletErrorKind, ClientFrame, ServerFrame,
    UNCORRELATED_ID, validate_hello, validate_request,
};

use crate::backend::Backend;

/// Handle one decoded client frame. Returns the server frame to write back.
pub fn handle_frame(backend: &mut Backend, frame: ClientFrame, user: String) -> ServerFrame {
    match frame {
        ClientFrame::Hello { id, proto } => match validate_hello(&id, proto) {
            Ok(()) => ServerFrame::Hello {
                id,
                proto: APPLETS_SOCKET_PROTO,
                pid: std::process::id(),
                user,
                build: None,
            },
            Err(error) => ServerFrame::Reply {
                id: if id.is_empty() {
                    UNCORRELATED_ID.to_string()
                } else {
                    id
                },
                envelope: AppletEnvelope::Error(AppletError {
                    kind: AppletErrorKind::BadArg,
                    message: error.to_string(),
                }),
            },
        },
        ClientFrame::Request {
            id,
            domain,
            member,
            args,
        } => match validate_request(&id, &domain, &member) {
            Ok(()) => {
                let envelope = backend.call(&domain, &member, &args);
                ServerFrame::Reply { id, envelope }
            }
            Err(error) => ServerFrame::Reply {
                id: if id.is_empty() {
                    UNCORRELATED_ID.to_string()
                } else {
                    id
                },
                envelope: AppletEnvelope::Error(AppletError {
                    kind: AppletErrorKind::BadArg,
                    message: error.to_string(),
                }),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hello_returns_protocol_metadata() {
        let mut backend = Backend::new();
        let frame = handle_frame(
            &mut backend,
            ClientFrame::Hello {
                id: "1".into(),
                proto: 1,
            },
            "greeter".into(),
        );
        match frame {
            ServerFrame::Hello {
                id, proto, user, ..
            } => {
                assert_eq!(id, "1");
                assert_eq!(proto, 1);
                assert_eq!(user, "greeter");
            }
            other => panic!("expected hello, got {other:?}"),
        }
    }

    #[test]
    fn request_reply_echoes_id_and_rejects_bad_id() {
        let mut backend = Backend::new();
        let reply = handle_frame(
            &mut backend,
            ClientFrame::Request {
                id: "7".into(),
                domain: "cpu".into(),
                member: "cpuUtilization".into(),
                args: vec![json!(null)],
            },
            "greeter".into(),
        );
        match reply {
            ServerFrame::Reply { id, envelope } => {
                assert_eq!(id, "7");
                assert!(matches!(envelope, AppletEnvelope::Error(_)));
            }
            other => panic!("expected reply, got {other:?}"),
        }
        let bad = handle_frame(
            &mut backend,
            ClientFrame::Request {
                id: "".into(),
                domain: "cpu".into(),
                member: "cpuUtilization".into(),
                args: Vec::new(),
            },
            "greeter".into(),
        );
        match bad {
            ServerFrame::Reply { envelope, .. } => {
                assert!(matches!(envelope, AppletEnvelope::Error(_)));
            }
            other => panic!("expected reply, got {other:?}"),
        }
    }
}
