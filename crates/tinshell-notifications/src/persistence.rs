//! Persistence for unresolved notifications.
//! The default backend uses the `notifications` key of the
//! `io.astal.notifd` GSettings schema through `gsettings`. Tests inject
//! a memory backend or a fake command.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tinshell_services::{NotificationAction, Urgency};

use crate::notifd::{HintValue, NotificationEntry};

/// Backend that stores unresolved notification records.
pub trait NotificationPersistence {
    fn load(&self) -> Vec<NotificationEntry>;
    fn save(&self, entries: &[NotificationEntry]) -> bool;
}

/// In-memory backend for tests and headless runs.
#[derive(Debug, Default)]
pub struct MemoryPersistence {
    entries: std::cell::RefCell<Vec<NotificationEntry>>,
}

impl MemoryPersistence {
    pub fn new(entries: Vec<NotificationEntry>) -> Self {
        Self {
            entries: std::cell::RefCell::new(entries),
        }
    }

    pub fn snapshot(&self) -> Vec<NotificationEntry> {
        self.entries.borrow().clone()
    }
}

impl NotificationPersistence for MemoryPersistence {
    fn load(&self) -> Vec<NotificationEntry> {
        self.entries.borrow().clone()
    }

    fn save(&self, entries: &[NotificationEntry]) -> bool {
        *self.entries.borrow_mut() = entries.to_vec();
        true
    }
}

/// GSettings command backend.
#[derive(Debug, Clone)]
pub struct GsettingsPersistence {
    pub program: OsString,
    pub schema: String,
    pub key: String,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
}

impl Default for GsettingsPersistence {
    fn default() -> Self {
        Self {
            program: OsString::from("gsettings"),
            schema: "io.astal.notifd".to_string(),
            key: "notifications".to_string(),
            env: Vec::new(),
            timeout: Duration::from_secs(3),
        }
    }
}

impl NotificationPersistence for GsettingsPersistence {
    fn load(&self) -> Vec<NotificationEntry> {
        let Some(output) = self.run(&["get", &self.schema, &self.key]) else {
            return Vec::new();
        };
        if !output.success {
            return Vec::new();
        }
        parse_av(&output.stdout)
    }

    fn save(&self, entries: &[NotificationEntry]) -> bool {
        let payload = format_av(entries);
        self.run(&["set", &self.schema, &self.key, &payload])
            .is_some_and(|output| output.success)
    }
}

struct CommandOutput {
    success: bool,
    stdout: String,
}

impl GsettingsPersistence {
    fn run(&self, args: &[&str]) -> Option<CommandOutput> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &self.env {
            command.env(key, value);
        }
        let mut child = command.spawn().ok()?;
        let stdout = child.stdout.take()?;
        let stderr = child.stderr.take()?;
        let (stdout_tx, stdout_rx) = mpsc::channel();
        let (stderr_tx, stderr_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = stdout;
            let mut buffer = Vec::new();
            let _ = reader.read_to_end(&mut buffer);
            let _ = stdout_tx.send(buffer);
        });
        std::thread::spawn(move || {
            let mut reader = stderr;
            let mut buffer = Vec::new();
            let _ = reader.read_to_end(&mut buffer);
            let _ = stderr_tx.send(buffer);
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => return None,
            }
        };
        let stdout = stdout_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_default();
        let _ = stderr_rx.recv_timeout(Duration::from_millis(200));
        Some(CommandOutput {
            success: status.success(),
            stdout: String::from_utf8_lossy(&stdout).to_string(),
        })
    }
}

/// Render records as a GVariant `av` text literal.
pub fn format_av(entries: &[NotificationEntry]) -> String {
    if entries.is_empty() {
        return "@av []".to_string();
    }
    let records: Vec<String> = entries
        .iter()
        .map(|entry| format!("<{}>", format_record(entry)))
        .collect();
    format!("[{}]", records.join(", "))
}

fn g_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        match ch {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            other => out.push(other),
        }
    }
    out.push('\'');
    out
}

fn format_record(entry: &NotificationEntry) -> String {
    let mut fields: Vec<String> = Vec::new();
    fields.push(format!("'id': <uint32 {}>", entry.id));
    fields.push(format!("'app_name': <{}>", g_quote(&entry.app_name)));
    fields.push(format!("'app_icon': <{}>", g_quote(&entry.app_icon)));
    fields.push(format!(
        "'desktop_entry': <{}>",
        g_quote(entry.desktop_entry.as_deref().unwrap_or(""))
    ));
    fields.push(format!("'summary': <{}>", g_quote(&entry.summary)));
    fields.push(format!("'body': <{}>", g_quote(&entry.body)));
    fields.push(format!("'urgency': <byte {}>", entry.urgency.hint_byte()));
    let actions: Vec<String> = entry
        .actions
        .iter()
        .flat_map(|action| [g_quote(&action.id), g_quote(&action.label)])
        .collect();
    fields.push(format!("'actions': <[{}]>", actions.join(", ")));
    fields.push(format!("'hints': <{}>", format_hints(&entry.hints)));
    fields.push(format!(
        "'image': <{}>",
        g_quote(entry.image.as_deref().unwrap_or(""))
    ));
    fields.push(format!("'resident': <{}>", entry.resident));
    fields.push(format!("'transient': <{}>", entry.transient));
    fields.push(format!(
        "'expire_timeout': <int32 {}>",
        entry.expire_timeout
    ));
    fields.push(format!("'time': <int64 {}>", entry.time));
    fields.push(format!(
        "'category': <{}>",
        g_quote(entry.category.as_deref().unwrap_or(""))
    ));
    fields.push(format!(
        "'sound_name': <{}>",
        g_quote(entry.sound_name.as_deref().unwrap_or(""))
    ));
    fields.push(format!(
        "'sound_file': <{}>",
        g_quote(entry.sound_file.as_deref().unwrap_or(""))
    ));
    fields.push(format!("'suppress_sound': <{}>", entry.suppress_sound));
    fields.push(format!("'x': <int32 {}>", entry.x));
    fields.push(format!("'y': <int32 {}>", entry.y));
    format!("{{{}}}", fields.join(", "))
}

fn format_hint_value(value: &HintValue) -> String {
    match value {
        HintValue::Byte(value) => format!("<byte {}>", value),
        HintValue::Int(value) => format!("<int64 {}>", value),
        HintValue::UInt(value) => format!("<uint64 {}>", value),
        HintValue::Double(value) => format!("<{}>", format_f64(*value)),
        HintValue::Bool(value) => format!("<{}>", value),
        HintValue::String(value) => format!("<{}>", g_quote(value)),
        HintValue::Bytes(bytes) => {
            let items: Vec<String> = bytes.iter().map(|b| format!("byte {b}")).collect();
            format!("<[{}]>", items.join(", "))
        }
    }
}

fn format_f64(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

fn format_hints(hints: &BTreeMap<String, HintValue>) -> String {
    if hints.is_empty() {
        return "@a{sv} {}".to_string();
    }
    let fields: Vec<String> = hints
        .iter()
        .map(|(key, value)| format!("{}: {}", g_quote(key), format_hint_value(value)))
        .collect();
    format!("{{{}}}", fields.join(", "))
}

/// Parse a GVariant `av` text literal into notification records.
pub fn parse_av(text: &str) -> Vec<NotificationEntry> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "[]" || trimmed == "@av []" {
        return Vec::new();
    }
    let mut parser = Parser::new(trimmed);
    let Ok(value) = parser.parse_value() else {
        return Vec::new();
    };
    let value = unwrap_variant(value);
    let GValue::Array(items) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| record_from_value(&unwrap_variant(item.clone())))
        .collect()
}

fn unwrap_variant(value: GValue) -> GValue {
    match value {
        GValue::Variant(inner) => unwrap_variant(*inner),
        other => other,
    }
}

fn record_from_value(value: &GValue) -> Option<NotificationEntry> {
    let GValue::Dict(fields) = value else {
        return None;
    };
    let lookup = |name: &str| -> Option<&GValue> {
        fields.iter().find_map(|(key, value)| {
            let normalized = key.replace('-', "_");
            (normalized == name).then_some(value)
        })
    };
    let as_string = |name: &str| -> Option<String> {
        lookup(name).and_then(|value| match unwrap_variant(value.clone()) {
            GValue::String(text) => Some(text),
            _ => None,
        })
    };
    let as_i64 = |name: &str| -> Option<i64> {
        lookup(name).and_then(|value| match unwrap_variant(value.clone()) {
            GValue::Int(number) => Some(number),
            GValue::UInt(number) => i64::try_from(number).ok(),
            GValue::Byte(number) => Some(i64::from(number)),
            _ => None,
        })
    };
    let as_bool = |name: &str| -> Option<bool> {
        lookup(name).and_then(|value| match unwrap_variant(value.clone()) {
            GValue::Bool(flag) => Some(flag),
            _ => None,
        })
    };
    let id = as_i64("id")?;
    if id <= 0 || id > i64::from(u32::MAX) {
        return None;
    }
    let urgency = match as_i64("urgency").unwrap_or(1) {
        0 => Urgency::Low,
        2 => Urgency::Critical,
        _ => Urgency::Normal,
    };
    let actions = lookup("actions")
        .map(|value| parse_actions(&unwrap_variant(value.clone())))
        .unwrap_or_default();
    let hints = lookup("hints")
        .map(|value| parse_hints(&unwrap_variant(value.clone())))
        .unwrap_or_default();
    let image = as_string("image")
        .or_else(|| as_string("image_path"))
        .filter(|s| !s.is_empty());
    let desktop_entry = as_string("desktop_entry").filter(|s| !s.is_empty());
    let category = as_string("category").filter(|s| !s.is_empty());
    let sound_name = as_string("sound_name").filter(|s| !s.is_empty());
    let sound_file = as_string("sound_file").filter(|s| !s.is_empty());
    Some(NotificationEntry {
        id: id as u32,
        app_name: as_string("app_name").unwrap_or_default(),
        app_icon: as_string("app_icon").unwrap_or_default(),
        desktop_entry,
        summary: as_string("summary").unwrap_or_default(),
        body: as_string("body").unwrap_or_default(),
        urgency,
        live: true,
        time: as_i64("time").unwrap_or(0),
        actions,
        hints,
        image,
        resident: as_bool("resident").unwrap_or(false),
        transient: as_bool("transient").unwrap_or(false),
        expire_timeout: as_i64("expire_timeout").unwrap_or(-1) as i32,
        sender: None,
        category,
        sound_name,
        sound_file,
        suppress_sound: as_bool("suppress_sound").unwrap_or(false),
        x: as_i64("x").unwrap_or(0) as i32,
        y: as_i64("y").unwrap_or(0) as i32,
    })
}

fn parse_actions(value: &GValue) -> Vec<NotificationAction> {
    let GValue::Array(items) = value else {
        return Vec::new();
    };
    let mut strings: Vec<String> = Vec::new();
    let mut tuples: Vec<(String, String)> = Vec::new();
    for item in items {
        match unwrap_variant(item.clone()) {
            GValue::String(text) => strings.push(text),
            GValue::Tuple(pair) => {
                if let [first, second] = pair.as_slice()
                    && let (GValue::String(id), GValue::String(label)) = (
                        unwrap_variant(first.clone()),
                        unwrap_variant(second.clone()),
                    )
                {
                    tuples.push((id, label));
                }
            }
            _ => {}
        }
    }
    if !tuples.is_empty() {
        return tuples
            .into_iter()
            .map(|(id, label)| NotificationAction { id, label })
            .collect();
    }
    strings
        .chunks(2)
        .filter_map(|pair| {
            let id = pair.first()?.clone();
            let label = pair.get(1).cloned().unwrap_or_else(|| id.clone());
            Some(NotificationAction { id, label })
        })
        .collect()
}

fn parse_hints(value: &GValue) -> BTreeMap<String, HintValue> {
    let mut out = BTreeMap::new();
    let GValue::Dict(fields) = value else {
        return out;
    };
    for (key, raw) in fields {
        let value = unwrap_variant(raw.clone());
        let hint = match value {
            GValue::Byte(number) => HintValue::Byte(number),
            GValue::Int(number) => HintValue::Int(number),
            GValue::UInt(number) => HintValue::UInt(number),
            GValue::Double(number) => HintValue::Double(number),
            GValue::Bool(flag) => HintValue::Bool(flag),
            GValue::String(text) => HintValue::String(text),
            GValue::Bytes(bytes) => HintValue::Bytes(bytes),
            GValue::Array(items) if items.iter().all(|item| matches!(item, GValue::Byte(_))) => {
                let bytes: Vec<u8> = items
                    .iter()
                    .filter_map(|item| match item {
                        GValue::Byte(byte) => Some(*byte),
                        _ => None,
                    })
                    .collect();
                HintValue::Bytes(bytes)
            }
            _ => continue,
        };
        out.insert(key.clone(), hint);
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
enum GValue {
    Int(i64),
    UInt(u64),
    Byte(u8),
    Double(f64),
    Bool(bool),
    String(String),
    Bytes(Vec<u8>),
    Array(Vec<GValue>),
    Dict(Vec<(String, GValue)>),
    Tuple(Vec<GValue>),
    Variant(Box<GValue>),
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Result<GValue, ()> {
        self.skip_ws();
        let rest = self.rest();
        if rest.is_empty() {
            return Err(());
        }
        if rest.starts_with('@') {
            self.pos += 1;
            self.consume_type();
            self.skip_ws();
            return self.parse_value();
        }
        if rest.starts_with('<') {
            self.pos += 1;
            let inner = self.parse_value()?;
            self.skip_ws();
            if !self.rest().starts_with('>') {
                return Err(());
            }
            self.pos += 1;
            return Ok(GValue::Variant(Box::new(inner)));
        }
        if rest.starts_with('[') {
            return self.parse_array();
        }
        if rest.starts_with('{') {
            return self.parse_dict_or_tuple();
        }
        if rest.starts_with('(') {
            return self.parse_tuple();
        }
        if rest.starts_with('\'') {
            return Ok(GValue::String(self.parse_string()?));
        }
        if rest.starts_with("b'") {
            self.pos += 1;
            let text = self.parse_string()?;
            return Ok(GValue::Bytes(text.into_bytes()));
        }
        let mut cursor = self.pos;
        while let Some(ch) = self.input[cursor..].chars().next() {
            if matches!(ch, ',' | ']' | '}' | ')' | '>') {
                break;
            }
            cursor += ch.len_utf8();
        }
        let token = self.input[self.pos..cursor].trim();
        if token.is_empty() {
            return Err(());
        }
        self.pos = cursor;
        if matches!(token, "true" | "false") {
            return Ok(GValue::Bool(token == "true"));
        }
        let mut pieces = token.split_whitespace();
        let first = pieces.next().ok_or(())?;
        let (kind, literal) = match pieces.next() {
            Some(number) => (Some(first), number),
            None => (None, first),
        };
        if pieces.next().is_some() {
            return Err(());
        }
        match kind {
            Some("byte") => {
                let value: u8 = literal.parse().map_err(|_| ())?;
                Ok(GValue::Byte(value))
            }
            Some("uint16" | "uint32" | "uint64" | "size") => {
                let value: u64 = literal.parse().map_err(|_| ())?;
                Ok(GValue::UInt(value))
            }
            Some("int16" | "int32" | "int64") => {
                let value: i64 = literal.parse().map_err(|_| ())?;
                Ok(GValue::Int(value))
            }
            Some("double") => {
                let value: f64 = literal.parse().map_err(|_| ())?;
                Ok(GValue::Double(value))
            }
            Some("s" | "string") => Ok(GValue::String(literal.to_string())),
            Some(_) => Err(()),
            None if literal.contains('.') || literal.contains('e') || literal.contains('E') => {
                let value: f64 = literal.parse().map_err(|_| ())?;
                Ok(GValue::Double(value))
            }
            None => {
                if let Ok(value) = literal.parse::<i64>() {
                    Ok(GValue::Int(value))
                } else {
                    let value: u64 = literal.parse().map_err(|_| ())?;
                    Ok(GValue::UInt(value))
                }
            }
        }
    }

    fn consume_type(&mut self) {
        let mut depth = 0usize;
        while let Some(ch) = self.rest().chars().next() {
            match ch {
                '{' | '(' => {
                    depth += 1;
                    self.pos += 1;
                }
                '}' | ')' => {
                    depth = depth.saturating_sub(1);
                    self.pos += 1;
                }
                c if depth > 0 => {
                    let _ = c;
                    self.pos += ch.len_utf8();
                }
                c if c.is_ascii_alphabetic() => {
                    self.pos += ch.len_utf8();
                }
                _ => break,
            }
        }
    }

    fn parse_array(&mut self) -> Result<GValue, ()> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with(']') {
                self.pos += 1;
                return Ok(GValue::Array(items));
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if !self.rest().starts_with(']') {
                return Err(());
            }
        }
    }

    fn parse_tuple(&mut self) -> Result<GValue, ()> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with(')') {
                self.pos += 1;
                return Ok(GValue::Tuple(items));
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if !self.rest().starts_with(')') {
                return Err(());
            }
        }
    }

    fn parse_dict_or_tuple(&mut self) -> Result<GValue, ()> {
        self.pos += 1;
        let mut entries = Vec::new();
        let mut tuple_items = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with('}') {
                self.pos += 1;
                if !entries.is_empty() {
                    return Ok(GValue::Dict(entries));
                }
                return Ok(GValue::Tuple(tuple_items));
            }
            if self.rest().starts_with('\'') || self.rest().starts_with('"') {
                let key = self.parse_string()?;
                self.skip_ws();
                if !self.rest().starts_with(':') {
                    return Err(());
                }
                self.pos += 1;
                let value = self.parse_value()?;
                entries.push((key, value));
            } else {
                tuple_items.push(self.parse_value()?);
            }
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if !self.rest().starts_with('}') {
                return Err(());
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        if !self.rest().starts_with('\'') {
            return Err(());
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(ch) = self.rest().chars().next() {
            self.pos += ch.len_utf8();
            match ch {
                '\'' => return Ok(out),
                '\\' => {
                    let escaped = self.rest().chars().next().ok_or(())?;
                    self.pos += escaped.len_utf8();
                    match escaped {
                        '\'' => out.push('\''),
                        '\\' => out.push('\\'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            if self.rest().len() < 4 {
                                return Err(());
                            }
                            let hex = &self.rest()[..4];
                            let code = u32::from_str_radix(hex, 16).map_err(|_| ())?;
                            self.pos += 4;
                            out.push(char::from_u32(code).ok_or(())?);
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn sample() -> NotificationEntry {
        NotificationEntry {
            id: 7,
            app_name: "Chat".into(),
            app_icon: "chat".into(),
            desktop_entry: Some("chat.desktop".into()),
            summary: "Hello 'world'".into(),
            body: "<b>bold</b>\nsecond line".into(),
            urgency: Urgency::Critical,
            live: true,
            time: 1_700_000_000,
            actions: vec![NotificationAction {
                id: "open".into(),
                label: "Open".into(),
            }],
            hints: BTreeMap::from([
                ("urgency".to_string(), HintValue::Byte(2)),
                ("value".to_string(), HintValue::Int(42)),
                ("image_data".to_string(), HintValue::Bytes(vec![1, 2, 3])),
                ("resident".to_string(), HintValue::Bool(true)),
                ("weight".to_string(), HintValue::Double(1.5)),
            ]),
            image: Some("/tmp/pic.png".into()),
            resident: true,
            transient: false,
            expire_timeout: -1,
            sender: None,
            category: Some("im".into()),
            sound_name: Some("message-new-instant".into()),
            sound_file: None,
            suppress_sound: false,
            x: 3,
            y: 4,
        }
    }

    #[test]
    fn gvariant_round_trip_preserves_records() {
        let entry = sample();
        let text = format_av(std::slice::from_ref(&entry));
        assert!(text.starts_with("[<{'id': <uint32 7>"));
        let parsed = parse_av(&text);
        assert_eq!(parsed.len(), 1);
        let parsed = &parsed[0];
        assert_eq!(parsed.id, entry.id);
        assert_eq!(parsed.app_name, entry.app_name);
        assert_eq!(parsed.summary, entry.summary);
        assert_eq!(parsed.body, entry.body);
        assert_eq!(parsed.urgency, Urgency::Critical);
        assert_eq!(parsed.desktop_entry, entry.desktop_entry);
        assert_eq!(parsed.actions, entry.actions);
        assert_eq!(parsed.hints, entry.hints);
        assert_eq!(parsed.image, entry.image);
        assert_eq!(parsed.resident, entry.resident);
        assert_eq!(parsed.expire_timeout, entry.expire_timeout);
        assert_eq!(parsed.time, entry.time);
        assert_eq!(parsed.category, entry.category);
        assert_eq!(parsed.sound_name, entry.sound_name);
        assert_eq!((parsed.x, parsed.y), (3, 4));
    }

    #[test]
    fn empty_and_invalid_text_yields_empty_list() {
        assert!(parse_av("@av []").is_empty());
        assert!(parse_av("[]").is_empty());
        assert!(parse_av("not variant text").is_empty());
        assert_eq!(format_av(&[]), "@av []");
    }

    #[test]
    fn memory_backend_loads_and_saves() {
        let backend = MemoryPersistence::default();
        assert!(backend.load().is_empty());
        assert!(backend.save(&[sample()]));
        assert_eq!(backend.load().len(), 1);
    }

    #[test]
    fn gsettings_backend_round_trips_through_fake_command() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-persist-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store_file = dir.join("store.txt");
        let script = dir.join("fake-gsettings");
        std::fs::write(
            &script,
            "#!/bin/sh\nif [ \"$1\" = get ]; then\n  if [ -f \"$FINN_STORE\" ]; then cat \"$FINN_STORE\"; else printf '@av []\\n'; fi\nelif [ \"$1\" = set ]; then\n  printf '%s\\n' \"$4\" > \"$FINN_STORE\"\nfi\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let backend = GsettingsPersistence {
            program: script.into_os_string(),
            env: vec![(
                "FINN_STORE".to_string(),
                store_file.to_string_lossy().to_string(),
            )],
            ..GsettingsPersistence::default()
        };
        assert!(backend.load().is_empty());
        let mut entry = sample();
        assert!(backend.save(std::slice::from_ref(&entry)));
        let loaded = backend.load();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, 7);
        assert_eq!(loaded[0].hints, entry.hints);
        entry.id = 8;
        assert!(backend.save(&[loaded[0].clone(), entry.clone()]));
        assert_eq!(backend.load().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
