//! Portal FileChooser prompt for an empty media window.
//!
//! Runs on a worker thread and delivers the picked path through a channel so
//! the shared host loop never blocks on the portal.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tinshell_services::dbus::{
    DbusValue, HEADER_INTERFACE, HEADER_MEMBER, HEADER_PATH, HEADER_REPLY_SERIAL, Message,
    SessionBus, TYPE_ERROR, TYPE_SIGNAL,
};

/// Portal bus name.
pub const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
/// Portal object path.
pub const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
/// FileChooser interface.
pub const CHOOSER_IFACE: &str = "org.freedesktop.portal.FileChooser";
/// Request interface carrying the Response signal.
pub const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";

const CALL_TIMEOUT: Duration = Duration::from_secs(8);
const PICK_TIMEOUT: Duration = Duration::from_secs(600);
const READ_SLICE: Duration = Duration::from_millis(500);
static PICKER_SEQ: AtomicU64 = AtomicU64::new(0);

/// Predicted request object path for a caller unique name and handle token.
pub fn request_path(unique_name: &str, handle_token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("{PORTAL_PATH}/request/{sender}/{handle_token}")
}

fn handle_token() -> String {
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros())
        .unwrap_or(0);
    let seq = PICKER_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    format!("tinshell_media_{micros}_{seq}")
}

/// Convert a local file URI to a path.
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

fn extract_uris(result: &DbusValue) -> Vec<String> {
    let DbusValue::Dict(entries) = result else {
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

fn extract_handle(message: &Message) -> Option<String> {
    let values = message.body_values().ok()?;
    let first = values.first()?;
    match first {
        DbusValue::ObjectPath(path) | DbusValue::String(path) => Some(path.clone()),
        DbusValue::Struct(fields) => fields.first().and_then(|field| match field {
            DbusValue::ObjectPath(path) | DbusValue::String(path) => Some(path.clone()),
            _ => None,
        }),
        _ => None,
    }
}

fn wait_reply(
    bus: &mut SessionBus,
    serial: u32,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Message, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_string());
        }
        if Instant::now() >= deadline {
            return Err("timed out".to_string());
        }
        match bus.read_message() {
            Ok(Some(message)) => {
                if message.header_u32(HEADER_REPLY_SERIAL) != Some(serial) {
                    continue;
                }
                if message.msg_type == TYPE_ERROR {
                    return Err("portal returned an error".to_string());
                }
                return Ok(message);
            }
            Ok(None) => continue,
            Err(error) => return Err(error.to_string()),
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
) -> Result<Message, String> {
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
    .map_err(|error| error.to_string())?;
    bus.write_message(&message)
        .map_err(|error| error.to_string())?;
    wait_reply(bus, serial, CALL_TIMEOUT, cancel)
}

fn wait_pick(
    bus: &mut SessionBus,
    path: &str,
    cancel: &AtomicBool,
) -> Result<Option<String>, String> {
    let deadline = Instant::now() + PICK_TIMEOUT;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return Err("file prompt timed out".to_string());
        }
        let message = match bus.read_message() {
            Ok(Some(message)) => message,
            Ok(None) => continue,
            Err(error) => return Err(error.to_string()),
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
        let values = message.body_values().map_err(|error| error.to_string())?;
        let response = match values.first() {
            Some(DbusValue::UInt32(code)) => *code,
            _ => return Ok(None),
        };
        if response != 0 || values.len() < 2 {
            return Ok(None);
        }
        let uris = extract_uris(&values[1]);
        let Some(uri) = uris.first() else {
            return Ok(None);
        };
        return Ok(uri_to_path(uri));
    }
}

fn run_prompt(address: Option<String>, cancel: &AtomicBool) -> Option<String> {
    let mut bus = match address {
        Some(address) => SessionBus::connect_address(&address),
        None => SessionBus::connect_session(),
    }
    .map_err(|error| format!("no session bus for the file prompt: {error}"))
    .ok()?;
    bus.set_read_timeout(READ_SLICE);
    let token = handle_token();
    let predicted = request_path(bus.unique_name(), &token);
    let rule = format!(
        "type='signal',sender='{PORTAL_BUS}',interface='{REQUEST_IFACE}',member='Response',path='{predicted}'"
    );
    if let Err(error) = call(
        &mut bus,
        (
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        ),
        "AddMatch",
        "s",
        &[DbusValue::String(rule)],
        cancel,
    ) {
        eprintln!("media: file prompt subscribe failed: {error}");
        return None;
    }
    let options = DbusValue::Dict(vec![
        (
            DbusValue::String("handle_token".to_string()),
            DbusValue::Variant("s".to_string(), Box::new(DbusValue::String(token))),
        ),
        (
            DbusValue::String("multiple".to_string()),
            DbusValue::Variant("b".to_string(), Box::new(DbusValue::Bool(false))),
        ),
    ]);
    let body = DbusValue::Struct(vec![
        DbusValue::String(String::new()),
        DbusValue::String("open media".to_string()),
        options,
    ]);
    let reply = match call(
        &mut bus,
        (PORTAL_BUS, PORTAL_PATH, CHOOSER_IFACE),
        "OpenFile",
        "(ssa{sv})",
        &[body],
        cancel,
    ) {
        Ok(reply) => reply,
        Err(error) => {
            if error != "cancelled" {
                eprintln!("media: file prompt failed: {error}");
            }
            return None;
        }
    };
    if let Some(handle) = extract_handle(&reply)
        && handle != predicted
    {
        eprintln!("media: file prompt request handle differs: {handle} (subscribed {predicted})");
    }
    match wait_pick(&mut bus, &predicted, cancel) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("media: file prompt closed without a file: {error}");
            None
        }
    }
}

/// Start one portal prompt off the event loop.
pub fn spawn_picker(address: Option<String>) -> (Receiver<Option<String>>, Arc<AtomicBool>) {
    let (sender, receiver) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let _ = thread::Builder::new()
        .name("tinshell-media-picker".to_string())
        .spawn(move || {
            let picked = run_prompt(address, &flag);
            let _ = sender.send(picked);
        });
    (receiver, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_path_matches_the_portal_derivation() {
        assert_eq!(
            request_path(":1.42", "ags_media_7"),
            "/org/freedesktop/portal/desktop/request/1_42/ags_media_7"
        );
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
    fn response_dict_extracts_uris_from_variants() {
        let result = DbusValue::Dict(vec![(
            DbusValue::String("uris".to_string()),
            DbusValue::Variant(
                "as".to_string(),
                Box::new(DbusValue::Array(vec![DbusValue::String(
                    "file:///tmp/picked.png".to_string(),
                )])),
            ),
        )]);
        assert_eq!(extract_uris(&result), vec!["file:///tmp/picked.png"]);
    }
}
