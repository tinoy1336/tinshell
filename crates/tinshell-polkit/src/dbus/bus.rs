//! System bus connection, authentication and agent method invocations.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use thiserror::Error;
use tinshell_services::dbus::{
    DbusError as SharedDbusError, DbusValue, HEADER_DESTINATION, HEADER_ERROR_NAME,
    HEADER_REPLY_SERIAL, HEADER_SENDER, Message, SYSTEM_BUS_SOCKET, TYPE_ERROR, TYPE_METHOD_CALL,
    TYPE_METHOD_RETURN,
};

/// Largest accepted message, matching the D-Bus protocol ceiling.
const MAX_MESSAGE_BYTES: usize = 128 * 1024 * 1024;
/// Authentication and handshake timeout.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Default bounded authority call timeout.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Bus connect, authentication and call errors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BusError {
    #[error("invalid bus address {0}")]
    Address(String),
    #[error("bus connect failed: {0}")]
    Connect(String),
    #[error("bus authentication failed: {0}")]
    Auth(String),
    #[error("bus io failed: {0}")]
    Io(String),
    #[error("bus call timed out after {0} ms")]
    Timeout(u64),
    #[error("bus connection closed")]
    Closed,
    #[error("bus method failed: {0}")]
    Call(String),
    #[error("wire error: {0}")]
    Wire(String),
}

impl From<SharedDbusError> for BusError {
    fn from(error: SharedDbusError) -> Self {
        match error {
            SharedDbusError::Remote(message) => BusError::Call(message),
            other => BusError::Wire(other.to_string()),
        }
    }
}

/// One outgoing method call.
#[derive(Debug, Clone)]
pub struct BusCall<'a> {
    pub destination: &'a str,
    pub path: &'a str,
    pub interface: &'a str,
    pub member: &'a str,
    pub signature: &'a str,
    pub body: Vec<DbusValue>,
}

/// Delivered method call on the agent connection.
pub struct IncomingCall {
    pub message: Message,
    pub invocation: MethodInvocation,
}

/// Reply handle for one incoming method call.
#[derive(Clone)]
pub struct MethodInvocation {
    shared: Arc<Shared>,
    sender: Option<String>,
    call_serial: u32,
    replied: Arc<AtomicBool>,
}

impl MethodInvocation {
    pub fn sender(&self) -> Option<&str> {
        self.sender.as_deref()
    }

    pub fn call_serial(&self) -> u32 {
        self.call_serial
    }

    /// Send an empty method return. Returns false if already answered.
    pub fn reply_ok(&self) -> bool {
        self.reply_return("", Vec::new())
    }

    /// Send a method return with a body. Returns false if already answered.
    pub fn reply_return(&self, signature: &str, body: Vec<DbusValue>) -> bool {
        if self.replied.swap(true, Ordering::SeqCst) {
            return false;
        }
        let serial = self.shared.alloc_serial();
        let message = match method_return_message(
            serial,
            self.sender.as_deref(),
            self.call_serial,
            signature,
            &body,
        ) {
            Ok(message) => message,
            Err(_) => return false,
        };
        self.shared.send(&message).is_ok()
    }

    /// Send a D-Bus error reply. Returns false if already answered.
    pub fn reply_error(&self, error_name: &str, error_message: &str) -> bool {
        if self.replied.swap(true, Ordering::SeqCst) {
            return false;
        }
        let serial = self.shared.alloc_serial();
        let message = match error_reply_message(
            serial,
            self.sender.as_deref(),
            self.call_serial,
            error_name,
            error_message,
        ) {
            Ok(message) => message,
            Err(_) => return false,
        };
        self.shared.send(&message).is_ok()
    }
}

fn method_return_message(
    serial: u32,
    destination: Option<&str>,
    reply_serial: u32,
    signature: &str,
    values: &[DbusValue],
) -> Result<Message, BusError> {
    let mut message = Message::method_return(serial, reply_serial, signature, values)?;
    if let Some(destination) = destination.filter(|value| !value.is_empty()) {
        message = message.set_header(
            HEADER_DESTINATION,
            DbusValue::String(destination.to_string()),
        );
    }
    Ok(message)
}

fn error_reply_message(
    serial: u32,
    destination: Option<&str>,
    reply_serial: u32,
    error_name: &str,
    error_message: &str,
) -> Result<Message, BusError> {
    let mut message = Message::error_message(serial, reply_serial, error_name, error_message)?;
    if let Some(destination) = destination.filter(|value| !value.is_empty()) {
        message = message.set_header(
            HEADER_DESTINATION,
            DbusValue::String(destination.to_string()),
        );
    }
    Ok(message)
}

struct Shared {
    writer: Mutex<UnixStream>,
    pending: Mutex<HashMap<u32, Sender<Message>>>,
    next_serial: AtomicU32,
    closed: AtomicBool,
}

impl Shared {
    fn alloc_serial(&self) -> u32 {
        loop {
            let serial = self.next_serial.fetch_add(1, Ordering::SeqCst);
            if serial != 0 {
                return serial;
            }
        }
    }

    fn send(&self, message: &Message) -> Result<(), BusError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(BusError::Closed);
        }
        validate_outgoing(message)?;
        let bytes = message.encode()?;
        let mut writer = self
            .writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.closed.load(Ordering::SeqCst) {
            return Err(BusError::Closed);
        }
        writer
            .write_all(&bytes)
            .and_then(|_| writer.flush())
            .map_err(|error| BusError::Io(error.to_string()))
    }

    fn call(&self, call: BusCall<'_>, timeout: Duration) -> Result<Message, BusError> {
        let serial = self.alloc_serial();
        let (reply_tx, reply_rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(serial, reply_tx);
        let message = Message::method_call(
            serial,
            call.destination,
            call.path,
            call.interface,
            call.member,
            call.signature,
            &call.body,
        )?;
        if let Err(error) = self.send(&message) {
            self.pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&serial);
            return Err(error);
        }
        match reply_rx.recv_timeout(timeout) {
            Ok(response) => {
                if response.msg_type == TYPE_ERROR {
                    let name = response
                        .header_string(HEADER_ERROR_NAME)
                        .unwrap_or("org.freedesktop.DBus.Error.Failed")
                        .to_string();
                    let text = response
                        .body_values()
                        .ok()
                        .and_then(|values| match values.first() {
                            Some(DbusValue::String(text)) => Some(text.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    Err(BusError::Call(format_call_error(&name, &text)))
                } else {
                    Ok(response)
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&serial);
                Err(BusError::Timeout(timeout.as_millis() as u64))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(BusError::Closed),
        }
    }
}

fn format_call_error(name: &str, message: &str) -> String {
    if message.is_empty() {
        name.to_string()
    } else {
        format!("{name}: {message}")
    }
}

/// Connection to one D-Bus daemon.
pub struct BusConnection {
    shared: Arc<Shared>,
    reader: Mutex<Option<JoinHandle<()>>>,
    unique_name: String,
}

impl std::fmt::Debug for BusConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BusConnection")
            .field("unique_name", &self.unique_name)
            .field("closed", &self.shared.closed.load(Ordering::SeqCst))
            .finish()
    }
}

impl BusConnection {
    /// Connect to the configured system bus and complete authentication and
    /// Hello negotiation.
    pub fn connect_system() -> Result<(Self, Receiver<IncomingCall>), BusError> {
        let address = system_bus_address();
        Self::connect_address(&address)
    }

    /// Connect to an explicit D-Bus address. Tests pass a private socket.
    pub fn connect_address(address: &str) -> Result<(Self, Receiver<IncomingCall>), BusError> {
        let path = parse_bus_address(address)?;
        let mut stream =
            UnixStream::connect(&path).map_err(|error| BusError::Connect(error.to_string()))?;
        authenticate_stream(&mut stream)?;
        stream
            .set_read_timeout(None)
            .map_err(|error| BusError::Io(error.to_string()))?;
        stream
            .set_write_timeout(Some(CALL_TIMEOUT))
            .map_err(|error| BusError::Io(error.to_string()))?;
        let writer = stream
            .try_clone()
            .map_err(|error| BusError::Io(error.to_string()))?;
        let shared = Arc::new(Shared {
            writer: Mutex::new(writer),
            pending: Mutex::new(HashMap::new()),
            next_serial: AtomicU32::new(1),
            closed: AtomicBool::new(false),
        });
        let (calls_tx, calls_rx) = mpsc::channel();
        let reader_shared = shared.clone();
        let reader = thread::Builder::new()
            .name("polkit-dbus-reader".to_string())
            .spawn(move || reader_loop(stream, reader_shared, calls_tx))
            .map_err(|error| BusError::Io(error.to_string()))?;
        let mut connection = BusConnection {
            shared,
            reader: Mutex::new(Some(reader)),
            unique_name: String::new(),
        };
        let hello = connection
            .call(
                BusCall {
                    destination: "org.freedesktop.DBus",
                    path: "/org/freedesktop/DBus",
                    interface: "org.freedesktop.DBus",
                    member: "Hello",
                    signature: "",
                    body: Vec::new(),
                },
                HANDSHAKE_TIMEOUT,
            )
            .inspect_err(|_| connection.shutdown())?;
        let unique_name = hello
            .body_values()
            .ok()
            .and_then(|values| match values.first() {
                Some(DbusValue::String(name)) => Some(name.clone()),
                _ => None,
            })
            .unwrap_or_default();
        if unique_name.is_empty() {
            connection.shutdown();
            return Err(BusError::Auth("Hello returned no unique name".to_string()));
        }
        connection.unique_name = unique_name;
        Ok((connection, calls_rx))
    }

    pub fn unique_name(&self) -> &str {
        &self.unique_name
    }

    /// Send one method call and wait for its reply.
    pub fn call(&self, call: BusCall<'_>, timeout: Duration) -> Result<Message, BusError> {
        self.shared.call(call, timeout)
    }

    /// Close the socket and join the reader thread.
    pub fn shutdown(&self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        {
            let writer = self
                .shared
                .writer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
        let pending = {
            let mut guard = self
                .shared
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *guard)
        };
        drop(pending);
        let handle = {
            let mut guard = self
                .reader
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.take()
        };
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}

impl Drop for BusConnection {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn reader_loop(mut stream: UnixStream, shared: Arc<Shared>, calls_tx: Sender<IncomingCall>) {
    while let Ok(message) = read_message_from(&mut stream) {
        match message.msg_type {
            TYPE_METHOD_CALL => {
                let invocation = MethodInvocation {
                    shared: shared.clone(),
                    sender: message.header_string(HEADER_SENDER).map(str::to_string),
                    call_serial: message.serial,
                    replied: Arc::new(AtomicBool::new(false)),
                };
                if calls_tx
                    .send(IncomingCall {
                        message,
                        invocation,
                    })
                    .is_err()
                {
                    break;
                }
            }
            TYPE_METHOD_RETURN | TYPE_ERROR => {
                let Some(reply_serial) = message.header_u32(HEADER_REPLY_SERIAL) else {
                    continue;
                };
                let pending = shared
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&reply_serial);
                if let Some(tx) = pending {
                    let _ = tx.send(message);
                }
            }
            _ => {}
        }
    }
    shared.closed.store(true, Ordering::SeqCst);
    let pending = {
        let mut guard = shared
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *guard)
    };
    drop(pending);
}

fn validate_outgoing(message: &Message) -> Result<(), BusError> {
    if message.serial == 0 {
        return Err(BusError::Wire("zero message serial".to_string()));
    }
    if matches!(message.msg_type, TYPE_METHOD_RETURN | TYPE_ERROR)
        && message.header_u32(HEADER_REPLY_SERIAL).is_none()
    {
        return Err(BusError::Wire("missing reply serial header".to_string()));
    }
    if message.msg_type == TYPE_ERROR && message.header_string(HEADER_ERROR_NAME).is_none() {
        return Err(BusError::Wire("missing error name header".to_string()));
    }
    if message.body_signature.is_empty() && !message.body.is_empty() {
        return Err(BusError::Wire("body without signature".to_string()));
    }
    if !message.body_signature.is_empty() {
        message.body_values()?;
    }
    Ok(())
}

fn invalid_wire(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn wire_u32(bytes: &[u8], offset: usize) -> io::Result<u32> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| invalid_wire("message truncated"))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| invalid_wire("message truncated"))?;
    let raw: [u8; 4] = slice
        .try_into()
        .map_err(|_| invalid_wire("message truncated"))?;
    Ok(u32::from_le_bytes(raw))
}

fn read_message_from<R: Read>(reader: &mut R) -> io::Result<Message> {
    let mut fixed = [0u8; 16];
    reader.read_exact(&mut fixed)?;
    if fixed[0] != b'l' {
        return Err(invalid_wire("only little-endian messages are supported"));
    }
    if fixed[3] != 1 {
        return Err(invalid_wire("unsupported D-Bus protocol version"));
    }
    let serial = wire_u32(&fixed, 8)?;
    if serial == 0 {
        return Err(invalid_wire("zero message serial"));
    }
    let body_len = wire_u32(&fixed, 4)? as usize;
    let fields_len = wire_u32(&fixed, 12)? as usize;
    let fields_end = 16usize
        .checked_add(fields_len)
        .ok_or_else(|| invalid_wire("header fields length overflow"))?;
    let header_end = fields_end
        .checked_add((8 - (fields_end % 8)) % 8)
        .ok_or_else(|| invalid_wire("message alignment overflow"))?;
    let total = header_end
        .checked_add(body_len)
        .ok_or_else(|| invalid_wire("message length overflow"))?;
    if total > MAX_MESSAGE_BYTES {
        return Err(invalid_wire("message exceeds size limit"));
    }
    let mut bytes = Vec::with_capacity(total);
    bytes.extend_from_slice(&fixed);
    let remaining = total
        .checked_sub(16)
        .ok_or_else(|| invalid_wire("message shorter than header"))?;
    if remaining > 0 {
        let mut rest = vec![0u8; remaining];
        reader.read_exact(&mut rest)?;
        bytes.extend_from_slice(&rest);
    }
    Message::decode(&bytes).map_err(|error| invalid_wire(&error.to_string()))
}

#[cfg(test)]
fn write_message_to<W: Write>(writer: &mut W, message: &Message) -> io::Result<()> {
    let bytes = message
        .encode()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    writer.write_all(&bytes)?;
    writer.flush()
}

/// System bus address from the environment, or the standard socket.
pub fn system_bus_address() -> String {
    system_bus_address_from(|key| std::env::var(key).ok())
}

fn system_bus_address_from<F: Fn(&str) -> Option<String>>(lookup: F) -> String {
    lookup("DBUS_SYSTEM_BUS_ADDRESS")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("unix:path={SYSTEM_BUS_SOCKET}"))
}

/// Extract the Unix socket path from a D-Bus address string.
pub fn parse_bus_address(address: &str) -> Result<PathBuf, BusError> {
    for entry in address.split(';') {
        let Some(rest) = entry.strip_prefix("unix:") else {
            continue;
        };
        for part in rest.split(',') {
            if let Some(path) = part.strip_prefix("path=") {
                if path.is_empty() {
                    continue;
                }
                return Ok(PathBuf::from(percent_decode(path)?));
            }
        }
    }
    Err(BusError::Address(address.to_string()))
}

fn percent_decode(value: &str) -> Result<String, BusError> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let Some(high) = bytes.get(index + 1).and_then(|byte| hex_value(*byte)) else {
                return Err(BusError::Address(value.to_string()));
            };
            let Some(low) = bytes.get(index + 2).and_then(|byte| hex_value(*byte)) else {
                return Err(BusError::Address(value.to_string()));
            };
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| BusError::Address(value.to_string()))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn authenticate_stream(stream: &mut UnixStream) -> Result<(), BusError> {
    stream
        .set_read_timeout(Some(HANDSHAKE_TIMEOUT))
        .map_err(|error| BusError::Io(error.to_string()))?;
    stream
        .set_write_timeout(Some(HANDSHAKE_TIMEOUT))
        .map_err(|error| BusError::Io(error.to_string()))?;
    let uid_hex = current_uid_hex().map_err(BusError::Auth)?;
    let auth = format!("\0AUTH EXTERNAL {uid_hex}\r\n");
    stream
        .write_all(auth.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(|error| BusError::Io(error.to_string()))?;
    let line = read_auth_line(stream)?;
    if !line.starts_with("OK ") && line != "OK" {
        return Err(BusError::Auth(line));
    }
    stream
        .write_all(b"BEGIN\r\n")
        .and_then(|_| stream.flush())
        .map_err(|error| BusError::Io(error.to_string()))?;
    Ok(())
}

fn read_auth_line(stream: &mut UnixStream) -> Result<String, BusError> {
    let mut bytes = Vec::new();
    let mut one = [0_u8; 1];
    loop {
        match stream.read(&mut one) {
            Ok(0) => return Err(BusError::Auth("connection closed".to_string())),
            Ok(_) => {
                bytes.push(one[0]);
                if bytes.len() > 1024 {
                    return Err(BusError::Auth("auth reply too long".to_string()));
                }
                if bytes.ends_with(b"\r\n") {
                    bytes.pop();
                    bytes.pop();
                    return Ok(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(BusError::Io(error.to_string())),
        }
    }
}

fn current_uid_hex() -> Result<String, String> {
    let status = std::fs::read_to_string("/proc/self/status")
        .map_err(|error| format!("cannot read uid: {error}"))?;
    uid_hex_from_status(&status).ok_or_else(|| "cannot parse uid".to_string())
}

/// Convert the real uid line of `/proc/self/status` to the hex identity used
/// by the D-Bus EXTERNAL mechanism.
pub fn uid_hex_from_status(status: &str) -> Option<String> {
    for line in status.lines() {
        let Some(rest) = line.strip_prefix("Uid:") else {
            continue;
        };
        let uid_text = rest.split_whitespace().next()?;
        let uid: u32 = uid_text.parse().ok()?;
        return Some(encode_hex(uid.to_string().as_bytes()));
    }
    None
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use tinshell_services::dbus::HEADER_MEMBER;
    use tinshell_test_support::ShortTempDir;

    #[test]
    fn bus_address_parsing_handles_paths_and_percent_escapes() {
        assert_eq!(
            parse_bus_address("unix:path=/run/dbus/system_bus_socket").unwrap(),
            PathBuf::from("/run/dbus/system_bus_socket")
        );
        assert_eq!(
            parse_bus_address("unix:path=/tmp/a%20b,guid=deadbeef").unwrap(),
            PathBuf::from("/tmp/a b")
        );
        assert_eq!(
            parse_bus_address("tcp:host=localhost,port=1;unix:path=/tmp/bus").unwrap(),
            PathBuf::from("/tmp/bus")
        );
        assert!(parse_bus_address("tcp:host=localhost").is_err());
        assert!(parse_bus_address("unix:abstract=/tmp/x").is_err());
        assert!(parse_bus_address("unix:path=/tmp/%zz").is_err());
        assert_eq!(
            system_bus_address_from(|key| (key == "DBUS_SYSTEM_BUS_ADDRESS")
                .then(|| "unix:path=/tmp/custom".to_string())),
            "unix:path=/tmp/custom"
        );
        assert_eq!(
            system_bus_address_from(|_| None),
            format!("unix:path={SYSTEM_BUS_SOCKET}")
        );
    }

    #[test]
    fn uid_hex_uses_real_uid_from_status_fixture() {
        let status = "Name:\tpolkit\nUid:\t1000\t1000\t1000\t1000\nGid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(uid_hex_from_status(status).as_deref(), Some("31303030"));
        let status = "Name:\tpolkit\nUid:\t0\t0\t0\t0\n";
        assert_eq!(uid_hex_from_status(status).as_deref(), Some("30"));
        assert_eq!(uid_hex_from_status("Gid:\t1\n"), None);
    }

    #[test]
    fn connection_handshakes_calls_and_replies_to_incoming_calls() {
        let sockets = ShortTempDir::new("bus-fake");
        let path = sockets.join("bus.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut auth = Vec::new();
            let mut byte = [0_u8; 1];
            while !auth.ends_with(b"\r\n") {
                stream.read_exact(&mut byte).unwrap();
                auth.push(byte[0]);
            }
            let auth_text = String::from_utf8_lossy(&auth).into_owned();
            assert!(auth_text.starts_with("\0AUTH EXTERNAL "));
            stream.write_all(b"OK 0123456789abcdef\r\n").unwrap();
            let mut begin = Vec::new();
            while !begin.ends_with(b"\r\n") {
                stream.read_exact(&mut byte).unwrap();
                begin.push(byte[0]);
            }
            assert_eq!(begin, b"BEGIN\r\n");

            let hello = read_message_from(&mut stream).unwrap();
            assert_eq!(hello.msg_type, TYPE_METHOD_CALL);
            assert_eq!(hello.header_string(HEADER_MEMBER), Some("Hello"));
            let hello_reply = method_return_message(
                hello.serial,
                hello.header_string(HEADER_SENDER),
                hello.serial,
                "s",
                &[DbusValue::String(":1.9".to_string())],
            )
            .unwrap();
            write_message_to(&mut stream, &hello_reply).unwrap();

            let call = read_message_from(&mut stream).unwrap();
            assert_eq!(
                call.header_string(HEADER_MEMBER),
                Some("RegisterAuthenticationAgent")
            );
            let call_reply =
                method_return_message(call.serial, None, call.serial, "", &[]).unwrap();
            write_message_to(&mut stream, &call_reply).unwrap();

            let incoming = Message::method_call(
                77,
                ":1.9",
                "/org/freedesktop/PolicyKit1/AuthenticationAgent",
                "org.freedesktop.PolicyKit1.AuthenticationAgent",
                "CancelAuthentication",
                "s",
                &[DbusValue::String("cookie-x".to_string())],
            )
            .unwrap();
            write_message_to(&mut stream, &incoming).unwrap();
            let reply = read_message_from(&mut stream).unwrap();
            assert_eq!(reply.msg_type, TYPE_METHOD_RETURN);
            assert_eq!(reply.header_u32(HEADER_REPLY_SERIAL), Some(77));
            assert_eq!(reply.header_string(HEADER_ERROR_NAME), None);
        });
        let (connection, incoming) =
            BusConnection::connect_address(&format!("unix:path={}", path.display())).unwrap();
        assert_eq!(connection.unique_name(), ":1.9");
        let reply = connection
            .call(
                BusCall {
                    destination: "org.freedesktop.PolicyKit1",
                    path: "/org/freedesktop/PolicyKit1/Authority",
                    interface: "org.freedesktop.PolicyKit1.Authority",
                    member: "RegisterAuthenticationAgent",
                    signature: "",
                    body: vec![],
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert_eq!(reply.msg_type, TYPE_METHOD_RETURN);

        let call = incoming.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            call.message.header_string(HEADER_MEMBER),
            Some("CancelAuthentication")
        );
        assert_eq!(
            call.message.body_values().unwrap()[0],
            DbusValue::String("cookie-x".to_string())
        );
        assert!(call.invocation.reply_ok());
        assert!(!call.invocation.reply_ok());
        server.join().unwrap();
        connection.shutdown();
    }

    #[test]
    fn method_error_replies_become_call_errors_and_closed_calls_fail() {
        let sockets = ShortTempDir::new("bus-error");
        let path = sockets.join("bus.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut byte = [0_u8; 1];
            let mut auth = Vec::new();
            while !auth.ends_with(b"\r\n") {
                stream.read_exact(&mut byte).unwrap();
                auth.push(byte[0]);
            }
            stream.write_all(b"OK 1\r\n").unwrap();
            let mut begin = Vec::new();
            while !begin.ends_with(b"\r\n") {
                stream.read_exact(&mut byte).unwrap();
                begin.push(byte[0]);
            }
            let hello = read_message_from(&mut stream).unwrap();
            let hello_reply = method_return_message(
                hello.serial,
                hello.header_string(HEADER_SENDER),
                hello.serial,
                "s",
                &[DbusValue::String(":1.4".to_string())],
            )
            .unwrap();
            write_message_to(&mut stream, &hello_reply).unwrap();
            let call = read_message_from(&mut stream).unwrap();
            let err = error_reply_message(
                call.serial,
                None,
                call.serial,
                "org.freedesktop.PolicyKit1.Error.NotAuthorized",
                "denied",
            )
            .unwrap();
            write_message_to(&mut stream, &err).unwrap();
            let _ = stream.read(&mut [0_u8; 1]);
        });
        let (connection, _incoming) =
            BusConnection::connect_address(&format!("unix:path={}", path.display())).unwrap();
        let error = connection
            .call(
                BusCall {
                    destination: "org.freedesktop.PolicyKit1",
                    path: "/org/freedesktop/PolicyKit1/Authority",
                    interface: "org.freedesktop.PolicyKit1.Authority",
                    member: "RegisterAuthenticationAgent",
                    signature: "",
                    body: vec![],
                },
                Duration::from_secs(2),
            )
            .unwrap_err();
        assert_eq!(
            error,
            BusError::Call("org.freedesktop.PolicyKit1.Error.NotAuthorized: denied".to_string())
        );
        connection.shutdown();
        server.join().unwrap();
    }

    fn bare_header(msg_type: u8, serial: u32, body_len: u32) -> Vec<u8> {
        let mut bytes = vec![0_u8; 16];
        bytes[0] = b'l';
        bytes[1] = msg_type;
        bytes[3] = 1;
        bytes[4..8].copy_from_slice(&body_len.to_le_bytes());
        bytes[8..12].copy_from_slice(&serial.to_le_bytes());
        bytes
    }

    #[test]
    fn framing_rejects_bad_version_serial_size_and_truncation() {
        let mut bad_endian = bare_header(TYPE_METHOD_RETURN, 1, 0);
        bad_endian[0] = b'B';
        assert!(read_message_from(&mut std::io::Cursor::new(bad_endian)).is_err());

        let mut bad_version = bare_header(TYPE_METHOD_RETURN, 1, 0);
        bad_version[3] = 9;
        assert!(read_message_from(&mut std::io::Cursor::new(bad_version)).is_err());

        let zero_serial = bare_header(TYPE_METHOD_RETURN, 0, 0);
        assert!(read_message_from(&mut std::io::Cursor::new(zero_serial)).is_err());

        let oversized = bare_header(TYPE_METHOD_RETURN, 1, MAX_MESSAGE_BYTES as u32 + 1);
        assert!(read_message_from(&mut std::io::Cursor::new(oversized)).is_err());

        let truncated = bare_header(TYPE_METHOD_RETURN, 1, 8);
        assert!(read_message_from(&mut std::io::Cursor::new(truncated)).is_err());
    }

    #[test]
    fn malformed_framing_corpus_rejects_lengths_and_truncation() {
        for cut in 0..16 {
            let header = bare_header(TYPE_METHOD_CALL, 1, 0);
            assert!(read_message_from(&mut std::io::Cursor::new(&header[..cut])).is_err());
        }

        let valid = Message::method_call(
            3,
            "org.example.Service",
            "/org/example/Object",
            "org.example.Interface",
            "Member",
            "s",
            &[DbusValue::String("x".into())],
        )
        .unwrap()
        .encode()
        .unwrap();
        for cut in 0..valid.len() {
            assert!(
                read_message_from(&mut std::io::Cursor::new(&valid[..cut])).is_err(),
                "prefix {cut} accepted"
            );
        }

        let mut fields_max = bare_header(TYPE_METHOD_CALL, 1, 0);
        fields_max[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_message_from(&mut std::io::Cursor::new(fields_max)).is_err());

        let mut both_max = bare_header(TYPE_METHOD_CALL, 1, u32::MAX);
        both_max[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_message_from(&mut std::io::Cursor::new(both_max)).is_err());

        let mut bad_fields = bare_header(TYPE_METHOD_CALL, 1, 0);
        bad_fields[12..16].copy_from_slice(&8u32.to_le_bytes());
        bad_fields.extend_from_slice(&[0u8; 8]);
        assert!(read_message_from(&mut std::io::Cursor::new(bad_fields)).is_err());

        assert!(wire_u32(&[], 0).is_err());
        assert!(wire_u32(&[0, 0, 0], 0).is_err());
        assert!(wire_u32(&[0, 0, 0, 0], 1).is_err());
    }

    #[test]
    fn outgoing_validation_rejects_missing_headers_and_body_signature() {
        let mut no_reply_serial = Message::new(TYPE_METHOD_RETURN, 1);
        no_reply_serial.body_signature = String::new();
        assert!(validate_outgoing(&no_reply_serial).is_err());

        let mut no_error_name = Message::new(TYPE_ERROR, 1);
        no_error_name = no_error_name.set_header(HEADER_REPLY_SERIAL, DbusValue::UInt32(1));
        assert!(validate_outgoing(&no_error_name).is_err());

        let mut no_signature = Message::new(TYPE_METHOD_CALL, 1);
        no_signature.body = vec![1, 2, 3];
        assert!(validate_outgoing(&no_signature).is_err());

        let zero_serial = Message::new(TYPE_METHOD_CALL, 0);
        assert!(validate_outgoing(&zero_serial).is_err());
    }
}
