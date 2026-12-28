//! FileChooser D-Bus transport built on the shared wire codec.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

pub use tinshell_services::dbus::DbusValue;
use tinshell_services::dbus::{
    BusAddress, DbusError as SharedDbusError, HEADER_DESTINATION, HEADER_ERROR_NAME,
    HEADER_INTERFACE, HEADER_MEMBER, HEADER_PATH, HEADER_REPLY_SERIAL, HEADER_SENDER, Message,
    TYPE_ERROR, TYPE_METHOD_CALL, TYPE_METHOD_RETURN,
};

use crate::request::{BackendError, PortalBackend};

/// D-Bus error names used by the backend.
pub const ERROR_UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
pub const ERROR_UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
pub const ERROR_UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
pub const ERROR_FAILED: &str = "org.freedesktop.DBus.Error.Failed";

/// Read helpers over the shared D-Bus value type.
pub trait DbusValueExt {
    fn as_str(&self) -> Option<&str>;
    fn as_bool(&self) -> Option<bool>;
    fn as_u32(&self) -> Option<u32>;
    fn as_array(&self) -> Option<&[DbusValue]>;
    fn as_bytes(&self) -> Option<Vec<u8>>;
    fn deep_unpack(&self) -> &DbusValue;
}

impl DbusValueExt for DbusValue {
    fn as_str(&self) -> Option<&str> {
        match self {
            DbusValue::String(value) => Some(value),
            DbusValue::ObjectPath(value) => Some(value),
            DbusValue::Variant(_, inner) => inner.as_str(),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            DbusValue::Bool(value) => Some(*value),
            DbusValue::Variant(_, inner) => inner.as_bool(),
            _ => None,
        }
    }

    fn as_u32(&self) -> Option<u32> {
        match self {
            DbusValue::UInt32(value) => Some(*value),
            DbusValue::Variant(_, inner) => inner.as_u32(),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[DbusValue]> {
        match self {
            DbusValue::Array(items) => Some(items),
            DbusValue::Variant(_, inner) => inner.as_array(),
            _ => None,
        }
    }

    fn as_bytes(&self) -> Option<Vec<u8>> {
        let items = self.as_array()?;
        let mut bytes = Vec::with_capacity(items.len());
        for item in items {
            match item {
                DbusValue::Byte(value) => bytes.push(*value),
                _ => return None,
            }
        }
        Some(bytes)
    }

    fn deep_unpack(&self) -> &DbusValue {
        let mut value = self;
        while let DbusValue::Variant(_, inner) = value {
            value = inner;
        }
        value
    }
}

/// Read an `a{sv}` dictionary into a map with each variant unwrapped.
pub fn dict_from_value(value: &DbusValue) -> Result<BTreeMap<String, DbusValue>, DbusError> {
    let mut map = BTreeMap::new();
    match value {
        DbusValue::Dict(entries) => {
            for (key, item) in entries {
                let Some(key) = key.as_str() else {
                    return Err(DbusError::Codec(
                        "dictionary key is not a string".to_string(),
                    ));
                };
                map.insert(key.to_string(), item.deep_unpack().clone());
            }
            Ok(map)
        }
        DbusValue::Variant(_, inner) => dict_from_value(inner),
        DbusValue::Array(items) => {
            for item in items {
                let DbusValue::Struct(pair) = item else {
                    return Err(DbusError::Codec(
                        "dictionary entry is not a struct".to_string(),
                    ));
                };
                if pair.len() != 2 {
                    return Err(DbusError::Codec("dictionary entry width".to_string()));
                }
                let Some(key) = pair[0].as_str() else {
                    return Err(DbusError::Codec(
                        "dictionary key is not a string".to_string(),
                    ));
                };
                map.insert(key.to_string(), pair[1].deep_unpack().clone());
            }
            Ok(map)
        }
        _ => Err(DbusError::Codec("options is not a dictionary".to_string())),
    }
}

/// D-Bus transport, codec or backend error.
#[derive(Debug, thiserror::Error)]
pub enum DbusError {
    #[error(transparent)]
    Shared(#[from] SharedDbusError),
    #[error("d-bus codec: {0}")]
    Codec(String),
    #[error("d-bus protocol: {0}")]
    Protocol(String),
    #[error("d-bus name request failed: {0}")]
    Name(String),
    #[error(transparent)]
    Backend(#[from] BackendError),
}

impl From<io::Error> for DbusError {
    fn from(error: io::Error) -> Self {
        DbusError::Shared(SharedDbusError::Io(error.to_string()))
    }
}

fn parse_message(data: &[u8]) -> Result<Option<(Message, usize)>, DbusError> {
    if data.len() < 16 {
        return Ok(None);
    }
    if data[0] != b'l' {
        return Err(DbusError::Protocol(
            "only little-endian messages".to_string(),
        ));
    }
    let body_len = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let fields_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    let body_start = 16 + fields_len;
    let aligned_body_start = body_start.div_ceil(8) * 8;
    let total = aligned_body_start + body_len;
    if data.len() < total {
        return Ok(None);
    }
    let message = Message::decode(&data[..total])?;
    Ok(Some((message, total)))
}

/// Authenticated connection to a message bus.
pub struct DbusConnection {
    stream: UnixStream,
    buf: Vec<u8>,
    chunk: Vec<u8>,
    next_serial: u32,
    nonblocking: bool,
    pub unique_name: String,
}

impl DbusConnection {
    /// Connect, authenticate and send Hello.
    pub fn connect(address: &str) -> Result<Self, DbusError> {
        let stream = BusAddress::parse(address)?.connect()?;
        let mut conn = Self {
            stream,
            buf: Vec::new(),
            chunk: vec![0u8; 4096],
            next_serial: 1,
            nonblocking: false,
            unique_name: String::new(),
        };
        conn.authenticate()?;
        let hello = Message::method_call(
            1,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            "",
            &[],
        )?;
        conn.send_message(&hello)?;
        conn.next_serial = 2;
        let reply = conn.read_reply(1, Duration::from_secs(5))?;
        let body = reply.body_values()?;
        conn.unique_name = match body.first() {
            Some(DbusValue::String(name)) => name.clone(),
            _ => {
                return Err(DbusError::Protocol("Hello reply has no name".to_string()));
            }
        };
        Ok(conn)
    }

    fn authenticate(&mut self) -> Result<(), DbusError> {
        let uid = hex_encode(&current_uid());
        self.stream
            .write_all(format!("\0AUTH EXTERNAL {uid}\r\n").as_bytes())?;
        let line = self.read_auth_line()?;
        if !line.starts_with("OK ") {
            return Err(DbusError::Protocol(format!(
                "authentication rejected: {line}"
            )));
        }
        self.stream.write_all(b"BEGIN\r\n")?;
        Ok(())
    }

    fn read_auth_line(&mut self) -> Result<String, DbusError> {
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        for _ in 0..256 {
            let read = self.stream.read(&mut byte)?;
            if read == 0 {
                return Err(DbusError::Protocol("bus closed during auth".to_string()));
            }
            line.push(byte[0]);
            if line.ends_with(b"\r\n") {
                line.truncate(line.len() - 2);
                return Ok(String::from_utf8_lossy(&line).into_owned());
            }
        }
        Err(DbusError::Protocol("auth line too long".to_string()))
    }

    /// Clone the underlying socket for a readiness source.
    pub fn try_clone_stream(&self) -> io::Result<UnixStream> {
        self.stream.try_clone()
    }

    pub fn allocate_serial(&mut self) -> u32 {
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        serial
    }

    /// Send one encoded message.
    pub fn send_message(&mut self, message: &Message) -> Result<(), DbusError> {
        let bytes = message.encode()?;
        self.stream.write_all(&bytes)?;
        self.stream.flush()?;
        Ok(())
    }

    /// Send a method call and return its serial.
    pub fn send_method_call(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<u32, DbusError> {
        let serial = self.allocate_serial();
        let message = Message::method_call(
            serial,
            destination,
            path,
            interface,
            member,
            signature,
            values,
        )?;
        self.send_message(&message)?;
        Ok(serial)
    }

    pub fn send_method_return(
        &mut self,
        call: &Message,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), DbusError> {
        let serial = self.allocate_serial();
        let destination = call.header_string(HEADER_SENDER).unwrap_or("");
        let message = method_return_message(serial, call.serial, destination, signature, values)?;
        self.send_message(&message)
    }

    pub fn send_error(
        &mut self,
        call: &Message,
        error_name: &str,
        message: &str,
    ) -> Result<(), DbusError> {
        let serial = self.allocate_serial();
        let destination = call.header_string(HEADER_SENDER).unwrap_or("");
        let reply = error_message(serial, call.serial, destination, error_name, message)?;
        self.send_message(&reply)
    }

    /// Request a well-known bus name and return the broker reply code.
    pub fn request_name(&mut self, name: &str) -> Result<u32, DbusError> {
        let values = [DbusValue::String(name.to_string()), DbusValue::UInt32(0)];
        let serial = self.send_method_call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            "su",
            &values,
        )?;
        let reply = self.read_reply(serial, Duration::from_secs(5))?;
        let body = reply.body_values()?;
        match body.first() {
            Some(DbusValue::UInt32(code)) => Ok(*code),
            _ => Err(DbusError::Name("RequestName reply has no code".to_string())),
        }
    }

    /// Read the next complete message, waiting up to `timeout`.
    pub fn read_message(
        &mut self,
        timeout: Option<Duration>,
    ) -> Result<Option<Message>, DbusError> {
        loop {
            if let Some((message, consumed)) = parse_message(&self.buf)? {
                self.buf.drain(..consumed);
                return Ok(Some(message));
            }
            let mut chunk = std::mem::take(&mut self.chunk);
            let read = match timeout {
                Some(wait) if wait.is_zero() => {
                    if !self.nonblocking {
                        self.stream.set_nonblocking(true)?;
                        self.nonblocking = true;
                    }
                    self.stream.read(&mut chunk)
                }
                other => {
                    if self.nonblocking {
                        self.stream.set_nonblocking(false)?;
                        self.nonblocking = false;
                    }
                    self.stream.set_read_timeout(other)?;
                    self.stream.read(&mut chunk)
                }
            };
            self.chunk = chunk;
            match read {
                Ok(0) => {
                    return Err(DbusError::Shared(SharedDbusError::Io(
                        "bus connection closed".to_string(),
                    )));
                }
                Ok(count) => self.buf.extend_from_slice(&self.chunk[..count]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn read_reply(&mut self, reply_to: u32, timeout: Duration) -> Result<Message, DbusError> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(DbusError::Protocol(
                    "timed out waiting for reply".to_string(),
                ));
            }
            let Some(message) = self.read_message(Some(remaining))? else {
                continue;
            };
            if message.msg_type == TYPE_METHOD_RETURN
                && message.header_u32(HEADER_REPLY_SERIAL) == Some(reply_to)
            {
                return Ok(message);
            }
            if message.msg_type == TYPE_ERROR
                && message.header_u32(HEADER_REPLY_SERIAL) == Some(reply_to)
            {
                let detail = message
                    .body_values()
                    .ok()
                    .and_then(|body| {
                        body.first()
                            .and_then(DbusValueExt::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                let name = message.header_string(HEADER_ERROR_NAME).unwrap_or("error");
                return Err(DbusError::Shared(SharedDbusError::Remote(format!(
                    "{name}: {detail}"
                ))));
            }
        }
    }
}

fn method_return_message(
    serial: u32,
    reply_serial: u32,
    destination: &str,
    signature: &str,
    values: &[DbusValue],
) -> Result<Message, DbusError> {
    let mut message = Message::method_return(serial, reply_serial, signature, values)?;
    if !destination.is_empty() {
        message = message.set_header(
            HEADER_DESTINATION,
            DbusValue::String(destination.to_string()),
        );
    }
    Ok(message)
}

fn error_message(
    serial: u32,
    reply_serial: u32,
    destination: &str,
    error_name: &str,
    text: &str,
) -> Result<Message, DbusError> {
    let mut message = Message::error_message(serial, reply_serial, error_name, text)?;
    if !destination.is_empty() {
        message = message.set_header(
            HEADER_DESTINATION,
            DbusValue::String(destination.to_string()),
        );
    }
    Ok(message)
}

fn current_uid() -> String {
    if let Ok(text) = std::fs::read_to_string("/proc/self/status") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("Uid:")
                && let Some(uid) = rest.split_whitespace().next()
            {
                return uid.to_string();
            }
        }
    }
    "0".to_string()
}

fn hex_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Introspection XML for the FileChooser object.
pub const FILE_CHOOSER_XML: &str = r#"<node>
  <interface name="org.freedesktop.impl.portal.FileChooser">
    <method name="OpenFile">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="SaveFile">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="SaveFiles">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
  </interface>
  <interface name="org.freedesktop.impl.portal.Request">
    <method name="Close"/>
  </interface>
</node>
"#;

fn portal_result_values(code: u32, uris: Option<&[String]>) -> Vec<DbusValue> {
    let mut entries = Vec::new();
    if let Some(list) = uris {
        let items = list
            .iter()
            .map(|uri| DbusValue::String(uri.clone()))
            .collect();
        entries.push((
            DbusValue::String("uris".to_string()),
            DbusValue::Variant("as".to_string(), Box::new(DbusValue::Array(items))),
        ));
    }
    vec![DbusValue::UInt32(code), DbusValue::Dict(entries)]
}

/// Encode a FileChooser reply body `(u response, a{sv} results)`.
pub fn encode_portal_results(code: u32, uris: Option<&[String]>) -> Result<Vec<u8>, DbusError> {
    let values = portal_result_values(code, uris);
    let message = Message::new(TYPE_METHOD_RETURN, 0).with_body("ua{sv}", &values)?;
    Ok(message.body)
}

/// Decoded FileChooser reply used by tests and clients.
pub fn decode_portal_reply(message: &Message) -> Result<(u32, Vec<String>), DbusError> {
    let body = message.body_values()?;
    let Some(code) = body.first().and_then(DbusValueExt::as_u32) else {
        return Err(DbusError::Codec("reply has no response code".to_string()));
    };
    let mut uris = Vec::new();
    if let Some(results) = body.get(1) {
        let map = dict_from_value(results)?;
        if let Some(value) = map.get("uris")
            && let Some(items) = value.as_array()
        {
            for item in items {
                if let Some(text) = item.as_str() {
                    uris.push(text.to_string());
                }
            }
        }
    }
    Ok((code, uris))
}

/// Session-bus backend server.
pub struct PortalDbus {
    conn: DbusConnection,
    pub bus_name: String,
}

impl PortalDbus {
    /// Connect to the bus at `address` and claim the portal backend name.
    pub fn connect(address: &str, backend: &PortalBackend) -> Result<Self, DbusError> {
        let mut conn = DbusConnection::connect(address)?;
        let bus_name = backend.names().portal_backend_bus.clone();
        let code = conn.request_name(&bus_name)?;
        if !matches!(code, 1 | 4) {
            return Err(DbusError::Name(format!(
                "RequestName {bus_name} returned {code}"
            )));
        }
        Ok(Self { conn, bus_name })
    }

    /// Access the connection for clients in tests.
    pub fn connection_mut(&mut self) -> &mut DbusConnection {
        &mut self.conn
    }

    /// Clone the underlying socket for a readiness source.
    pub fn try_clone_stream(&self) -> io::Result<UnixStream> {
        self.conn.try_clone_stream()
    }

    /// Send every queued request reply on the bus.
    pub fn flush(&mut self, backend: &mut PortalBackend) -> Result<(), DbusError> {
        for reply in backend.take_replies() {
            let values = portal_result_values(reply.code, reply.uris.as_deref());
            let serial = self.conn.allocate_serial();
            let message = method_return_message(
                serial,
                reply.reply_serial,
                &reply.destination,
                "ua{sv}",
                &values,
            )?;
            self.conn.send_message(&message)?;
        }
        Ok(())
    }

    /// Handle at most one incoming message. Returns false when none arrived.
    pub fn poll_once(
        &mut self,
        backend: &mut PortalBackend,
        timeout: Option<Duration>,
    ) -> Result<bool, DbusError> {
        let Some(message) = self.conn.read_message(timeout)? else {
            self.flush(backend)?;
            return Ok(false);
        };
        if message.msg_type != TYPE_METHOD_CALL {
            self.flush(backend)?;
            return Ok(true);
        }
        self.dispatch(backend, &message)?;
        self.flush(backend)?;
        Ok(true)
    }

    fn dispatch(
        &mut self,
        backend: &mut PortalBackend,
        message: &Message,
    ) -> Result<(), DbusError> {
        let member = message.header_string(HEADER_MEMBER).unwrap_or("");
        let interface = message.header_string(HEADER_INTERFACE).unwrap_or("");
        let path = message.header_string(HEADER_PATH).unwrap_or("");
        if interface == "org.freedesktop.DBus.Introspectable" && member == "Introspect" {
            let values = [DbusValue::String(FILE_CHOOSER_XML.to_string())];
            self.conn.send_method_return(message, "s", &values)?;
            return Ok(());
        }
        if interface == "org.freedesktop.DBus.Peer" && member == "Ping" {
            self.conn.send_method_return(message, "", &[])?;
            return Ok(());
        }
        if member == "Close" {
            let _ = backend.close_handle(path);
            self.conn.send_method_return(message, "", &[])?;
            return Ok(());
        }
        if path == backend.names().portal_object_path
            && matches!(member, "OpenFile" | "SaveFile" | "SaveFiles")
        {
            let body = message.body_values()?;
            if body.len() != 5 {
                self.conn
                    .send_error(message, ERROR_FAILED, "invalid argument count")?;
                return Ok(());
            }
            let handle = body[0].as_str().unwrap_or("").to_string();
            let app_id = body[1].as_str().unwrap_or("").to_string();
            let parent = body[2].as_str().unwrap_or("").to_string();
            let title = body[3].as_str().unwrap_or("").to_string();
            let options = dict_from_value(&body[4])?;
            let mode = match member {
                "OpenFile" => crate::chooser::ChooserMode::OpenFile,
                "SaveFile" => crate::chooser::ChooserMode::SaveFile,
                _ => crate::chooser::ChooserMode::SaveFiles,
            };
            let sender = message
                .header_string(HEADER_SENDER)
                .unwrap_or("")
                .to_string();
            backend
                .start_request(
                    mode,
                    handle,
                    app_id,
                    crate::request::RequestWindow {
                        parent_window: parent,

                        title,
                    },
                    &options,
                    crate::request::ReplyTarget {
                        destination: sender,
                        reply_serial: message.serial,
                    },
                )
                .map_err(DbusError::Backend)?;
            return Ok(());
        }
        self.conn.send_error(
            message,
            ERROR_UNKNOWN_METHOD,
            &format!("Unknown method {member}"),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::PortalBackend;
    use crate::test_support::ShortTempDir;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_services::ServiceNames;

    struct BusGuard {
        child: Child,
        dir: ShortTempDir,
        address: String,
    }

    impl BusGuard {
        fn start(name: &str) -> Self {
            let dir = ShortTempDir::new(name);
            let sock = dir.join("bus.sock");
            let address = format!("unix:path={}", sock.display());
            let stderr_path = dir.join("dbus.stderr");
            let stderr = std::fs::File::create(&stderr_path).unwrap();
            let mut child = Command::new("dbus-daemon")
                .args([
                    "--session",
                    "--nofork",
                    "--print-address=1",
                    "--nopidfile",
                    &format!("--address={address}"),
                ])
                .env_remove("DBUS_SESSION_BUS_ADDRESS")
                .stdout(Stdio::piped())
                .stderr(Stdio::from(stderr))
                .spawn()
                .expect("private dbus-daemon starts");
            let stdout = child.stdout.take().unwrap();
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let _ = sender.send(line.trim().to_string());
            });
            let printed = receiver
                .recv_timeout(Duration::from_secs(15))
                .unwrap_or_default();
            if !printed.starts_with("unix:path=") {
                let _ = child.kill();
                let _ = child.wait();
                let detail = std::fs::read_to_string(&stderr_path).unwrap_or_default();
                drop(dir);
                panic!(
                    "private dbus-daemon did not report an address (stderr: {})",
                    detail.trim()
                );
            }
            Self {
                child,
                dir,
                address: printed,
            }
        }
    }

    impl Drop for BusGuard {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn backend_for(dir: &std::path::Path) -> PortalBackend {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let paths = Paths::resolve(
            &MapEnv::new()
                .with("HOME", home.to_string_lossy())
                .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
                .with("TINSHELL_DEV", "1")
                .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
                .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
                .with(
                    "TINSHELL_GREETER_DIR",
                    dir.join("greeter").to_string_lossy(),
                )
                .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
                .with(
                    "TINSHELL_CRASH_LOG",
                    dir.join("crash.log").to_string_lossy(),
                ),
        )
        .unwrap();
        PortalBackend::new(ServiceNames::development("portal"), paths)
    }

    fn open_file_values(handle: &str, folder: &str, title: &str) -> Vec<DbusValue> {
        let folder_bytes = DbusValue::Array(
            folder
                .bytes()
                .chain(std::iter::once(0))
                .map(DbusValue::Byte)
                .collect(),
        );
        let options = DbusValue::Dict(vec![(
            DbusValue::String("current_folder".to_string()),
            DbusValue::Variant("ay".to_string(), Box::new(folder_bytes)),
        )]);
        vec![
            DbusValue::ObjectPath(handle.to_string()),
            DbusValue::String("app".to_string()),
            DbusValue::String(String::new()),
            DbusValue::String(title.to_string()),
            options,
        ]
    }

    fn collect_replies(
        conn: &mut DbusConnection,
        serials: &[u32],
        timeout: Duration,
    ) -> Vec<Message> {
        let deadline = Instant::now() + timeout;
        let mut out = Vec::new();
        while out.len() < serials.len() && Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let slice = remaining.min(Duration::from_millis(50));
            if let Some(message) = conn.read_message(Some(slice)).unwrap()
                && let Some(reply) = message.header_u32(HEADER_REPLY_SERIAL)
                && serials.contains(&reply)
            {
                out.push(message);
            }
        }
        out
    }

    #[test]
    fn zero_timeout_poll_keeps_nonblocking_mode_between_reads() {
        let (left, _right) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut conn = DbusConnection {
            stream: left,
            buf: Vec::new(),
            chunk: vec![0u8; 4096],
            next_serial: 1,
            nonblocking: false,
            unique_name: String::new(),
        };
        assert_eq!(conn.read_message(Some(Duration::ZERO)).unwrap(), None);
        assert!(conn.nonblocking);
        assert_eq!(conn.read_message(Some(Duration::ZERO)).unwrap(), None);
        assert!(conn.nonblocking);
        assert_eq!(
            conn.read_message(Some(Duration::from_millis(1))).unwrap(),
            None
        );
        assert!(!conn.nonblocking);
    }

    #[test]
    fn private_bus_serves_open_close_accept_and_unknown_method() {
        let bus = BusGuard::start("flow");
        let dir = bus.dir.join("env");
        let mut backend = backend_for(&dir);
        let home = backend.paths().home.to_string_lossy().into_owned();
        std::fs::write(backend.paths().home.join("pick.txt"), b"x").unwrap();
        let bus_name = backend.names().portal_backend_bus.clone();
        let object_path = backend.names().portal_object_path.clone();
        let request_iface = backend.names().portal_request_interface.clone();
        let mut server = PortalDbus::connect(&bus.address, &backend).unwrap();
        assert_eq!(server.bus_name, bus_name);
        let mut client = DbusConnection::connect(&bus.address).unwrap();
        assert!(client.unique_name.starts_with(':'));

        let introspect = client
            .send_method_call(
                &bus_name,
                &object_path,
                "org.freedesktop.DBus.Introspectable",
                "Introspect",
                "",
                &[],
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut replies = Vec::new();
        while replies.is_empty() && Instant::now() < deadline {
            let _ = server
                .poll_once(&mut backend, Some(Duration::from_millis(50)))
                .unwrap();
            replies = collect_replies(&mut client, &[introspect], Duration::from_millis(60));
        }
        assert_eq!(replies.len(), 1);
        let xml = replies[0].body_values().unwrap();
        let xml = xml.first().and_then(DbusValueExt::as_str).unwrap_or("");
        assert!(xml.contains("org.freedesktop.impl.portal.FileChooser"));
        assert!(xml.contains("org.freedesktop.impl.portal.Request"));

        let handle = "/org/freedesktop/portal/desktop/request/1_2/token_a";
        let values = open_file_values(handle, &home, "Pick a file");
        let open_serial = client
            .send_method_call(
                &bus_name,
                &object_path,
                "org.freedesktop.impl.portal.FileChooser",
                "OpenFile",
                "osssa{sv}",
                &values,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while backend.active_handles().is_empty() && Instant::now() < deadline {
            let _ = server
                .poll_once(&mut backend, Some(Duration::from_millis(50)))
                .unwrap();
        }
        assert_eq!(backend.active_handles(), vec![handle.to_string()]);
        assert!(
            collect_replies(&mut client, &[open_serial], Duration::from_millis(120)).is_empty()
        );

        let close_serial = client
            .send_method_call(&bus_name, handle, &request_iface, "Close", "", &[])
            .unwrap();
        let mut closed = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while closed.len() < 2 && Instant::now() < deadline {
            let _ = server
                .poll_once(&mut backend, Some(Duration::from_millis(50)))
                .unwrap();
            for message in collect_replies(
                &mut client,
                &[close_serial, open_serial],
                Duration::from_millis(60),
            ) {
                closed.push(message);
            }
        }
        assert_eq!(closed.len(), 2);
        assert!(backend.active_handles().is_empty());
        let portal_reply = closed
            .iter()
            .find(|message| message.header_u32(HEADER_REPLY_SERIAL) == Some(open_serial))
            .unwrap();
        let (code, uris) = decode_portal_reply(portal_reply).unwrap();
        assert_eq!(code, 1);
        assert!(uris.is_empty());
        let close_reply = closed
            .iter()
            .find(|message| message.header_u32(HEADER_REPLY_SERIAL) == Some(close_serial))
            .unwrap();
        assert_eq!(close_reply.msg_type, TYPE_METHOD_RETURN);
        assert_eq!(close_reply.body_signature, "");

        let handle2 = "/org/freedesktop/portal/desktop/request/1_2/token_b";
        let values = open_file_values(handle2, &home, "Pick");
        let open2 = client
            .send_method_call(
                &bus_name,
                &object_path,
                "org.freedesktop.impl.portal.FileChooser",
                "OpenFile",
                "osssa{sv}",
                &values,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while backend.active_handles().is_empty() && Instant::now() < deadline {
            let _ = server
                .poll_once(&mut backend, Some(Duration::from_millis(50)))
                .unwrap();
        }
        {
            let window = backend.window_mut(handle2).unwrap();
            let index = window
                .visible_entries()
                .iter()
                .position(|entry| entry.name == "pick.txt")
                .unwrap();
            window.select_row(index, false, false);
        }
        backend.accept(handle2);
        server.flush(&mut backend).unwrap();
        let mut accepted = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while accepted.is_empty() && Instant::now() < deadline {
            accepted.extend(collect_replies(
                &mut client,
                &[open2],
                Duration::from_millis(60),
            ));
        }
        assert_eq!(accepted.len(), 1);
        let (code, uris) = decode_portal_reply(&accepted[0]).unwrap();
        assert_eq!(code, 0);
        assert_eq!(uris.len(), 1);
        assert!(uris[0].ends_with("/pick.txt"));

        let bogus = client
            .send_method_call(
                &bus_name,
                &object_path,
                "org.freedesktop.impl.portal.FileChooser",
                "Bogus",
                "",
                &[],
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut errors = Vec::new();
        while errors.is_empty() && Instant::now() < deadline {
            let _ = server
                .poll_once(&mut backend, Some(Duration::from_millis(50)))
                .unwrap();
            errors = collect_replies(&mut client, &[bogus], Duration::from_millis(60));
        }
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].msg_type, TYPE_ERROR);
        assert_eq!(
            errors[0].header_string(HEADER_ERROR_NAME),
            Some(ERROR_UNKNOWN_METHOD)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn message_codec_round_trips_header_and_body() {
        let body = encode_portal_results(0, Some(&["file:///tmp/a".to_string()])).unwrap();
        let mut message = Message::method_return(
            7,
            3,
            "ua{sv}",
            &portal_result_values(0, Some(&["file:///tmp/a".to_string()])),
        )
        .unwrap();
        assert_eq!(body, message.body);
        message = message.set_header(HEADER_DESTINATION, DbusValue::String(":1.42".to_string()));
        let bytes = message.encode().unwrap();
        let (message, consumed) = parse_message(&bytes).unwrap().unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(message.msg_type, TYPE_METHOD_RETURN);
        assert_eq!(message.serial, 7);
        assert_eq!(message.header_u32(HEADER_REPLY_SERIAL), Some(3));
        assert_eq!(message.body_signature, "ua{sv}");
        let (code, uris) = decode_portal_reply(&message).unwrap();
        assert_eq!(code, 0);
        assert_eq!(uris, vec!["file:///tmp/a".to_string()]);
        let empty = encode_portal_results(1, None).unwrap();
        let message =
            Message::method_return(8, 4, "ua{sv}", &portal_result_values(1, None)).unwrap();
        let bytes = message.encode().unwrap();
        assert_eq!(empty, message.body);
        let (message, _) = parse_message(&bytes).unwrap().unwrap();
        assert_eq!(decode_portal_reply(&message).unwrap(), (1, Vec::new()));
    }

    #[test]
    fn service_hooks_claim_name_and_poll_requests_on_deadlines() {
        let bus = BusGuard::start("hooks");
        let dir = bus.dir.join("env");
        let backend = backend_for(&dir);
        let bus_name = backend.names().portal_backend_bus.clone();
        let object_path = backend.names().portal_object_path.clone();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let paths = Paths::resolve(
            &MapEnv::new()
                .with("HOME", home.to_string_lossy())
                .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
                .with("TINSHELL_DEV", "1")
                .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
                .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
                .with(
                    "TINSHELL_GREETER_DIR",
                    dir.join("greeter").to_string_lossy(),
                )
                .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
                .with(
                    "TINSHELL_CRASH_LOG",
                    dir.join("crash.log").to_string_lossy(),
                ),
        )
        .unwrap();
        let env = tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("portal", "portal"),
            paths,
        };
        let app =
            crate::app::PortalApp::mount_with_bus_address(env, &[], Some(bus.address.clone()))
                .unwrap();
        let mut service = app.service().unwrap();
        assert!(service.state.dbus_connected());
        assert!(service.state.next_deadline_ms().is_none());
        let control = service.runtime.control();
        service.state.attach_wake(control);

        let address = bus.address.clone();
        let client = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let mut client = DbusConnection::connect(&address).unwrap();
            let introspect = client
                .send_method_call(
                    &bus_name,
                    &object_path,
                    "org.freedesktop.DBus.Introspectable",
                    "Introspect",
                    "",
                    &[],
                )
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut replies = Vec::new();
            while replies.is_empty() && Instant::now() < deadline {
                replies = collect_replies(&mut client, &[introspect], Duration::from_millis(20));
            }
            replies
        });
        let started = Instant::now();
        let _ = service.poll(Some(Duration::from_secs(2))).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "portal bus call did not wake the idle service: {:?}",
            started.elapsed()
        );
        let _ = service.poll(Some(Duration::ZERO)).unwrap();
        let replies = client.join().unwrap();
        assert_eq!(replies.len(), 1);
        let xml = replies[0].body_values().unwrap();
        let xml = xml.first().and_then(DbusValueExt::as_str).unwrap_or("");
        assert!(xml.contains("org.freedesktop.impl.portal.FileChooser"));
        assert!(service.state.next_deadline_ms().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn method_call_arguments_decode_variants() {
        let options = DbusValue::Dict(vec![
            (
                DbusValue::String("directory".to_string()),
                DbusValue::Variant("b".to_string(), Box::new(DbusValue::Bool(true))),
            ),
            (
                DbusValue::String("current_name".to_string()),
                DbusValue::Variant(
                    "s".to_string(),
                    Box::new(DbusValue::String("notes.txt".to_string())),
                ),
            ),
        ]);
        let message = Message::method_call(
            1,
            "org.freedesktop.impl.portal.desktop.tinshell-portal",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.impl.portal.FileChooser",
            "OpenFile",
            "osssa{sv}",
            &[
                DbusValue::ObjectPath("/org/freedesktop/portal/desktop/request/s/a".into()),
                DbusValue::String("app".into()),
                DbusValue::String("".into()),
                DbusValue::String("Pick".into()),
                options,
            ],
        )
        .unwrap();
        let bytes = message.encode().unwrap();
        let (message, _) = parse_message(&bytes).unwrap().unwrap();
        let values = message.body_values().unwrap();
        assert_eq!(values.len(), 5);
        let map = dict_from_value(&values[4]).unwrap();
        assert_eq!(
            map.get("directory").and_then(DbusValueExt::as_bool),
            Some(true)
        );
        assert_eq!(
            map.get("current_name").and_then(DbusValueExt::as_str),
            Some("notes.txt")
        );
    }
}
