//! Persistence for unresolved notifications through the `notifications` key
//! of the `io.astal.notifd` GSettings schema. Tests inject a memory backend or
//! a fake command.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::time::Duration;

use tinshell_services::settings::GSettingsClient;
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
        let Some(stdout) = self.client().get(&self.schema, &self.key) else {
            return Vec::new();
        };
        parse_av(&stdout)
    }

    fn save(&self, entries: &[NotificationEntry]) -> bool {
        let payload = format_av(entries);
        self.client().set(&self.schema, &self.key, &payload)
    }
}

impl GsettingsPersistence {
    fn client(&self) -> GSettingsClient {
        GSettingsClient::new()
            .with_program(self.program.clone())
            .with_env_entries(self.env.clone())
            .with_timeout(self.timeout)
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
    if !entry.app_icon.is_empty() {
        fields.push(format!("'app-icon': <{}>", g_quote(&entry.app_icon)));
    }
    if !entry.app_name.is_empty() {
        fields.push(format!("'app-name': <{}>", g_quote(&entry.app_name)));
    }
    fields.push(format!("'summary': <{}>", g_quote(&entry.summary)));
    fields.push(format!("'body': <{}>", g_quote(&entry.body)));
    let actions: Vec<String> = entry
        .actions
        .iter()
        .map(|action| format!("{}: {}", g_quote(&action.id), g_quote(&action.label)))
        .collect();
    if actions.is_empty() {
        fields.push("'actions': <@a{ss} {}>".to_string());
    } else {
        fields.push(format!("'actions': <{{{}}}>", actions.join(", ")));
    }
    fields.push(format!("'time': <int64 {}>", entry.time));
    fields.push(format!(
        "'expire-timeout': <int32 {}>",
        entry.expire_timeout
    ));
    fields.push(format!("'hints': <{}>", format_entry_hints(entry)));
    format!("{{{}}}", fields.join(", "))
}

fn format_entry_hints(entry: &NotificationEntry) -> String {
    let mut hints = entry.hints.clone();
    if let Some(value) = entry.desktop_entry.as_deref() {
        hints.insert(
            "desktop-entry".to_string(),
            HintValue::String(value.to_string()),
        );
    }
    if let Some(value) = entry.category.as_deref() {
        hints.insert("category".to_string(), HintValue::String(value.to_string()));
    }
    hints.insert(
        "urgency".to_string(),
        HintValue::Byte(entry.urgency.hint_byte()),
    );
    hints.insert("resident".to_string(), HintValue::Bool(entry.resident));
    hints.insert("transient".to_string(), HintValue::Bool(entry.transient));
    hints.insert(
        "suppress-sound".to_string(),
        HintValue::Bool(entry.suppress_sound),
    );
    hints.insert("x".to_string(), HintValue::Int(i64::from(entry.x)));
    hints.insert("y".to_string(), HintValue::Int(i64::from(entry.y)));
    if let Some(value) = entry.image.as_deref() {
        hints.insert(
            "image-path".to_string(),
            HintValue::String(value.to_string()),
        );
    }
    if let Some(value) = entry.sound_name.as_deref() {
        hints.insert(
            "sound-name".to_string(),
            HintValue::String(value.to_string()),
        );
    }
    if let Some(value) = entry.sound_file.as_deref() {
        hints.insert(
            "sound-file".to_string(),
            HintValue::String(value.to_string()),
        );
    }
    format_hints(&hints)
}

fn format_hint_value(key: &str, value: &HintValue) -> String {
    match value {
        HintValue::Byte(value) => format!("<byte {value}>"),
        HintValue::Int(value) if matches!(key, "x" | "y") && i32::try_from(*value).is_ok() => {
            format!("<int32 {value}>")
        }
        HintValue::Int(value) => format!("<int64 {value}>"),
        HintValue::UInt(value) => format!("<uint64 {value}>"),
        HintValue::Double(value) => format!("<{}>", format_f64(*value)),
        HintValue::Bool(value) => format!("<{value}>"),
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
        .map(|(key, value)| format!("{}: {}", g_quote(key), format_hint_value(key, value)))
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

struct RecordScalars {
    urgency: Urgency,
    image: Option<String>,
    desktop_entry: Option<String>,
    category: Option<String>,
    sound_name: Option<String>,
    sound_file: Option<String>,
    resident: bool,
    transient: bool,
    suppress_sound: bool,
    x: i32,
    y: i32,
}

fn dict_field<'a>(fields: &'a [(String, GValue)], name: &str) -> Option<&'a GValue> {
    fields.iter().find_map(|(key, value)| {
        let normalized = key.replace('-', "_");
        (normalized == name).then_some(value)
    })
}

fn dict_string(fields: &[(String, GValue)], name: &str) -> Option<String> {
    dict_field(fields, name).and_then(|value| match unwrap_variant(value.clone()) {
        GValue::String(text) => Some(text),
        _ => None,
    })
}

fn dict_i64(fields: &[(String, GValue)], name: &str) -> Option<i64> {
    dict_field(fields, name).and_then(|value| match unwrap_variant(value.clone()) {
        GValue::Int(number) => Some(number),
        GValue::UInt(number) => i64::try_from(number).ok(),
        GValue::Byte(number) => Some(i64::from(number)),
        _ => None,
    })
}

fn dict_bool(fields: &[(String, GValue)], name: &str) -> Option<bool> {
    dict_field(fields, name).and_then(|value| match unwrap_variant(value.clone()) {
        GValue::Bool(flag) => Some(flag),
        _ => None,
    })
}

fn parse_record_scalars(
    fields: &[(String, GValue)],
    hints: &BTreeMap<String, HintValue>,
) -> RecordScalars {
    let hint_string = |name: &str| {
        hints
            .get(name)
            .and_then(HintValue::as_str)
            .map(str::to_string)
    };
    let hint_int = |name: &str| hints.get(name).and_then(HintValue::as_i64);
    let hint_bool = |name: &str| hints.get(name).and_then(HintValue::as_bool);
    let urgency = dict_i64(fields, "urgency")
        .or_else(|| hint_int("urgency"))
        .or_else(|| {
            hints
                .get("urgency")
                .and_then(|value| match value.as_str()? {
                    "low" => Some(0),
                    "critical" => Some(2),
                    _ => Some(1),
                })
        })
        .map(|value| match value {
            0 => Urgency::Low,
            2 => Urgency::Critical,
            _ => Urgency::Normal,
        })
        .unwrap_or(Urgency::Normal);
    let image = dict_string(fields, "image")
        .or_else(|| dict_string(fields, "image_path"))
        .or_else(|| hint_string("image-path"))
        .filter(|s| !s.is_empty());
    let desktop_entry = dict_string(fields, "desktop_entry")
        .or_else(|| hint_string("desktop-entry"))
        .filter(|s| !s.is_empty());
    let category = dict_string(fields, "category")
        .or_else(|| hint_string("category"))
        .filter(|s| !s.is_empty());
    let sound_name = dict_string(fields, "sound_name")
        .or_else(|| hint_string("sound-name"))
        .filter(|s| !s.is_empty());
    let sound_file = dict_string(fields, "sound_file")
        .or_else(|| hint_string("sound-file"))
        .filter(|s| !s.is_empty());
    let resident = dict_bool(fields, "resident")
        .or_else(|| hint_bool("resident"))
        .unwrap_or(false);
    let transient = dict_bool(fields, "transient")
        .or_else(|| hint_bool("transient"))
        .unwrap_or(false);
    let suppress_sound = dict_bool(fields, "suppress_sound")
        .or_else(|| hint_bool("suppress-sound"))
        .unwrap_or(false);
    let x = dict_i64(fields, "x").or_else(|| hint_int("x")).unwrap_or(0) as i32;
    let y = dict_i64(fields, "y").or_else(|| hint_int("y")).unwrap_or(0) as i32;
    RecordScalars {
        urgency,
        image,
        desktop_entry,
        category,
        sound_name,
        sound_file,
        resident,
        transient,
        suppress_sound,
        x,
        y,
    }
}

fn record_from_value(value: &GValue) -> Option<NotificationEntry> {
    let GValue::Dict(fields) = value else {
        return None;
    };
    let id = dict_i64(fields, "id")?;
    if id <= 0 || id > i64::from(u32::MAX) {
        return None;
    }
    let actions = dict_field(fields, "actions")
        .map(|value| parse_actions(&unwrap_variant(value.clone())))
        .unwrap_or_default();
    let hints = dict_field(fields, "hints")
        .map(|value| parse_hints(&unwrap_variant(value.clone())))
        .unwrap_or_default();
    let scalars = parse_record_scalars(fields, &hints);
    Some(NotificationEntry {
        id: id as u32,
        app_name: dict_string(fields, "app_name").unwrap_or_default(),
        app_icon: dict_string(fields, "app_icon").unwrap_or_default(),
        desktop_entry: scalars.desktop_entry,
        summary: dict_string(fields, "summary").unwrap_or_default(),
        body: dict_string(fields, "body").unwrap_or_default(),
        urgency: scalars.urgency,
        live: true,
        time: dict_i64(fields, "time").unwrap_or(0),
        actions,
        hints,
        image: scalars.image,
        resident: scalars.resident,
        transient: scalars.transient,
        expire_timeout: dict_i64(fields, "expire_timeout")
            .or_else(|| dict_i64(fields, "expire-timeout"))
            .unwrap_or(-1) as i32,
        sender: None,
        category: scalars.category,
        sound_name: scalars.sound_name,
        sound_file: scalars.sound_file,
        suppress_sound: scalars.suppress_sound,
        x: scalars.x,
        y: scalars.y,
    })
}

fn parse_actions(value: &GValue) -> Vec<NotificationAction> {
    if let GValue::Dict(fields) = value {
        return fields
            .iter()
            .filter_map(|(id, label)| match unwrap_variant(label.clone()) {
                GValue::String(label) => Some(NotificationAction {
                    id: id.clone(),
                    label,
                }),
                _ => None,
            })
            .collect();
    }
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
            GValue::Array(items)
                if items.iter().all(|item| match item {
                    GValue::Byte(_) => true,
                    GValue::Int(value) => (0..=255).contains(value),
                    _ => false,
                }) =>
            {
                let bytes: Vec<u8> = items
                    .iter()
                    .filter_map(|item| match item {
                        GValue::Byte(byte) => Some(*byte),
                        GValue::Int(value) => u8::try_from(*value).ok(),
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

fn parse_unsigned(token: &str) -> Result<u64, ()> {
    if let Some(hex) = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).map_err(|_| ())
    } else {
        token.parse::<u64>().map_err(|_| ())
    }
}

fn parse_signed(token: &str) -> Result<i64, ()> {
    if let Some(rest) = token.strip_prefix('-') {
        parse_unsigned(rest).and_then(|value| i64::try_from(value).map(|v| -v).map_err(|_| ()))
    } else if token.starts_with("0x") || token.starts_with("0X") {
        parse_unsigned(token).and_then(|value| i64::try_from(value).map_err(|_| ()))
    } else {
        token.parse::<i64>().map_err(|_| ())
    }
}

fn parse_typed_literal(kind: Option<&str>, literal: &str) -> Result<GValue, ()> {
    match kind {
        Some("byte") => {
            let value: u8 =
                parse_unsigned(literal).and_then(|value| value.try_into().map_err(|_| ()))?;
            Ok(GValue::Byte(value))
        }
        Some("uint16" | "uint32" | "uint64" | "size") => {
            let value: u64 = parse_unsigned(literal)?;
            Ok(GValue::UInt(value))
        }
        Some("int16" | "int32" | "int64") => {
            let value: i64 = parse_signed(literal)?;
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
            if let Ok(value) = parse_signed(literal) {
                Ok(GValue::Int(value))
            } else {
                let value: u64 = parse_unsigned(literal)?;
                Ok(GValue::UInt(value))
            }
        }
    }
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
        if self.rest().is_empty() {
            return Err(());
        }
        if let Some(result) = self.parse_envelope() {
            return result;
        }
        self.parse_scalar_token()
    }

    fn parse_envelope(&mut self) -> Option<Result<GValue, ()>> {
        let rest = self.rest();
        if rest.starts_with('@') {
            self.pos += 1;
            self.consume_type();
            self.skip_ws();
            return Some(self.parse_value());
        }
        if rest.starts_with('<') {
            self.pos += 1;
            let inner = match self.parse_value() {
                Ok(value) => value,
                Err(()) => return Some(Err(())),
            };
            self.skip_ws();
            if !self.rest().starts_with('>') {
                return Some(Err(()));
            }
            self.pos += 1;
            return Some(Ok(GValue::Variant(Box::new(inner))));
        }
        if rest.starts_with('[') {
            return Some(self.parse_array());
        }
        if rest.starts_with('{') {
            return Some(self.parse_dict_or_tuple());
        }
        if rest.starts_with('(') {
            return Some(self.parse_tuple());
        }
        if rest.starts_with('\'') || rest.starts_with('"') {
            return Some(self.parse_string().map(GValue::String));
        }
        if rest.starts_with("b'") {
            self.pos += 1;
            let text = match self.parse_string() {
                Ok(text) => text,
                Err(()) => return Some(Err(())),
            };
            return Some(Ok(GValue::Bytes(text.into_bytes())));
        }
        None
    }

    fn parse_scalar_token(&mut self) -> Result<GValue, ()> {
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
        parse_typed_literal(kind, literal)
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
        let quote = self.rest().chars().next().ok_or(())?;
        if quote != '\'' && quote != '"' {
            return Err(());
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(ch) = self.rest().chars().next() {
            self.pos += ch.len_utf8();
            match ch {
                c if c == quote => return Ok(out),
                '\\' => {
                    let escaped = self.rest().chars().next().ok_or(())?;
                    self.pos += escaped.len_utf8();
                    match escaped {
                        '\'' => out.push('\''),
                        '"' => out.push('"'),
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
        assert!(text.contains("'app-name': <'Chat'>"));
        assert!(text.contains("'app-icon': <'chat'>"));
        assert!(text.contains("'expire-timeout': <int32 -1>"));
        assert!(text.contains("'actions': <{'open': 'Open'}>"));
        assert!(text.contains("'desktop-entry': <'chat.desktop'>"));
        assert!(text.contains("'image-path': <'/tmp/pic.png'>"));
        assert!(text.contains("'urgency': <byte 2>"));
        assert!(text.contains("'x': <int32 3>"));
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
        for (key, value) in &entry.hints {
            assert_eq!(parsed.hints.get(key), Some(value), "lost hint {key}");
        }
        assert_eq!(parsed.image, entry.image);
        assert_eq!(parsed.resident, entry.resident);
        assert_eq!(parsed.transient, entry.transient);
        assert_eq!(parsed.suppress_sound, entry.suppress_sound);
        assert_eq!(parsed.expire_timeout, entry.expire_timeout);
        assert_eq!(parsed.time, entry.time);
        assert_eq!(parsed.category, entry.category);
        assert_eq!(parsed.sound_name, entry.sound_name);
        assert_eq!(parsed.sound_file, entry.sound_file);
        assert_eq!((parsed.x, parsed.y), (3, 4));
        assert_eq!(format_av(std::slice::from_ref(parsed)), text);
    }

    #[test]
    fn parses_astal_notifd_serialize_layout_with_hyphen_fields_and_action_dict() {
        let text = "[<{'id': <uint32 7>, 'app-icon': <'icon'>, 'summary': <'sum'>, 'actions': <{'act': 'Label'}>, 'time': <int64 1700000000>, 'expire-timeout': <-1>, 'body': <'body'>, 'app-name': <'app'>, 'hints': <{'desktop-entry': <'entry'>, 'category': <'cat'>, 'urgency': <byte 0x02>, 'suppress-sound': <true>, 'y': <4>, 'image-path': <'img.png'>, 'resident': <true>, 'sound-name': <'sn'>, 'transient': <true>, 'sound-file': <'sf'>, 'custom': <'v'>, 'x': <3>}>}>]";
        let parsed = parse_av(text);
        assert_eq!(parsed.len(), 1);
        let entry = &parsed[0];
        assert_eq!(entry.id, 7);
        assert_eq!(entry.app_name, "app");
        assert_eq!(entry.app_icon, "icon");
        assert_eq!(entry.summary, "sum");
        assert_eq!(entry.body, "body");
        assert_eq!(entry.urgency, Urgency::Critical);
        assert_eq!(entry.desktop_entry.as_deref(), Some("entry"));
        assert_eq!(entry.category.as_deref(), Some("cat"));
        assert_eq!(entry.image.as_deref(), Some("img.png"));
        assert_eq!(entry.sound_name.as_deref(), Some("sn"));
        assert_eq!(entry.sound_file.as_deref(), Some("sf"));
        assert_eq!(
            entry.actions,
            vec![NotificationAction {
                id: "act".into(),
                label: "Label".into(),
            }]
        );
        assert!(entry.resident);
        assert!(entry.transient);
        assert!(entry.suppress_sound);
        assert_eq!((entry.x, entry.y), (3, 4));
        assert_eq!(entry.expire_timeout, -1);
        assert_eq!(entry.time, 1_700_000_000);
        assert_eq!(
            entry.hints.get("custom"),
            Some(&HintValue::String("v".into()))
        );
        let rewritten = format_av(std::slice::from_ref(entry));
        assert_eq!(parse_av(&rewritten), parsed);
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
    fn gsettings_backend_round_trips_real_keyfile_backend() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-keyfile-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("config")).unwrap();
        let backend = GsettingsPersistence {
            program: "gsettings".into(),
            env: vec![
                ("GSETTINGS_BACKEND".to_string(), "keyfile".to_string()),
                (
                    "XDG_CONFIG_HOME".to_string(),
                    dir.join("config").to_string_lossy().to_string(),
                ),
                ("HOME".to_string(), dir.to_string_lossy().to_string()),
            ],
            ..GsettingsPersistence::default()
        };
        let entry = sample();
        assert!(backend.save(std::slice::from_ref(&entry)));
        let raw_get = |dir: &std::path::Path| {
            let get = std::process::Command::new("gsettings")
                .args(["get", "io.astal.notifd", "notifications"])
                .env("GSETTINGS_BACKEND", "keyfile")
                .env("XDG_CONFIG_HOME", dir.join("config"))
                .env("HOME", dir)
                .output()
                .unwrap();
            assert!(get.status.success(), "gsettings get failed: {get:?}");
            String::from_utf8_lossy(&get.stdout).to_string()
        };
        let raw = raw_get(&dir);
        assert_eq!(parse_av(&raw).len(), 1, "raw gsettings value: {raw}");
        let loaded = backend.load();
        assert_eq!(loaded.len(), 1, "raw gsettings value: {raw}");
        assert_eq!(loaded[0].id, entry.id);
        assert_eq!(loaded[0].summary, entry.summary);
        assert_eq!(loaded[0].body, entry.body);
        assert_eq!(loaded[0].urgency, entry.urgency);
        assert_eq!(loaded[0].actions, entry.actions);
        assert_eq!(loaded[0].desktop_entry, entry.desktop_entry);
        assert_eq!(loaded[0].image, entry.image);
        assert_eq!(loaded[0].category, entry.category);
        assert_eq!(loaded[0].sound_name, entry.sound_name);
        assert_eq!((loaded[0].x, loaded[0].y), (entry.x, entry.y));
        for (key, value) in &entry.hints {
            assert_eq!(loaded[0].hints.get(key), Some(value), "lost hint {key}");
        }
        let parsed = parse_av(&raw);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].summary, entry.summary);
        assert_eq!(parsed[0].actions, entry.actions);
        assert_eq!(parsed[0].image, entry.image);
        let _ = std::fs::remove_dir_all(dir);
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
        for (key, value) in &entry.hints {
            assert_eq!(loaded[0].hints.get(key), Some(value), "lost hint {key}");
        }
        assert_eq!(loaded[0].desktop_entry, entry.desktop_entry);
        assert_eq!(loaded[0].image, entry.image);
        assert_eq!(loaded[0].category, entry.category);
        assert_eq!((loaded[0].x, loaded[0].y), (entry.x, entry.y));
        entry.id = 8;
        assert!(backend.save(&[loaded[0].clone(), entry.clone()]));
        assert_eq!(backend.load().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
