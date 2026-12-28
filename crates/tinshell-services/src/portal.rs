//! XDG desktop portal FileChooser client.
//! Media and Annotate call FileChooser.OpenFile and SaveFile on the session bus;
//! the answer arrives later as a `org.freedesktop.portal.Request.Response` signal.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::dbus::{
    DbusError, DbusValue, HEADER_INTERFACE, HEADER_MEMBER, HEADER_PATH, HEADER_REPLY_SERIAL,
    Message, SessionBus, TYPE_ERROR, TYPE_SIGNAL,
};

/// Portal frontend bus name.
pub const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
/// Portal frontend object path.
pub const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
/// FileChooser interface on the portal frontend.
pub const CHOOSER_IFACE: &str = "org.freedesktop.portal.FileChooser";
/// Request interface carrying the Response signal.
pub const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
/// `OpenFile(s parent_window, s title, a{sv} options)` body signature.
pub const OPEN_FILE_SIGNATURE: &str = "ssa{sv}";

const CALL_TIMEOUT: Duration = Duration::from_secs(8);
const PICK_TIMEOUT: Duration = Duration::from_secs(600);
const READ_SLICE: Duration = Duration::from_millis(100);
static REQUEST_SEQ: AtomicU64 = AtomicU64::new(0);

/// One FileChooser filter rule: a filename glob or a MIME pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileFilterRule {
    Glob(String),
    Mime(String),
}

/// One named FileChooser filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFilter {
    pub name: String,
    pub rules: Vec<FileFilterRule>,
}

fn push_filters(entries: &mut Vec<(DbusValue, DbusValue)>, filters: &[FileFilter]) {
    if filters.is_empty() {
        return;
    }
    let filters = filters
        .iter()
        .map(|filter| {
            let rules = filter
                .rules
                .iter()
                .map(|rule| {
                    let (kind, pattern) = match rule {
                        FileFilterRule::Glob(pattern) => (0u32, pattern.clone()),
                        FileFilterRule::Mime(pattern) => (1u32, pattern.clone()),
                    };
                    DbusValue::Struct(vec![DbusValue::UInt32(kind), DbusValue::String(pattern)])
                })
                .collect();
            DbusValue::Struct(vec![
                DbusValue::String(filter.name.clone()),
                DbusValue::Array(rules),
            ])
        })
        .collect();
    entries.push((
        DbusValue::String("filters".to_string()),
        DbusValue::Variant("a(sa(us))".to_string(), Box::new(DbusValue::Array(filters))),
    ));
}

fn push_option_string(entries: &mut Vec<(DbusValue, DbusValue)>, key: &str, value: &str) {
    entries.push((
        DbusValue::String(key.to_string()),
        DbusValue::Variant(
            "s".to_string(),
            Box::new(DbusValue::String(value.to_string())),
        ),
    ));
}

/// One single-file `OpenFile` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFileRequest {
    pub parent_window: String,
    pub title: String,
    pub handle_token: String,
    pub multiple: bool,
    pub filters: Vec<FileFilter>,
}

impl OpenFileRequest {
    /// Build a single-file request with a generated handle token.
    pub fn new(
        parent_window: impl Into<String>,
        title: impl Into<String>,
        filters: Vec<FileFilter>,
    ) -> Self {
        Self {
            parent_window: parent_window.into(),
            title: title.into(),
            handle_token: next_handle_token(),
            multiple: false,
            filters,
        }
    }

    /// Options dictionary (`a{sv}`) sent with `OpenFile`.
    pub fn options(&self) -> DbusValue {
        let mut entries = Vec::new();
        push_option_string(&mut entries, "handle_token", &self.handle_token);
        entries.push((
            DbusValue::String("multiple".to_string()),
            DbusValue::Variant("b".to_string(), Box::new(DbusValue::Bool(self.multiple))),
        ));
        push_filters(&mut entries, &self.filters);
        DbusValue::Dict(entries)
    }

    /// Build the `OpenFile` method call for `serial`.
    pub fn message(&self, serial: u32) -> Result<Message, DbusError> {
        Message::method_call(
            serial,
            PORTAL_BUS,
            PORTAL_PATH,
            CHOOSER_IFACE,
            "OpenFile",
            OPEN_FILE_SIGNATURE,
            &[
                DbusValue::String(self.parent_window.clone()),
                DbusValue::String(self.title.clone()),
                self.options(),
            ],
        )
    }
}

/// One single-file `SaveFile` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFileRequest {
    pub parent_window: String,
    pub title: String,
    pub handle_token: String,
    pub current_name: String,
    pub current_folder: Option<String>,
    pub filters: Vec<FileFilter>,
}

impl SaveFileRequest {
    /// Build a save request with a suggested file name and generated token.
    pub fn new(
        parent_window: impl Into<String>,
        title: impl Into<String>,
        current_name: impl Into<String>,
        filters: Vec<FileFilter>,
    ) -> Self {
        Self {
            parent_window: parent_window.into(),
            title: title.into(),
            handle_token: next_handle_token(),
            current_name: current_name.into(),
            current_folder: None,
            filters,
        }
    }

    /// Start the chooser in `folder`.
    pub fn with_folder(mut self, folder: impl Into<String>) -> Self {
        self.current_folder = Some(folder.into());
        self
    }

    /// Options dictionary (`a{sv}`) sent with `SaveFile`.
    pub fn options(&self) -> DbusValue {
        let mut entries = Vec::new();
        push_option_string(&mut entries, "handle_token", &self.handle_token);
        push_option_string(&mut entries, "current_name", &self.current_name);
        if let Some(folder) = &self.current_folder {
            let bytes = folder
                .bytes()
                .chain(std::iter::once(0))
                .map(DbusValue::Byte)
                .collect();
            entries.push((
                DbusValue::String("current_folder".to_string()),
                DbusValue::Variant("ay".to_string(), Box::new(DbusValue::Array(bytes))),
            ));
        }
        push_filters(&mut entries, &self.filters);
        DbusValue::Dict(entries)
    }

    /// Build the `SaveFile` method call for `serial`.
    pub fn message(&self, serial: u32) -> Result<Message, DbusError> {
        Message::method_call(
            serial,
            PORTAL_BUS,
            PORTAL_PATH,
            CHOOSER_IFACE,
            "SaveFile",
            OPEN_FILE_SIGNATURE,
            &[
                DbusValue::String(self.parent_window.clone()),
                DbusValue::String(self.title.clone()),
                self.options(),
            ],
        )
    }
}

/// Outcome of one completed FileChooser request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChooserOutcome {
    Selected(String),
    Cancelled,
}

/// Portal client failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileChooserError {
    #[error("cancelled")]
    Cancelled,
    #[error("file prompt timed out")]
    TimedOut,
    #[error("no session bus for the file prompt: {0}")]
    Unavailable(String),
    #[error("file prompt failed: {0}")]
    Failed(String),
}

fn next_handle_token() -> String {
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros())
        .unwrap_or(0);
    let seq = REQUEST_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    format!("tinshell_media_{micros}_{seq}")
}

/// Predicted request object path for a sender unique name and token.
pub fn request_path(unique_name: &str, handle_token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("{PORTAL_PATH}/request/{sender}/{handle_token}")
}

/// Convert a local `file://` URI to a path.
pub fn uri_to_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let path = if let Some(after) = rest.strip_prefix("localhost/") {
        format!("/{after}")
    } else if rest.starts_with('/') {
        rest.to_string()
    } else {
        return None;
    };
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&path[index + 1..index + 3], 16)
        {
            out.push(value);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

fn unwrap_variant(value: &DbusValue) -> &DbusValue {
    match value {
        DbusValue::Variant(_, inner) => unwrap_variant(inner),
        other => other,
    }
}

/// Read the `uris` array from a Response results dictionary.
pub fn extract_uris(result: &DbusValue) -> Vec<String> {
    let DbusValue::Dict(entries) = unwrap_variant(result) else {
        return Vec::new();
    };
    for (key, value) in entries {
        let DbusValue::String(name) = key else {
            continue;
        };
        if name != "uris" {
            continue;
        }
        let DbusValue::Array(items) = unwrap_variant(value) else {
            return Vec::new();
        };
        return items
            .iter()
            .filter_map(|item| match unwrap_variant(item) {
                DbusValue::String(uri) => Some(uri.clone()),
                _ => None,
            })
            .collect();
    }
    Vec::new()
}

/// Decode one Response signal body `(u response, a{sv} results)`.
pub fn parse_response(values: &[DbusValue]) -> Result<FileChooserOutcome, FileChooserError> {
    let code = match values.first() {
        Some(DbusValue::UInt32(code)) => *code,
        _ => return Err(FileChooserError::Failed("response has no code".to_string())),
    };
    match code {
        0 => {
            let uris = values.get(1).map(extract_uris).unwrap_or_default();
            let Some(uri) = uris.first() else {
                return Err(FileChooserError::Failed(
                    "portal returned no file URIs".to_string(),
                ));
            };
            let Some(path) = uri_to_path(uri) else {
                return Err(FileChooserError::Failed(format!(
                    "portal returned a non-local URI: {uri}"
                )));
            };
            Ok(FileChooserOutcome::Selected(path))
        }
        1 => Ok(FileChooserOutcome::Cancelled),
        other => Err(FileChooserError::Failed(format!(
            "portal responded with code {other}"
        ))),
    }
}

fn extract_handle(message: &Message) -> Option<String> {
    let values = message.body_values().ok()?;
    match values.first()? {
        DbusValue::ObjectPath(path) | DbusValue::String(path) => Some(path.clone()),
        _ => None,
    }
}

fn wait_reply(
    bus: &mut SessionBus,
    serial: u32,
    timeout: Duration,
    cancel: &AtomicBool,
    cancel_close_path: Option<&str>,
) -> Result<Message, FileChooserError> {
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::Relaxed) {
            if let Some(path) = cancel_close_path {
                send_request_close(bus, path);
            }
            return Err(FileChooserError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(FileChooserError::TimedOut);
        }
        match bus.read_message() {
            Ok(Some(message)) => {
                if message.header_u32(HEADER_REPLY_SERIAL) != Some(serial) {
                    continue;
                }
                if message.msg_type == TYPE_ERROR {
                    return Err(FileChooserError::Failed(
                        "portal returned an error".to_string(),
                    ));
                }
                return Ok(message);
            }
            Ok(None) => continue,
            Err(error) => return Err(FileChooserError::Failed(error.to_string())),
        }
    }
}

fn call(
    bus: &mut SessionBus,
    target: (&str, &str, &str),
    member: &str,
    signature: &str,
    values: &[DbusValue],
    cancel: &AtomicBool,
) -> Result<Message, FileChooserError> {
    let (destination, path, interface) = target;
    let serial = bus.allocate_serial();
    let message = Message::method_call(
        serial,
        destination,
        path,
        interface,
        member,
        signature,
        values,
    )
    .map_err(|error| FileChooserError::Failed(error.to_string()))?;
    bus.write_message(&message)
        .map_err(|error| FileChooserError::Failed(error.to_string()))?;
    wait_reply(bus, serial, CALL_TIMEOUT, cancel, None)
}

fn add_match(
    bus: &mut SessionBus,
    path: &str,
    cancel: &AtomicBool,
) -> Result<(), FileChooserError> {
    let rule = format!(
        "type='signal',sender='{PORTAL_BUS}',interface='{REQUEST_IFACE}',member='Response',path='{path}'"
    );
    call(
        bus,
        (
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        ),
        "AddMatch",
        "s",
        &[DbusValue::String(rule)],
        cancel,
    )
    .map(|_| ())
}

fn send_request_close(bus: &mut SessionBus, path: &str) {
    let serial = bus.allocate_serial();
    let Ok(message) =
        Message::method_call(serial, PORTAL_BUS, path, REQUEST_IFACE, "Close", "", &[])
    else {
        return;
    };
    let _ = bus.write_message(&message);
}

fn wait_response(
    bus: &mut SessionBus,
    path: &str,
    cancel: &AtomicBool,
) -> Result<FileChooserOutcome, FileChooserError> {
    let deadline = Instant::now() + PICK_TIMEOUT;
    loop {
        if cancel.load(Ordering::Relaxed) {
            send_request_close(bus, path);
            return Err(FileChooserError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(FileChooserError::TimedOut);
        }
        let message = match bus.read_message() {
            Ok(Some(message)) => message,
            Ok(None) => continue,
            Err(error) => return Err(FileChooserError::Failed(error.to_string())),
        };
        if message.msg_type != TYPE_SIGNAL {
            continue;
        }
        if message.header_string(HEADER_INTERFACE) != Some(REQUEST_IFACE)
            || message.header_string(HEADER_MEMBER) != Some("Response")
            || message.header_string(HEADER_PATH) != Some(path)
        {
            continue;
        }
        let values = message
            .body_values()
            .map_err(|error| FileChooserError::Failed(error.to_string()))?;
        return parse_response(&values);
    }
}

/// XDG desktop portal FileChooser client.
#[derive(Debug, Clone, Default)]
pub struct PortalFileChooser {
    address: Option<String>,
}

impl PortalFileChooser {
    /// Use `DBUS_SESSION_BUS_ADDRESS`, or an explicit address for tests.
    pub fn new(address: Option<String>) -> Self {
        Self { address }
    }

    fn request_outcome(
        &self,
        handle_token: &str,
        build: impl FnOnce(u32) -> Result<Message, DbusError>,
        cancel: &AtomicBool,
    ) -> Result<FileChooserOutcome, FileChooserError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(FileChooserError::Cancelled);
        }
        let mut bus = match &self.address {
            Some(address) => SessionBus::connect_address(address),
            None => SessionBus::connect_session(),
        }
        .map_err(|error| FileChooserError::Unavailable(error.to_string()))?;
        bus.set_read_timeout(READ_SLICE);
        let predicted = request_path(bus.unique_name(), handle_token);
        add_match(&mut bus, &predicted, cancel)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(FileChooserError::Cancelled);
        }
        let serial = bus.allocate_serial();
        let message = build(serial).map_err(|error| FileChooserError::Failed(error.to_string()))?;
        bus.write_message(&message)
            .map_err(|error| FileChooserError::Failed(error.to_string()))?;
        let reply = wait_reply(&mut bus, serial, CALL_TIMEOUT, cancel, Some(&predicted))?;
        let handle = extract_handle(&reply).unwrap_or_default();
        let path = if !handle.is_empty() && handle != predicted {
            if let Err(error) = add_match(&mut bus, &handle, cancel) {
                send_request_close(&mut bus, &handle);
                return Err(error);
            }
            handle
        } else {
            predicted
        };
        wait_response(&mut bus, &path, cancel)
    }

    /// Open one FileChooser request and wait for the selected file.
    pub fn open_file(
        &self,
        request: &OpenFileRequest,
        cancel: &AtomicBool,
    ) -> Result<FileChooserOutcome, FileChooserError> {
        self.request_outcome(
            &request.handle_token,
            |serial| request.message(serial),
            cancel,
        )
    }

    /// Open one SaveFile request and wait for the chosen path.
    pub fn save_file(
        &self,
        request: &SaveFileRequest,
        cancel: &AtomicBool,
    ) -> Result<FileChooserOutcome, FileChooserError> {
        self.request_outcome(
            &request.handle_token,
            |serial| request.message(serial),
            cancel,
        )
    }
}

/// One portal FileChooser request run off the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChooserPromptRequest {
    Open(OpenFileRequest),
    Save(SaveFileRequest),
}

/// Result delivered when a prompt worker finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChooserPromptResult {
    Selected(String),
    Cancelled,
    Failed(FileChooserError),
}

/// Running prompt worker with its cancellation flag.
pub struct FileChooserPrompt {
    receiver: Receiver<FileChooserPromptResult>,
    cancel: Arc<AtomicBool>,
    title: String,
}

impl FileChooserPrompt {
    /// Non-blocking poll; `None` while the prompt is still open.
    pub fn poll(&self) -> Option<FileChooserPromptResult> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(FileChooserPromptResult::Failed(
                FileChooserError::Failed("file prompt stopped".to_string()),
            )),
        }
    }

    /// Ask the worker to abort its portal wait.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Focus/raise an already open portal chooser for this prompt instead of
    /// opening a duplicate window. Returns true when a matching chooser window
    /// was found and focused.
    pub fn focus_existing(&self) -> bool {
        focus_existing_file_chooser(&self.title, None)
    }

    /// Focus any open chooser belonging to the compositor class, regardless
    /// of the request title.
    pub fn focus_existing_in_class(&self, class: &str) -> bool {
        focus_existing_file_chooser(&self.title, Some(class))
    }
}

/// Focus and raise an existing portal chooser window matching `title` (and
/// optional compositor class), switching workspace when needed. Uses bounded
/// `hyprctl` calls and returns false when no matching window exists.
pub fn focus_existing_file_chooser(title: &str, class: Option<&str>) -> bool {
    focus_existing_file_chooser_with(title, class, &mut HyprctlFocus)
}

/// Compositor query and Lua-dispatch surface used by chooser focus reuse.
pub trait HyprlandFocus {
    fn clients_json(&mut self) -> Option<Vec<u8>>;
    fn active_workspace(&mut self) -> Option<f64>;
    fn dispatch_lua(&mut self, code: &str) -> bool;
}

struct HyprctlFocus;

impl HyprlandFocus for HyprctlFocus {
    fn clients_json(&mut self) -> Option<Vec<u8>> {
        hyprctl_bounded(&["-j", "clients"])
    }

    fn active_workspace(&mut self) -> Option<f64> {
        let raw = hyprctl_bounded(&["-j", "activeworkspace"])?;
        let value: serde_json::Value = serde_json::from_slice(&raw).ok()?;
        value.get("id").and_then(|id| id.as_f64())
    }

    fn dispatch_lua(&mut self, code: &str) -> bool {
        hyprctl_bounded(&["dispatch", code]).is_some()
    }
}

/// Focus an existing matching chooser through the given compositor surface,
/// switching workspace only when the chooser sits on another workspace.
pub fn focus_existing_file_chooser_with(
    title: &str,
    class: Option<&str>,
    hypr: &mut dyn HyprlandFocus,
) -> bool {
    let Some(raw) = hypr.clients_json() else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return false;
    };
    let Some(clients) = value.as_array() else {
        return false;
    };
    let active = hypr.active_workspace();
    for client in clients {
        let client_title = client
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let client_class = client
            .get("class")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let matches = match class {
            Some(expected) => client_class == expected,
            None => client_title == title,
        };
        if !matches {
            continue;
        }
        let workspace = client
            .get("workspace")
            .and_then(|value| value.get("id"))
            .and_then(|value| value.as_f64());
        if let Some(workspace) = workspace
            && active.is_none_or(|current| (current - workspace).abs() > f64::EPSILON)
        {
            let id = if workspace.fract() == 0.0 {
                format!("{}", workspace as i64)
            } else {
                format!("{workspace}")
            };
            let _ = hypr.dispatch_lua(&format!("hl.dsp.focus({{ workspace = {id} }})"));
        }
        let address = client
            .get("address")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        if address.is_empty() {
            return workspace.is_some();
        }
        if hypr.dispatch_lua(&format!("hl.dsp.focus({{ window = 'address:{address}' }})")) {
            return true;
        }
    }
    false
}

fn hyprctl_bounded(args: &[&str]) -> Option<Vec<u8>> {
    let mut child = Command::new("hyprctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut pipe = stdout;
        let mut buffer = Vec::new();
        let _ = pipe.read_to_end(&mut buffer);
        buffer
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1200);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(5)),
            Err(_) => return None,
        }
    };
    let output = reader.join().unwrap_or_default();
    status.success().then_some(output)
}

/// Start one portal prompt worker and call `wake` when it finishes.
/// The worker thread never blocks the app loop; cancel with
/// [`FileChooserPrompt::cancel`] when the requesting window closes.
pub fn spawn_file_chooser_prompt(
    address: Option<String>,
    request: FileChooserPromptRequest,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) -> FileChooserPrompt {
    let title = match &request {
        FileChooserPromptRequest::Open(request) => request.title.clone(),
        FileChooserPromptRequest::Save(request) => request.title.clone(),
    };
    let (sender, receiver) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let _ = thread::Builder::new()
        .name("tinshell-file-chooser".to_string())
        .spawn(move || {
            let client = PortalFileChooser::new(address);
            let result = match request {
                FileChooserPromptRequest::Open(request) => client.open_file(&request, &flag),
                FileChooserPromptRequest::Save(request) => client.save_file(&request, &flag),
            };
            let outcome = match result {
                Ok(FileChooserOutcome::Selected(path)) => FileChooserPromptResult::Selected(path),
                Ok(FileChooserOutcome::Cancelled) => FileChooserPromptResult::Cancelled,
                Err(FileChooserError::Cancelled) => FileChooserPromptResult::Cancelled,
                Err(error) => FileChooserPromptResult::Failed(error),
            };
            let _ = sender.send(outcome);
            if let Some(wake) = wake {
                wake();
            }
        });
    FileChooserPrompt {
        receiver,
        cancel,
        title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media_request() -> OpenFileRequest {
        let mut request = OpenFileRequest::new(
            "",
            "Open media",
            vec![FileFilter {
                name: "Media".to_string(),
                rules: vec![
                    FileFilterRule::Mime("image/*".to_string()),
                    FileFilterRule::Mime("audio/*".to_string()),
                    FileFilterRule::Mime("video/*".to_string()),
                    FileFilterRule::Glob("*.png".to_string()),
                ],
            }],
        );
        request.handle_token = "test_token".to_string();
        request
    }

    #[test]
    fn request_path_matches_the_portal_derivation() {
        assert_eq!(
            request_path(":1.42", "ags_media_7"),
            "/org/freedesktop/portal/desktop/request/1_42/ags_media_7"
        );
    }

    #[test]
    fn open_file_message_has_the_single_file_signature_and_options() {
        let request = media_request();
        let message = request.message(7).unwrap();
        assert_eq!(message.body_signature, "ssa{sv}");
        assert_eq!(message.header_string(HEADER_MEMBER), Some("OpenFile"));
        let values = message.body_values().unwrap();
        assert_eq!(values.len(), 3);
        assert_eq!(values[0], DbusValue::String(String::new()));
        assert_eq!(values[1], DbusValue::String("Open media".to_string()));
        let DbusValue::Dict(entries) = &values[2] else {
            panic!("options must be a dictionary");
        };
        let find = |key: &str| {
            entries.iter().find_map(|(name, value)| match name {
                DbusValue::String(name) if name == key => Some(value),
                _ => None,
            })
        };
        assert_eq!(
            find("handle_token"),
            Some(&DbusValue::Variant(
                "s".to_string(),
                Box::new(DbusValue::String("test_token".to_string()))
            ))
        );
        assert_eq!(
            find("multiple"),
            Some(&DbusValue::Variant(
                "b".to_string(),
                Box::new(DbusValue::Bool(false))
            ))
        );
        let filters = find("filters").expect("filters option");
        assert_eq!(
            filters,
            &DbusValue::Variant(
                "a(sa(us))".to_string(),
                Box::new(DbusValue::Array(vec![DbusValue::Struct(vec![
                    DbusValue::String("Media".to_string()),
                    DbusValue::Array(vec![
                        DbusValue::Struct(vec![
                            DbusValue::UInt32(1),
                            DbusValue::String("image/*".to_string())
                        ]),
                        DbusValue::Struct(vec![
                            DbusValue::UInt32(1),
                            DbusValue::String("audio/*".to_string())
                        ]),
                        DbusValue::Struct(vec![
                            DbusValue::UInt32(1),
                            DbusValue::String("video/*".to_string())
                        ]),
                        DbusValue::Struct(vec![
                            DbusValue::UInt32(0),
                            DbusValue::String("*.png".to_string())
                        ]),
                    ])
                ])]))
            )
        );
    }

    #[test]
    fn response_parses_success_cancel_and_failure() {
        let result = DbusValue::Dict(vec![(
            DbusValue::String("uris".to_string()),
            DbusValue::Variant(
                "as".to_string(),
                Box::new(DbusValue::Array(vec![DbusValue::String(
                    "file:///tmp/a%20b.png".to_string(),
                )])),
            ),
        )]);
        assert_eq!(
            parse_response(&[DbusValue::UInt32(0), result]).unwrap(),
            FileChooserOutcome::Selected("/tmp/a b.png".to_string())
        );
        assert_eq!(
            parse_response(&[DbusValue::UInt32(1), DbusValue::Dict(vec![])]).unwrap(),
            FileChooserOutcome::Cancelled
        );
        assert!(matches!(
            parse_response(&[DbusValue::UInt32(2), DbusValue::Dict(vec![])]),
            Err(FileChooserError::Failed(_))
        ));
        assert!(matches!(
            parse_response(&[DbusValue::UInt32(0), DbusValue::Dict(vec![])]),
            Err(FileChooserError::Failed(_))
        ));
    }

    #[test]
    fn file_uris_decode_to_local_paths_only() {
        assert_eq!(
            uri_to_path("file:///tmp/a%20b.png"),
            Some("/tmp/a b.png".to_string())
        );
        assert_eq!(
            uri_to_path("file://localhost/tmp/a.png"),
            Some("/tmp/a.png".to_string())
        );
        assert_eq!(uri_to_path("https://example.invalid/a.png"), None);
    }

    #[test]
    fn pre_cancelled_request_stops_without_a_bus() {
        let cancel = AtomicBool::new(true);
        let outcome = PortalFileChooser::new(Some("unix:path=/nonexistent".to_string()))
            .open_file(&media_request(), &cancel);
        assert_eq!(outcome.unwrap_err(), FileChooserError::Cancelled);
    }

    fn save_request() -> SaveFileRequest {
        let mut request = SaveFileRequest::new(
            "",
            "save annotation as",
            "shot-annotated.png",
            vec![FileFilter {
                name: "PNG image".to_string(),
                rules: vec![
                    FileFilterRule::Mime("image/png".to_string()),
                    FileFilterRule::Glob("*.png".to_string()),
                ],
            }],
        );
        request.handle_token = "save_token".to_string();
        request
    }

    #[test]
    fn save_file_message_has_suggested_name_filters_and_folder() {
        let request = save_request().with_folder("/tmp/downloads");
        let message = request.message(9).unwrap();
        assert_eq!(message.body_signature, "ssa{sv}");
        assert_eq!(message.header_string(HEADER_MEMBER), Some("SaveFile"));
        let values = message.body_values().unwrap();
        assert_eq!(values[0], DbusValue::String(String::new()));
        assert_eq!(
            values[1],
            DbusValue::String("save annotation as".to_string())
        );
        let DbusValue::Dict(entries) = &values[2] else {
            panic!("options must be a dictionary");
        };
        let find = |key: &str| {
            entries.iter().find_map(|(name, value)| match name {
                DbusValue::String(name) if name == key => Some(value),
                _ => None,
            })
        };
        assert_eq!(
            find("handle_token"),
            Some(&DbusValue::Variant(
                "s".to_string(),
                Box::new(DbusValue::String("save_token".to_string()))
            ))
        );
        assert_eq!(
            find("current_name"),
            Some(&DbusValue::Variant(
                "s".to_string(),
                Box::new(DbusValue::String("shot-annotated.png".to_string()))
            ))
        );
        let folder = find("current_folder").expect("current_folder option");
        let DbusValue::Variant(signature, inner) = folder else {
            panic!("folder is a variant");
        };
        assert_eq!(signature, "ay");
        assert_eq!(
            inner.as_ref(),
            &DbusValue::Array(
                "/tmp/downloads"
                    .bytes()
                    .chain(std::iter::once(0))
                    .map(DbusValue::Byte)
                    .collect()
            )
        );
        let filters = find("filters").expect("filters option");
        assert_eq!(
            filters,
            &DbusValue::Variant(
                "a(sa(us))".to_string(),
                Box::new(DbusValue::Array(vec![DbusValue::Struct(vec![
                    DbusValue::String("PNG image".to_string()),
                    DbusValue::Array(vec![
                        DbusValue::Struct(vec![
                            DbusValue::UInt32(1),
                            DbusValue::String("image/png".to_string())
                        ]),
                        DbusValue::Struct(vec![
                            DbusValue::UInt32(0),
                            DbusValue::String("*.png".to_string())
                        ]),
                    ])
                ])]))
            )
        );
    }

    #[test]
    fn pre_cancelled_save_request_stops_without_a_bus() {
        let cancel = AtomicBool::new(true);
        let outcome = PortalFileChooser::new(Some("unix:path=/nonexistent".to_string()))
            .save_file(&save_request(), &cancel);
        assert_eq!(outcome.unwrap_err(), FileChooserError::Cancelled);
    }

    struct FakeHypr {
        clients: String,
        active: Option<f64>,
        dispatches: Vec<String>,
    }

    impl HyprlandFocus for FakeHypr {
        fn clients_json(&mut self) -> Option<Vec<u8>> {
            Some(self.clients.as_bytes().to_vec())
        }

        fn active_workspace(&mut self) -> Option<f64> {
            self.active
        }

        fn dispatch_lua(&mut self, code: &str) -> bool {
            self.dispatches.push(code.to_string());
            true
        }
    }

    #[test]
    fn focus_existing_chooser_switches_workspace_only_when_needed_and_dispatches_lua() {
        let clients = r#"[{"title":"save annotation as","class":"io.Astal.portal","address":"0xabc","workspace":{"id":3}}]"#;
        let mut hypr = FakeHypr {
            clients: clients.to_string(),
            active: Some(1.0),
            dispatches: Vec::new(),
        };
        assert!(focus_existing_file_chooser_with(
            "ignored title",
            Some("io.Astal.portal"),
            &mut hypr
        ));
        assert_eq!(
            hypr.dispatches,
            vec![
                "hl.dsp.focus({ workspace = 3 })".to_string(),
                "hl.dsp.focus({ window = 'address:0xabc' })".to_string(),
            ]
        );
        hypr.dispatches.clear();
        hypr.active = Some(3.0);
        assert!(focus_existing_file_chooser_with(
            "save annotation as",
            None,
            &mut hypr
        ));
        assert_eq!(
            hypr.dispatches,
            vec!["hl.dsp.focus({ window = 'address:0xabc' })".to_string()]
        );
        assert!(!focus_existing_file_chooser_with(
            "missing", None, &mut hypr
        ));
    }
}
