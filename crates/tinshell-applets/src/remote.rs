//! Session applets socket client and remote domain proxy.
//!
//! The greeter login process runs as the separate `greeter` user and reaches
//! the session applets backend over the shared socket. Domains stay owned by
//! the applets crate; this module only transports a request and maps the
//! structured envelope or transport error back into the `Domain` contract.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::domains::{Domain, unknown};
use tinshell_ipc::applets::{
    APPLETS_SOCKET_PROTO, AppletEnvelope, AppletError, AppletErrorKind, ClientFrame, ServerFrame,
};
use tinshell_ipc::{read_frame, write_frame};

/// Error from one applets socket request.
#[derive(Debug, thiserror::Error)]
pub enum SessionSocketError {
    #[error("applets socket io failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("applets socket frame failed: {0}")]
    Frame(String),
    #[error("applets socket answered {0}")]
    Protocol(String),
}

/// Client that sends one Hello and one Request over the applets socket.
pub struct SessionSocketClient {
    path: PathBuf,
    timeout: Duration,
    next_id: u64,
}

impl SessionSocketClient {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            timeout: Duration::from_secs(2),
            next_id: 0,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn id(&mut self) -> String {
        self.next_id += 1;
        self.next_id.to_string()
    }

    /// Call one domain member over a fresh socket connection.
    pub fn request(
        &mut self,
        domain: &str,
        member: &str,
        args: &[Value],
    ) -> Result<AppletEnvelope, SessionSocketError> {
        let mut stream = UnixStream::connect(&self.path)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        let mut reader = stream.try_clone()?;
        let hello_id = self.id();
        let hello = ClientFrame::Hello {
            id: hello_id,
            proto: APPLETS_SOCKET_PROTO,
        };
        write_frame(&mut stream, &hello, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| SessionSocketError::Frame(error.to_string()))?;
        let hello_reply: ServerFrame = read_frame(&mut reader, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| SessionSocketError::Frame(error.to_string()))?;
        match hello_reply {
            ServerFrame::Hello { proto, .. } if proto == APPLETS_SOCKET_PROTO => {}
            ServerFrame::Hello { proto, .. } => {
                return Err(SessionSocketError::Protocol(format!(
                    "unsupported applets protocol {proto}"
                )));
            }
            ServerFrame::Reply { .. } => {
                return Err(SessionSocketError::Protocol(
                    "expected hello reply".to_string(),
                ));
            }
        }
        let request_id = self.id();
        let request = ClientFrame::Request {
            id: request_id.clone(),
            domain: domain.to_string(),
            member: member.to_string(),
            args: args.to_vec(),
        };
        write_frame(&mut stream, &request, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| SessionSocketError::Frame(error.to_string()))?;
        let reply: ServerFrame = read_frame(&mut reader, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| SessionSocketError::Frame(error.to_string()))?;
        match reply {
            ServerFrame::Reply { id, envelope } if id == request_id => Ok(envelope),
            ServerFrame::Reply { id, .. } => Err(SessionSocketError::Protocol(format!(
                "reply id {id} did not match {request_id}"
            ))),
            ServerFrame::Hello { .. } => Err(SessionSocketError::Protocol(
                "expected request reply".to_string(),
            )),
        }
    }
}

/// Domain proxy forwarding every member request to the session applets socket.
pub struct RemoteDomain {
    name: &'static str,
    members: &'static [&'static str],
    client: SessionSocketClient,
}

impl RemoteDomain {
    pub fn new(
        name: &'static str,
        members: &'static [&'static str],
        socket: impl Into<PathBuf>,
    ) -> Self {
        Self {
            name,
            members,
            client: SessionSocketClient::new(socket),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.client = self.client.with_timeout(timeout);
        self
    }

    pub fn client_mut(&mut self) -> &mut SessionSocketClient {
        &mut self.client
    }
}

impl Domain for RemoteDomain {
    fn name(&self) -> &'static str {
        self.name
    }

    fn members(&self) -> &'static [&'static str] {
        self.members
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members.contains(&member) {
            return unknown(self.name, member);
        }
        match self.client.request(self.name, member, args) {
            Ok(AppletEnvelope::Ok(value)) => Ok(value),
            Ok(AppletEnvelope::Error(error)) => Err(error),
            Err(error) => Err(AppletError {
                kind: AppletErrorKind::CallFailed,
                message: format!("{} {member}: {error}", self.name),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread;

    use serde_json::json;

    use tinshell_test_support::ShortTempDir;

    #[test]
    fn client_exchanges_hello_request_and_reply() {
        let dir = ShortTempDir::new("remote-client");
        let socket = dir.join("applets.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let hello =
                read_frame::<_, ClientFrame>(&mut stream, tinshell_ipc::MAX_FRAME_BYTES).unwrap();
            match hello {
                ClientFrame::Hello { id, proto } => {
                    assert_eq!(proto, APPLETS_SOCKET_PROTO);
                    write_frame(
                        &mut stream,
                        &ServerFrame::Hello {
                            id,
                            proto: APPLETS_SOCKET_PROTO,
                            pid: 1,
                            user: "greeter".into(),
                            build: None,
                        },
                        tinshell_ipc::MAX_FRAME_BYTES,
                    )
                    .unwrap();
                }
                other => panic!("expected hello, got {other:?}"),
            }
            let request =
                read_frame::<_, ClientFrame>(&mut stream, tinshell_ipc::MAX_FRAME_BYTES).unwrap();
            match request {
                ClientFrame::Request {
                    id, domain, member, ..
                } => {
                    assert_eq!((domain.as_str(), member.as_str()), ("mpris", "mprisState"));
                    write_frame(
                        &mut stream,
                        &ServerFrame::Reply {
                            id,
                            envelope: AppletEnvelope::ok(json!({"event": [{"noPlayer": true}]})),
                        },
                        tinshell_ipc::MAX_FRAME_BYTES,
                    )
                    .unwrap();
                }
                other => panic!("expected request, got {other:?}"),
            }
        });
        let mut client = SessionSocketClient::new(&socket).with_timeout(Duration::from_secs(3));
        let value = client.request("mpris", "mprisState", &[]).unwrap();
        assert!(matches!(value, AppletEnvelope::Ok(_)));
        server.join().unwrap();
    }

    #[test]
    fn remote_domain_maps_transport_and_denied_errors() {
        let dir = ShortTempDir::new("remote-domain");
        let socket = dir.join("missing.sock");
        let mut domain = RemoteDomain::new("mpris", &["mprisState", "playPause"], &socket);
        let error = domain.call("mprisState", &[]).unwrap_err();
        assert_eq!(error.kind, AppletErrorKind::CallFailed);
        assert!(error.message.contains("mprisState"));
        let unknown = domain.call("nope", &[]).unwrap_err();
        assert_eq!(unknown.kind, AppletErrorKind::UnknownPath);
    }
}
