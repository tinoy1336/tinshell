//! XDG desktop portal FileChooser client.
//!
//! Media calls `org.freedesktop.portal.FileChooser.OpenFile` on the session
//! bus; the desktop portal daemon routes the request to the configured backend
//! (including `org.freedesktop.impl.portal.desktop.tinshell-portal`). The call
//! returns a request object path and the answer arrives later as a
//! `org.freedesktop.portal.Request.Response` signal.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
const READ_SLICE: Duration = Duration::from_millis(500);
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
        let mut entries = vec![
            (
                DbusValue::String("handle_token".to_string()),
                DbusValue::Variant(
                    "s".to_string(),
                    Box::new(DbusValue::String(self.handle_token.clone())),
                ),
            ),
            (
                DbusValue::String("multiple".to_string()),
                DbusValue::Variant("b".to_string(), Box::new(DbusValue::Bool(self.multiple))),
            ),
        ];
        if !self.filters.is_empty() {
            let filters = self
                .filters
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
                            DbusValue::Struct(vec![
                                DbusValue::UInt32(kind),
                                DbusValue::String(pattern),
                            ])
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

/// Outcome of one completed `OpenFile` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenFileOutcome {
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
pub fn parse_response(values: &[DbusValue]) -> Result<OpenFileOutcome, FileChooserError> {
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
            Ok(OpenFileOutcome::Selected(path))
        }
        1 => Ok(OpenFileOutcome::Cancelled),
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
) -> Result<Message, FileChooserError> {
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::Relaxed) {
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
    wait_reply(bus, serial, CALL_TIMEOUT, cancel)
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

fn wait_response(
    bus: &mut SessionBus,
    path: &str,
    cancel: &AtomicBool,
) -> Result<OpenFileOutcome, FileChooserError> {
    let deadline = Instant::now() + PICK_TIMEOUT;
    loop {
        if cancel.load(Ordering::Relaxed) {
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

    /// Open one FileChooser request and wait for the selected file.
    pub fn open_file(
        &self,
        request: &OpenFileRequest,
        cancel: &AtomicBool,
    ) -> Result<OpenFileOutcome, FileChooserError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(FileChooserError::Cancelled);
        }
        let mut bus = match &self.address {
            Some(address) => SessionBus::connect_address(address),
            None => SessionBus::connect_session(),
        }
        .map_err(|error| FileChooserError::Unavailable(error.to_string()))?;
        bus.set_read_timeout(READ_SLICE);
        let predicted = request_path(bus.unique_name(), &request.handle_token);
        add_match(&mut bus, &predicted, cancel)?;
        let serial = bus.allocate_serial();
        let message = request
            .message(serial)
            .map_err(|error| FileChooserError::Failed(error.to_string()))?;
        bus.write_message(&message)
            .map_err(|error| FileChooserError::Failed(error.to_string()))?;
        let reply = wait_reply(&mut bus, serial, CALL_TIMEOUT, cancel)?;
        let handle = extract_handle(&reply).unwrap_or_default();
        let path = if !handle.is_empty() && handle != predicted {
            add_match(&mut bus, &handle, cancel)?;
            handle
        } else {
            predicted
        };
        wait_response(&mut bus, &path, cancel)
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
            OpenFileOutcome::Selected("/tmp/a b.png".to_string())
        );
        assert_eq!(
            parse_response(&[DbusValue::UInt32(1), DbusValue::Dict(vec![])]).unwrap(),
            OpenFileOutcome::Cancelled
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
}
