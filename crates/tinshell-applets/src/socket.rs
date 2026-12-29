//! Applets backend socket protocol, listener and peer policy.
//!
//! Frames are the length-prefixed JSON messages from `tinshell_ipc::applets`; the `tinshell-greeter` group reaches only explicit allowlisted members while unlisted domains or members stay owner-only.

use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tinshell_ipc::applets::{
    APPLETS_SOCKET_PROTO, AppletEnvelope, AppletError, AppletErrorKind, AppletFrameError,
    ClientFrame, MAX_APPLETS_FRAME_BYTES, ServerFrame, UNCORRELATED_ID, valid_id, validate_hello,
    validate_request,
};
use tinshell_ipc::frame::FrameError;
use tinshell_ipc::{read_frame, write_frame};
use tinshell_paths::Paths;

use crate::backend::Backend;

/// Mode of the shared-group applets socket.
pub const SOCKET_MODE: u32 = 0o660;

/// Mode of the root-owned socket directory installed by tmpfiles.
pub const SOCKET_DIR_MODE: u32 = 0o2750;

/// Group the socket directory carries so the greeter can connect.
pub const SOCKET_GROUP: &str = "tinshell-greeter";

/// A connection with no complete frame for this long is closed.
pub const SOCKET_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// Write timeout for one reply frame.
pub const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Domains that never cross the socket.
pub const NEVER_EXPOSED_DOMAINS: &[&str] = &["fs", "screengrab", "screengrab-naming"];

/// Members that group peers may call. Every other member is owner-only.
pub const GROUP_ALLOWED_MEMBERS: &[&str] = &[
    "battery batteryColour",
    "battery batteryState",
    "battery chargeThresholdStore.get",
    "battery chargeThresholdStore.ready",
    "battery chargeThresholdStore.reload",
    "battery pluggedSinceStore.get",
    "battery pluggedSinceStore.ready",
    "battery pluggedSinceStore.reload",
    "bluetooth adapterDiscovering",
    "bluetooth adapterExists",
    "bluetooth bluetoothEnabledStore.get",
    "bluetooth bluetoothEnabledStore.ready",
    "bluetooth bluetoothEnabledStore.reload",
    "bluetooth bluetoothRate",
    "bluetooth bluetoothStatus",
    "bluetooth isBluetoothEnabled",
    "bluetooth listBluetoothDevices",
    "bluetooth subscribeBluetoothStatus",
    "brightness brightnessState",
    "brightness setScreenBrightness",
    "cpu cpuTemperature",
    "cpu cpuUtilization",
    "cpu ramUtilization",
    "keyboard enabled",
    "keyboard layout",
    "keyboard showMode",
    "media-window findMediaWindow",
    "mpris mprisState",
    "network netState",
    "notifications isDndEnabled",
    "power isInhibitActive",
    "power-profile onProfileChanged",
    "power-profile profileStore.get",
    "power-profile profileStore.ready",
    "power-profile profileStore.reload",
    "power-profile readProfile",
    "power-supply-events onPowerSupplyEvent",
    "system gpuColour",
    "system gpuTelemetry",
    "system systemTick",
    "system systemUptime",
    "tablet onTabletChange",
    "tablet tabletInfo",
    "tlp tlpProfile",
    "tlp tlpProfileColour",
    "volume sinkReady",
    "volume volumeState",
    "wifi activeWifiSsid",
    "wifi savedSsidList",
    "wifi scanWifiNetworks",
    "wifi subscribeWifiStatus",
    "wifi wifiSnapshot",
    "wifi wifiStatus",
    "workspaces fetchWorkspaceState",
    "workspaces onWorkspaceEvents",
];

/// What a socket peer may do with one resolved domain member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketPolicy {
    Allowed,
    Owner,
    Never,
}

/// Errors from binding or serving the applets socket.
#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    #[error("socket path exists and is not a socket: {0}")]
    NotSocket(PathBuf),
    #[error("socket io error: {0}")]
    Io(#[from] io::Error),
    #[error("socket frame error: {0}")]
    Frame(#[from] FrameError),
}

/// Kernel credentials reported for a connected Unix peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCredentials {
    pub pid: i32,
    pub uid: u32,
    pub gid: u32,
}

/// Classify a resolved member for a socket peer.
pub fn socket_policy(domain: &str, member: &str) -> SocketPolicy {
    if NEVER_EXPOSED_DOMAINS.contains(&domain) {
        return SocketPolicy::Never;
    }
    if listed(GROUP_ALLOWED_MEMBERS, domain, member) {
        return SocketPolicy::Allowed;
    }
    SocketPolicy::Owner
}

/// Check whether the peer may call one resolved member. A missing peer uid
/// fails closed for owner-only members.
pub fn authorize_socket(
    domain: &str,
    member: &str,
    peer_uid: Option<u32>,
    owner_uid: u32,
) -> Result<(), AppletError> {
    match socket_policy(domain, member) {
        SocketPolicy::Allowed => Ok(()),
        SocketPolicy::Never => Err(AppletError {
            kind: AppletErrorKind::Denied,
            message: format!("'{domain}' is not served over the socket"),
        }),
        SocketPolicy::Owner => match peer_uid {
            Some(uid) if uid == owner_uid => Ok(()),
            Some(uid) => Err(AppletError {
                kind: AppletErrorKind::Denied,
                message: format!("'{domain} {member}' is owner-only (peer uid {uid})"),
            }),
            None => Err(AppletError {
                kind: AppletErrorKind::Denied,
                message: format!("'{domain} {member}' is owner-only (peer uid unknown)"),
            }),
        },
    }
}

fn listed(entries: &[&str], domain: &str, member: &str) -> bool {
    entries.iter().any(|entry| {
        entry
            .split_once(' ')
            .is_some_and(|(entry_domain, entry_member)| {
                entry_domain == domain && entry_member == member
            })
    })
}

/// Handle one decoded client frame as a trusted caller. Returns the server
/// frame to write back.
pub fn handle_frame(backend: &mut Backend, frame: ClientFrame, user: String) -> ServerFrame {
    handle_frame_inner(backend, frame, user, None)
}

/// Handle one decoded client frame with socket peer credentials.
pub fn handle_frame_with_peer(
    backend: &mut Backend,
    frame: ClientFrame,
    user: String,
    peer_uid: Option<u32>,
    owner_uid: u32,
) -> ServerFrame {
    handle_frame_inner(backend, frame, user, Some((peer_uid, owner_uid)))
}

fn handle_frame_inner(
    backend: &mut Backend,
    frame: ClientFrame,
    user: String,
    access: Option<(Option<u32>, u32)>,
) -> ServerFrame {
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
                id: reply_id_for(&id),
                envelope: frame_error_envelope(error),
            },
        },
        ClientFrame::Request {
            id,
            domain,
            member,
            args,
        } => {
            let reply_id = reply_id_for(&id);
            if let Err(error) = validate_request(&id, &domain, &member) {
                return ServerFrame::Reply {
                    id: reply_id,
                    envelope: frame_error_envelope(error),
                };
            }
            let Some(resolution) = backend.resolve(&domain, &member) else {
                return ServerFrame::Reply {
                    id: reply_id,
                    envelope: AppletEnvelope::error(
                        AppletErrorKind::UnknownPath,
                        format!("'{domain} {member}' names no member"),
                    ),
                };
            };
            let Some(resolved) = resolution.name else {
                let message = if resolution.ambiguous.is_empty() {
                    format!("'{domain} {member}' names no member")
                } else {
                    format!(
                        "ambiguous '{member}' (candidates: {})",
                        resolution.ambiguous.join(", ")
                    )
                };
                return ServerFrame::Reply {
                    id: reply_id,
                    envelope: AppletEnvelope::error(AppletErrorKind::UnknownPath, message),
                };
            };
            if let Some((peer_uid, owner_uid)) = access
                && let Err(error) = authorize_socket(&domain, &resolved, peer_uid, owner_uid)
            {
                return ServerFrame::Reply {
                    id: reply_id,
                    envelope: AppletEnvelope::Error(error),
                };
            }
            let envelope = backend.call(&domain, &resolved, &args);
            ServerFrame::Reply {
                id: reply_id,
                envelope,
            }
        }
    }
}

fn reply_id_for(id: &str) -> String {
    if valid_id(id) {
        id.to_string()
    } else {
        UNCORRELATED_ID.to_string()
    }
}

fn frame_error_envelope(error: AppletFrameError) -> AppletEnvelope {
    match error {
        AppletFrameError::VersionMismatch(proto) => AppletEnvelope::error(
            AppletErrorKind::CallFailed,
            format!(
                "socket proto {proto} is not supported by this backend (speaks {APPLETS_SOCKET_PROTO})"
            ),
        ),
        other => AppletEnvelope::error(AppletErrorKind::BadArg, other.to_string()),
    }
}

/// Read the kernel peer credentials for one connected stream. None when the
/// kernel cannot report them; callers treat that as non-owner.
pub fn peer_credentials(stream: &UnixStream) -> Option<PeerCredentials> {
    linux_peer_cred::read(stream)
}

#[allow(unsafe_code)]
mod linux_peer_cred {
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    use super::PeerCredentials;

    #[repr(C)]
    struct UCred {
        pid: i32,
        uid: u32,
        gid: u32,
    }

    // SAFETY: libc exports getsockopt with the standard POSIX signature and
    // the option buffer is sized and aligned by the caller.
    unsafe extern "C" {
        fn getsockopt(
            fd: i32,
            level: i32,
            optname: i32,
            optval: *mut core::ffi::c_void,
            optlen: *mut u32,
        ) -> i32;
    }

    const SOL_SOCKET: i32 = 1;
    const SO_PEERCRED: i32 = 17;

    pub fn read(stream: &UnixStream) -> Option<PeerCredentials> {
        let mut cred = UCred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = std::mem::size_of::<UCred>() as u32;
        // The standard library keeps peer_cred unstable; SO_PEERCRED is the
        // kernel interface for the same credentials.
        // SAFETY: the stream owns a live fd, cred is a valid writable
        // UCred, and len holds its size for the kernel to fill.
        let result = unsafe {
            getsockopt(
                stream.as_raw_fd(),
                SOL_SOCKET,
                SO_PEERCRED,
                (&mut cred as *mut UCred).cast(),
                &mut len,
            )
        };
        if result != 0 {
            return None;
        }
        Some(PeerCredentials {
            pid: cred.pid,
            uid: cred.uid,
            gid: cred.gid,
        })
    }
}

/// Bound applets socket with its path, owner and inherited group.
#[derive(Debug)]
pub struct AppletsListener {
    listener: UnixListener,
    path: PathBuf,
    owner_uid: u32,
    group_id: u32,
    device: u64,
    inode: u64,
}

impl AppletsListener {
    /// Bind the socket at `path`. A stale socket is replaced; any other file
    /// or a symlink at the path is refused untouched.
    pub fn bind(path: impl AsRef<Path>) -> Result<Self, SocketError> {
        let path = path.as_ref().to_path_buf();
        clear_stale_socket(&path)?;
        let listener = UnixListener::bind(&path)?;
        let setup = (|| -> Result<(u32, u32, u64, u64), SocketError> {
            fs::set_permissions(&path, fs::Permissions::from_mode(SOCKET_MODE))?;
            let metadata = fs::symlink_metadata(&path)?;
            Ok((
                metadata.uid(),
                metadata.gid(),
                metadata.dev(),
                metadata.ino(),
            ))
        })();
        let (owner_uid, group_id, device, inode) = match setup {
            Ok(ids) => ids,
            Err(error) => {
                let _ = fs::remove_file(&path);
                return Err(error);
            }
        };
        Ok(Self {
            listener,
            path,
            owner_uid,
            group_id,
            device,
            inode,
        })
    }

    /// Bind the socket path resolved by `Paths`.
    pub fn bind_for_paths(paths: &Paths) -> Result<Self, SocketError> {
        Self::bind(paths.applets_socket_path())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn owner_uid(&self) -> u32 {
        self.owner_uid
    }

    /// Group inherited from the socket directory.
    pub fn group_id(&self) -> u32 {
        self.group_id
    }

    /// Accept one connection and read its peer credentials.
    pub fn accept(&self) -> Result<(UnixStream, Option<PeerCredentials>), SocketError> {
        let (stream, _) = self.listener.accept()?;
        let peer = peer_credentials(&stream);
        Ok((stream, peer))
    }

    /// Accept one connection, serve its frames and return the reply count.
    pub fn accept_and_serve(
        &self,
        backend: &mut Backend,
        user: &str,
    ) -> Result<usize, SocketError> {
        let (stream, peer) = self.accept()?;
        let peer_uid = peer.map(|credentials| credentials.uid);
        serve_connection(backend, &stream, peer_uid, self.owner_uid, user)
    }
}

impl Drop for AppletsListener {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path)
            && metadata.file_type().is_socket()
            && metadata.dev() == self.device
            && metadata.ino() == self.inode
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Wake callback shared with a host loop polling for queued socket requests.
pub type SocketWake = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

/// One decoded client request waiting for the owning backend thread.
pub struct SocketRequest {
    pub frame: ClientFrame,
    pub peer_uid: Option<u32>,
    pub reply: mpsc::Sender<ServerFrame>,
}

/// Thread that accepts applets socket connections and forwards each decoded
/// request to the owning backend thread. Hello frames answer on the socket
/// thread so peer checks stay on the request path.
pub struct AppletsServer {
    requests: mpsc::Receiver<SocketRequest>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    path: PathBuf,
    owner_uid: u32,
}

impl AppletsServer {
    /// Start accepting on `listener`. The listener is moved to the thread and
    /// removes its socket path when the server drops.
    pub fn spawn(listener: AppletsListener, user: String, wake: SocketWake) -> Self {
        let path = listener.path.clone();
        let owner_uid = listener.owner_uid;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let (requests_tx, requests) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("applets-socket".to_string())
            .spawn(move || {
                let _ = listener.set_nonblocking(true);
                while !stop_thread.load(Ordering::SeqCst) {
                    match listener.listener.accept() {
                        Ok((stream, _)) => {
                            let peer = peer_credentials(&stream);
                            serve_socket_connection(
                                &stream,
                                peer.map(|credentials| credentials.uid),
                                &user,
                                &requests_tx,
                                &wake,
                                &stop_thread,
                            );
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => thread::sleep(Duration::from_millis(20)),
                    }
                }
            })
            .ok();
        Self {
            requests,
            stop,
            handle,
            path,
            owner_uid,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn owner_uid(&self) -> u32 {
        self.owner_uid
    }

    /// Take every queued request without blocking the host loop.
    pub fn drain(&self) -> Vec<SocketRequest> {
        let mut queued = Vec::new();
        while let Ok(request) = self.requests.try_recv() {
            queued.push(request);
        }
        queued
    }
}

impl Drop for AppletsServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl AppletsListener {
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.listener.set_nonblocking(nonblocking)
    }
}

fn serve_socket_connection(
    stream: &UnixStream,
    peer_uid: Option<u32>,
    user: &str,
    requests: &mpsc::Sender<SocketRequest>,
    wake: &SocketWake,
    stop: &AtomicBool,
) {
    if stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .is_err()
        || stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .is_err()
    {
        return;
    }
    let Ok(mut reader) = stream.try_clone() else {
        return;
    };
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    while !stop.load(Ordering::SeqCst) {
        match read_frame::<_, ClientFrame>(&mut reader, MAX_APPLETS_FRAME_BYTES) {
            Ok(ClientFrame::Hello { id, proto }) => {
                let reply = match validate_hello(&id, proto) {
                    Ok(()) => ServerFrame::Hello {
                        id,
                        proto: APPLETS_SOCKET_PROTO,
                        pid: std::process::id(),
                        user: user.to_string(),
                        build: None,
                    },
                    Err(error) => ServerFrame::Reply {
                        id: reply_id_for(&id),
                        envelope: frame_error_envelope(error),
                    },
                };
                if write_frame(&mut writer, &reply, MAX_APPLETS_FRAME_BYTES).is_err() {
                    return;
                }
            }
            Ok(frame) => {
                let (reply_tx, reply_rx) = mpsc::channel();
                if requests
                    .send(SocketRequest {
                        frame,
                        peer_uid,
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    return;
                }
                if let Some(notify) = wake.lock().ok().and_then(|slot| slot.clone()) {
                    notify();
                }
                let reply = match reply_rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(reply) => reply,
                    Err(_) => ServerFrame::Reply {
                        id: UNCORRELATED_ID.to_string(),
                        envelope: AppletEnvelope::error(
                            AppletErrorKind::CallFailed,
                            "applets backend did not answer",
                        ),
                    },
                };
                if write_frame(&mut writer, &reply, MAX_APPLETS_FRAME_BYTES).is_err() {
                    return;
                }
            }
            Err(FrameError::Closed) => return,
            Err(
                error @ (FrameError::InvalidJson(_)
                | FrameError::TooLarge { .. }
                | FrameError::EmptyFrame
                | FrameError::Truncated),
            ) => {
                let reply = ServerFrame::Reply {
                    id: UNCORRELATED_ID.to_string(),
                    envelope: AppletEnvelope::error(AppletErrorKind::BadArg, error.to_string()),
                };
                let _ = write_frame(&mut writer, &reply, MAX_APPLETS_FRAME_BYTES);
                return;
            }
            Err(_) => return,
        }
    }
}

fn clear_stale_socket(path: &Path) -> Result<(), SocketError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_socket() {
                fs::remove_file(path)?;
                Ok(())
            } else {
                Err(SocketError::NotSocket(path.to_path_buf()))
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(SocketError::Io(error)),
    }
}

/// Serve typed applets frames on one connected stream until the peer closes.
/// Malformed frames get one uncorrelated `bad-arg` reply and end the stream.
pub fn serve_connection(
    backend: &mut Backend,
    stream: &UnixStream,
    peer_uid: Option<u32>,
    owner_uid: u32,
    user: &str,
) -> Result<usize, SocketError> {
    stream.set_read_timeout(Some(SOCKET_IDLE_TIMEOUT))?;
    stream.set_write_timeout(Some(SOCKET_WRITE_TIMEOUT))?;
    let mut reader = stream.try_clone()?;
    let mut writer = stream.try_clone()?;
    let mut handled = 0usize;
    loop {
        match read_frame::<_, ClientFrame>(&mut reader, MAX_APPLETS_FRAME_BYTES) {
            Ok(frame) => {
                let reply =
                    handle_frame_with_peer(backend, frame, user.to_string(), peer_uid, owner_uid);
                write_frame(&mut writer, &reply, MAX_APPLETS_FRAME_BYTES)?;
                handled += 1;
            }
            Err(FrameError::Closed) => return Ok(handled),
            Err(
                error @ (FrameError::InvalidJson(_)
                | FrameError::TooLarge { .. }
                | FrameError::EmptyFrame
                | FrameError::Truncated),
            ) => {
                let reply = ServerFrame::Reply {
                    id: UNCORRELATED_ID.to_string(),
                    envelope: AppletEnvelope::error(AppletErrorKind::BadArg, error.to_string()),
                };
                let _ = write_frame(&mut writer, &reply, MAX_APPLETS_FRAME_BYTES);
                return Ok(handled + 1);
            }
            Err(error) => return Err(SocketError::Frame(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use serde_json::{Value, json};

    use super::*;
    use crate::domains::{Domain, unknown};
    use tinshell_test_support::ShortTempDir;

    struct EchoDomain;

    impl Domain for EchoDomain {
        fn name(&self) -> &'static str {
            "echo"
        }

        fn members(&self) -> &'static [&'static str] {
            &["say", "store.get", "store.set"]
        }

        fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
            match member {
                "say" => Ok(json!({"args": args})),
                "store.get" => Ok(json!({"value": 1})),
                "store.set" => Ok(Value::Null),
                other => unknown("echo", other),
            }
        }
    }

    fn echo_backend() -> Backend {
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(EchoDomain));
        backend
    }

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
                assert!(matches!(envelope, AppletEnvelope::Ok(_)));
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
            ServerFrame::Reply { id, envelope } => {
                assert_eq!(id, UNCORRELATED_ID);
                assert!(matches!(envelope, AppletEnvelope::Error(_)));
            }
            other => panic!("expected reply, got {other:?}"),
        }
    }

    #[test]
    fn hello_version_mismatch_and_bad_tokens_answer_envelopes() {
        let mut backend = echo_backend();
        let version = handle_frame(
            &mut backend,
            ClientFrame::Hello {
                id: "9".into(),
                proto: 2,
            },
            "greeter".into(),
        );
        match version {
            ServerFrame::Reply { id, envelope } => {
                assert_eq!(id, "9");
                assert!(matches!(
                    envelope,
                    AppletEnvelope::Error(AppletError {
                        kind: AppletErrorKind::CallFailed,
                        ..
                    })
                ));
            }
            other => panic!("expected reply, got {other:?}"),
        }
        let bad_id = handle_frame(
            &mut backend,
            ClientFrame::Hello {
                id: "bad id".into(),
                proto: 1,
            },
            "greeter".into(),
        );
        match bad_id {
            ServerFrame::Reply { id, envelope } => {
                assert_eq!(id, UNCORRELATED_ID);
                assert!(matches!(
                    envelope,
                    AppletEnvelope::Error(AppletError {
                        kind: AppletErrorKind::BadArg,
                        ..
                    })
                ));
            }
            other => panic!("expected reply, got {other:?}"),
        }
        let bad_domain = handle_frame(
            &mut backend,
            ClientFrame::Request {
                id: "4".into(),
                domain: "bad domain".into(),
                member: "say".into(),
                args: Vec::new(),
            },
            "greeter".into(),
        );
        match bad_domain {
            ServerFrame::Reply { envelope, .. } => assert!(matches!(
                envelope,
                AppletEnvelope::Error(AppletError {
                    kind: AppletErrorKind::BadArg,
                    ..
                })
            )),
            other => panic!("expected reply, got {other:?}"),
        }
    }

    #[test]
    fn socket_policy_matches_owner_group_and_never_rules() {
        let owner = 1000;
        assert_eq!(socket_policy("fs", "readFile"), SocketPolicy::Never);
        assert_eq!(
            socket_policy("brightness", "setScreenBrightness"),
            SocketPolicy::Allowed
        );
        assert_eq!(socket_policy("volume", "setVolume"), SocketPolicy::Owner);
        assert_eq!(
            socket_policy("notifications", "toggleCentre"),
            SocketPolicy::Owner
        );
        assert_eq!(
            socket_policy("notifications", "setDnd"),
            SocketPolicy::Owner
        );
        assert_eq!(
            socket_policy("notifications", "isDndEnabled"),
            SocketPolicy::Allowed
        );
        assert_eq!(
            socket_policy("battery", "chargeThresholdStore.get"),
            SocketPolicy::Allowed
        );
        assert_eq!(
            socket_policy("battery", "chargeThresholdStore.set"),
            SocketPolicy::Owner
        );
        assert_eq!(
            socket_policy("battery", "chargeThresholdStore.dump"),
            SocketPolicy::Owner
        );
        assert_eq!(
            socket_policy("battery", "chargeThresholdStore.path"),
            SocketPolicy::Owner
        );
        assert!(authorize_socket("fs", "readFile", Some(owner), owner).is_err());
        assert!(authorize_socket("brightness", "setScreenBrightness", Some(2000), owner).is_ok());
        assert!(authorize_socket("volume", "setVolume", Some(2000), owner).is_err());
        assert!(authorize_socket("volume", "setVolume", Some(owner), owner).is_ok());
        assert!(authorize_socket("volume", "setVolume", None, owner).is_err());
        assert!(authorize_socket("battery", "chargeThresholdStore.get", Some(2000), owner).is_ok());
    }

    #[test]
    fn group_peer_allowlist_permits_explicit_reads_and_denies_other_members() {
        let owner = 1000;
        let peer = 2000;
        for allowed in [
            "mpris mprisState",
            "media-window findMediaWindow",
            "brightness brightnessState",
            "brightness setScreenBrightness",
            "notifications isDndEnabled",
            "battery batteryState",
            "battery chargeThresholdStore.get",
            "volume volumeState",
            "wifi wifiStatus",
            "power isInhibitActive",
            "keyboard showMode",
            "system systemUptime",
            "workspaces fetchWorkspaceState",
        ] {
            let (domain, member) = allowed.split_once(' ').unwrap();
            assert_eq!(
                socket_policy(domain, member),
                SocketPolicy::Allowed,
                "{allowed}"
            );
            assert!(authorize_socket(domain, member, Some(peer), owner).is_ok());
        }
        for denied in [
            "mpris playPause",
            "mpris next",
            "mpris previous",
            "volume setVolume",
            "volume setMuted",
            "wifi setWifiEnabled",
            "wifi connectWifi",
            "bluetooth setBluetoothEnabled",
            "power executePowerAction",
            "notifications setDnd",
            "workspaces jumpToWorkspace",
            "keyboard setShowMode",
            "keyboard nextLayout",
            "battery chargeThresholdStore.set",
            "cpu futureMutator",
        ] {
            let (domain, member) = denied.split_once(' ').unwrap();
            assert_eq!(
                socket_policy(domain, member),
                SocketPolicy::Owner,
                "{denied}"
            );
            assert!(authorize_socket(domain, member, Some(peer), owner).is_err());
            assert!(authorize_socket(domain, member, Some(owner), owner).is_ok());
        }
    }

    #[test]
    fn frame_handler_checks_policy_after_member_resolution() {
        let owner = 1000;
        let mut backend = Backend::empty();
        struct VolumeDomain;
        impl Domain for VolumeDomain {
            fn name(&self) -> &'static str {
                "volume"
            }
            fn members(&self) -> &'static [&'static str] {
                &["setVolume"]
            }
            fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
                unknown("volume", member)
            }
        }
        backend.register_domain(Box::new(VolumeDomain));
        let request = |member: &str| ClientFrame::Request {
            id: "3".into(),
            domain: "volume".into(),
            member: member.into(),
            args: Vec::new(),
        };
        let shorthand_denied = handle_frame_with_peer(
            &mut backend,
            request("set"),
            "greeter".into(),
            Some(2000),
            owner,
        );
        match shorthand_denied {
            ServerFrame::Reply { envelope, .. } => assert!(matches!(
                envelope,
                AppletEnvelope::Error(AppletError {
                    kind: AppletErrorKind::Denied,
                    ..
                })
            )),
            other => panic!("expected reply, got {other:?}"),
        }
        let owner_call = handle_frame_with_peer(
            &mut backend,
            request("setVolume"),
            "owner".into(),
            Some(owner),
            owner,
        );
        match owner_call {
            ServerFrame::Reply { envelope, .. } => assert!(matches!(
                envelope,
                AppletEnvelope::Error(AppletError {
                    kind: AppletErrorKind::UnknownPath,
                    ..
                })
            )),
            other => panic!("expected reply, got {other:?}"),
        }
        let fs_denied = handle_frame_with_peer(
            &mut Backend::new(),
            ClientFrame::Request {
                id: "5".into(),
                domain: "fs".into(),
                member: "readFile".into(),
                args: Vec::new(),
            },
            "owner".into(),
            Some(owner),
            owner,
        );
        match fs_denied {
            ServerFrame::Reply { envelope, .. } => assert!(matches!(
                envelope,
                AppletEnvelope::Error(AppletError {
                    kind: AppletErrorKind::Denied,
                    ..
                })
            )),
            other => panic!("expected reply, got {other:?}"),
        }
    }

    #[test]
    fn listener_sets_mode_and_inherits_directory_group() {
        let temp = ShortTempDir::new("mode");
        let _ = fs::set_permissions(&temp.path, fs::Permissions::from_mode(SOCKET_DIR_MODE));
        let path = temp.path.join("applets.sock");
        let listener = AppletsListener::bind(&path).unwrap();
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert_eq!(metadata.mode() & 0o777, SOCKET_MODE);
        let directory = fs::metadata(&temp.path).unwrap();
        assert_eq!(metadata.gid(), directory.gid());
        assert_eq!(listener.group_id(), metadata.gid());
        assert_eq!(listener.owner_uid(), metadata.uid());
        assert_eq!(listener.path(), path);
    }

    #[test]
    fn listener_replaces_stale_socket_and_preserves_non_sockets() {
        let temp = ShortTempDir::new("stale");
        let path = temp.path.join("applets.sock");
        let stale = UnixListener::bind(&path).unwrap();
        drop(stale);
        assert!(fs::symlink_metadata(&path).unwrap().file_type().is_socket());
        let listener = AppletsListener::bind(&path).unwrap();
        assert_eq!(listener.path(), path);

        let file_path = temp.path.join("plain");
        fs::write(&file_path, "keep").unwrap();
        let error = AppletsListener::bind(&file_path).unwrap_err();
        assert!(matches!(error, SocketError::NotSocket(_)));
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "keep");

        let target = temp.path.join("target");
        fs::write(&target, "target-data").unwrap();
        let link = temp.path.join("link.sock");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = AppletsListener::bind(&link).unwrap_err();
        assert!(matches!(error, SocketError::NotSocket(_)));
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "target-data");
    }

    #[test]
    fn listener_accepts_and_serves_frames_with_peer_credentials() {
        let temp = ShortTempDir::new("serve");
        let path = temp.path.join("applets.sock");
        let listener = AppletsListener::bind(&path).unwrap();
        let client_path = path.clone();
        let client = thread::spawn(move || {
            let stream = UnixStream::connect(&client_path).unwrap();
            let mut reader = stream.try_clone().unwrap();
            let mut writer = stream;
            write_frame(
                &mut writer,
                &ClientFrame::Hello {
                    id: "1".into(),
                    proto: APPLETS_SOCKET_PROTO,
                },
                MAX_APPLETS_FRAME_BYTES,
            )
            .unwrap();
            write_frame(
                &mut writer,
                &ClientFrame::Request {
                    id: "2".into(),
                    domain: "echo".into(),
                    member: "say".into(),
                    args: vec![json!({"text": "hi"})],
                },
                MAX_APPLETS_FRAME_BYTES,
            )
            .unwrap();
            let hello: ServerFrame = read_frame(&mut reader, MAX_APPLETS_FRAME_BYTES).unwrap();
            let reply: ServerFrame = read_frame(&mut reader, MAX_APPLETS_FRAME_BYTES).unwrap();
            (hello, reply)
        });
        let mut backend = echo_backend();
        let (stream, peer) = listener.accept().unwrap();
        let credentials = peer.expect("peer credentials");
        assert_eq!(credentials.uid, listener.owner_uid());
        assert_eq!(credentials.pid, std::process::id() as i32);
        let handled = serve_connection(
            &mut backend,
            &stream,
            Some(credentials.uid),
            listener.owner_uid(),
            "greeter",
        )
        .unwrap();
        drop(stream);
        let (hello, reply) = client.join().unwrap();
        assert_eq!(handled, 2);
        assert!(matches!(hello, ServerFrame::Hello { id, .. } if id == "1"));
        match reply {
            ServerFrame::Reply { id, envelope } => {
                assert_eq!(id, "2");
                assert_eq!(
                    envelope,
                    AppletEnvelope::ok(json!({"args": [{"text": "hi"}]}))
                );
            }
            other => panic!("expected reply, got {other:?}"),
        }
    }

    #[test]
    fn malformed_frame_answers_uncorrelated_bad_arg() {
        let (server, mut client) = UnixStream::pair().unwrap();
        let client_thread = thread::spawn(move || {
            let body = b"{bad}";
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
            bytes.extend_from_slice(body);
            use std::io::Write;
            client.write_all(&bytes).unwrap();
            let reply: ServerFrame = read_frame(&mut client, MAX_APPLETS_FRAME_BYTES).unwrap();
            reply
        });
        let mut backend = echo_backend();
        let handled = serve_connection(&mut backend, &server, Some(1000), 1000, "greeter").unwrap();
        let reply = client_thread.join().unwrap();
        assert_eq!(handled, 1);
        match reply {
            ServerFrame::Reply { id, envelope } => {
                assert_eq!(id, UNCORRELATED_ID);
                assert!(matches!(
                    envelope,
                    AppletEnvelope::Error(AppletError {
                        kind: AppletErrorKind::BadArg,
                        ..
                    })
                ));
            }
            other => panic!("expected reply, got {other:?}"),
        }
    }
}
