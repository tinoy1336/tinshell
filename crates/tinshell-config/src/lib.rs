//! Schema-driven app config store for tinshell v2.
//! Config files live at `~/.config/tinshell/<app>.json`. The store merges live
//! values over defaults, validates atomically, and writes only carried or set keys.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use thiserror::Error;

use tinshell_fs::write_atomic;
use tinshell_paths::Paths;

/// How an app reacts to a config change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Live,
    Baked,
    Restart,
}

/// JSON schema type names used by config schemas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ValueType {
    String,
    Integer,
    Number,
    Boolean,
    Null,
    Object,
    Array,
}

/// `additionalProperties`: false closes an object; true, absent or a schema
/// object leaves unknown child keys accepted.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum AdditionalProperties {
    Flag(bool),
    Schema(Box<Schema>),
}

impl AdditionalProperties {
    fn is_closed(&self) -> bool {
        matches!(self, AdditionalProperties::Flag(false))
    }
}

/// Draft-07 subset used by app config schemas.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schema {
    #[serde(rename = "type", default)]
    ty: Option<ValueType>,
    #[serde(rename = "enum", default)]
    enum_values: Option<Vec<Value>>,
    #[serde(default)]
    minimum: Option<f64>,
    #[serde(default)]
    maximum: Option<f64>,
    #[serde(default)]
    min_length: Option<usize>,
    #[serde(default)]
    max_length: Option<usize>,
    #[serde(default)]
    min_items: Option<usize>,
    #[serde(default)]
    max_items: Option<usize>,
    #[serde(default)]
    items: Option<Box<Schema>>,
    #[serde(default)]
    properties: BTreeMap<String, Schema>,
    #[serde(default)]
    additional_properties: Option<AdditionalProperties>,
    #[serde(rename = "x-tier", default)]
    tier: Option<Tier>,
}

impl Schema {
    /// Parse a schema from its JSON form.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// Parse a schema from a JSON value.
    pub fn from_value(value: &Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value(value.clone())
    }

    fn at(&self, path: &str) -> Option<&Schema> {
        let mut node = self;
        for segment in path.split('.') {
            node = node.properties.get(segment)?;
        }
        Some(node)
    }

    fn tier_for(&self, path: &str) -> Tier {
        let parts: Vec<&str> = path.split('.').collect();
        for end in (1..=parts.len()).rev() {
            let prefix = parts[..end].join(".");
            if let Some(node) = self.at(&prefix)
                && let Some(tier) = node.tier
            {
                return tier;
            }
        }
        self.tier.unwrap_or(Tier::Live)
    }
}

/// Config store errors.
#[derive(Debug, Error, PartialEq)]
pub enum ConfigError {
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    Write(String),
}

/// Reload failure carrying every validation message.
#[derive(Debug, Error, PartialEq)]
#[error("{message}")]
pub struct ReloadError {
    pub message: String,
    pub warnings: Vec<String>,
}

/// Result of validating several path/value pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchValidation {
    pub ok: bool,
    pub errors: Vec<String>,
}

/// One path/value pair for batch validation.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigPair {
    pub path: String,
    pub value: Value,
}

/// A loaded config store bound to one file.
#[derive(Debug, Clone)]
pub struct ConfigStore {
    path: PathBuf,
    schema: Schema,
    defaults: Value,
    live: Value,
    session_sets: BTreeSet<String>,
}

impl ConfigStore {
    /// Create a store for one config file and load it leniently.
    pub fn new(path: impl Into<PathBuf>, schema: Schema, defaults: Value) -> Self {
        let path = path.into();
        let live = initial_live(&path, &defaults);
        Self {
            path,
            schema,
            defaults,
            live,
            session_sets: BTreeSet::new(),
        }
    }

    /// Create a store for an app using the resolved config directory.
    pub fn for_app(paths: &Paths, app: &str, schema: Schema, defaults: Value) -> Self {
        Self::new(paths.config_file(app), schema, defaults)
    }

    /// File this store reads and writes.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Live config tree.
    pub fn config(&self) -> &Value {
        &self.live
    }

    /// Dotted-path read.
    pub fn get(&self, path: &str) -> Option<&Value> {
        dotted_get(&self.live, path)
    }

    /// Validate one value against the schema node at `path`.
    pub fn check_type(&self, path: &str, value: &Value) -> Option<String> {
        let Some(node) = self.schema.at(path) else {
            return Some(format!("{path}: unknown config path"));
        };
        validate(node, value, path).err()
    }

    /// Validate every pair; ok only when every path and value passes.
    pub fn validate_batch(&self, pairs: &[ConfigPair]) -> BatchValidation {
        let mut errors = Vec::new();
        for pair in pairs {
            if let Some(error) = self.check_type(&pair.path, &pair.value) {
                errors.push(error);
            }
        }
        BatchValidation {
            ok: errors.is_empty(),
            errors,
        }
    }

    /// Tier for a dotted path, using the nearest ancestor's tier.
    pub fn tier_of(&self, path: &str) -> Tier {
        self.schema.tier_for(path)
    }

    /// Clone of the shipped defaults.
    pub fn get_defaults(&self) -> Value {
        self.defaults.clone()
    }

    /// Set a dotted path on the live tree without validation or persistence.
    pub fn set_live(&mut self, path: &str, value: Value) -> bool {
        set_dotted_path(&mut self.live, path, value)
    }

    /// Remove a dotted path from the live tree.
    pub fn delete_live(&mut self, path: &str) -> bool {
        let mut parts = path.split('.');
        let Some(first) = parts.next() else {
            return false;
        };
        let mut current = &mut self.live;
        let mut part = first;
        for next in parts {
            let Some(child) = current.as_object_mut().and_then(|map| map.get_mut(part)) else {
                return false;
            };
            current = child;
            part = next;
        }
        current
            .as_object_mut()
            .is_some_and(|map| map.remove(part).is_some())
    }

    /// Replace the live tree in place.
    pub fn apply_to_live(&mut self, value: Value) {
        if let (Some(target), Some(source)) = (self.live.as_object_mut(), value.as_object()) {
            target.clear();
            for (key, child) in source {
                target.insert(key.clone(), child.clone());
            }
        } else {
            self.live = value;
        }
    }

    /// Re-read the config file and validate it atomically.
    pub fn reload(&mut self) -> Result<(), ReloadError> {
        let contents = match fs::read_to_string(&self.path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.apply_to_live(self.defaults.clone());
                return Ok(());
            }
            Err(error) => {
                return Err(ReloadError {
                    message: format!("config.json unparseable: {error}"),
                    warnings: Vec::new(),
                });
            }
        };
        let parsed: Value = serde_json::from_str(&contents).map_err(|error| ReloadError {
            message: format!("config.json unparseable: {error}"),
            warnings: Vec::new(),
        })?;
        if !parsed.is_object() {
            return Err(ReloadError {
                message: "config.json top-level must be an object".to_string(),
                warnings: Vec::new(),
            });
        }
        let mut warnings = Vec::new();
        collect_errors(&parsed, &self.schema, "", &mut warnings);
        if !warnings.is_empty() {
            return Err(ReloadError {
                message: format!("{} validation error(s)", warnings.len()),
                warnings,
            });
        }
        let mut fresh = self.defaults.clone();
        deep_merge(&mut fresh, &parsed);
        self.apply_to_live(fresh);
        Ok(())
    }

    /// Validate, set and persist one path. Rejected writes change nothing.
    pub fn set(&mut self, path: &str, value: Value) -> Result<(), ConfigError> {
        if let Some(error) = self.check_type(path, &value) {
            return Err(ConfigError::Validation(error));
        }
        self.session_sets.insert(path.to_string());
        if !self.set_live(path, value) {
            return Err(ConfigError::Validation(format!(
                "{path}: parent is not an object"
            )));
        }
        self.write_reconciled(&self.live)?;
        Ok(())
    }

    /// Write `source` reconciled against the file on disk.
    /// Keeps paths the document records plus paths this session set, in source
    /// order. Unparseable files are replaced; absent untouched files are not created.
    pub fn queue_write(&mut self, source: &Value, set_paths: &[String]) -> Result<(), ConfigError> {
        for path in set_paths {
            self.session_sets.insert(path.clone());
        }
        self.write_reconciled(source)
    }

    fn write_reconciled(&self, source: &Value) -> Result<(), ConfigError> {
        let document = read_document(&self.path);
        let absent = matches!(document, DocumentState::Absent);
        let reconciled = match document {
            DocumentState::Ok(document) => {
                reconcile_to_document(source, Some(&document), "", &self.session_sets)
            }
            DocumentState::Unparseable => source.clone(),
            DocumentState::Absent => reconcile_to_document(source, None, "", &self.session_sets),
        };
        if absent && reconciled.as_object().is_none_or(Map::is_empty) {
            return Ok(());
        }
        let mut text = serde_json::to_string_pretty(&reconciled)
            .map_err(|error| ConfigError::Write(error.to_string()))?;
        text.push('\n');
        write_atomic(&self.path, text.as_bytes())
            .map_err(|error| ConfigError::Write(error.to_string()))
    }

    /// Whole live config tree.
    pub fn all(&self) -> &Value {
        &self.live
    }
}

/// Define an app's config constants and wrappers from schema and defaults files.
/// Expands to `APP`, `SCHEMA_JSON`, `DEFAULTS_JSON`, `schema()`, `defaults()` and
/// `open(paths)`; pass `path: |paths| ...` for a non-default config path.
#[macro_export]
macro_rules! app_config {
    ($app:literal, $schema:literal, $defaults:literal) => {
        $crate::app_config!(@define $app, $schema, $defaults);

        pub fn open(paths: &tinshell_paths::Paths) -> $crate::ConfigStore {
            $crate::ConfigStore::for_app(paths, APP, schema(), defaults())
        }
    };
    ($app:literal, $schema:literal, $defaults:literal, path: $path:expr) => {
        $crate::app_config!(@define $app, $schema, $defaults);

        pub fn open(paths: &tinshell_paths::Paths) -> $crate::ConfigStore {
            $crate::ConfigStore::new(($path)(paths), schema(), defaults())
        }
    };
    (@define $app:literal, $schema:literal, $defaults:literal) => {
        pub const APP: &str = $app;
        pub const SCHEMA_JSON: &str = include_str!($schema);
        pub const DEFAULTS_JSON: &str = include_str!($defaults);

        pub fn schema() -> $crate::Schema {
            $crate::Schema::from_json(SCHEMA_JSON)
                .expect(concat!($app, " config schema parses"))
        }

        pub fn defaults() -> serde_json::Value {
            serde_json::from_str(DEFAULTS_JSON)
                .expect(concat!($app, " config defaults parse"))
        }
    };
}

fn initial_live(path: &Path, defaults: &Value) -> Value {
    let mut live = defaults.clone();
    let Ok(contents) = fs::read_to_string(path) else {
        return live;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&contents) else {
        return live;
    };
    if parsed.is_object() {
        deep_merge(&mut live, &parsed);
    }
    live
}

/// Deep-merge JSON values. Null members are skipped; objects merge recursively
/// and arrays or primitives replace the target.
pub fn deep_merge(target: &mut Value, source: &Value) {
    if let (Some(target_map), Some(source_map)) = (target.as_object_mut(), source.as_object()) {
        for (key, value) in source_map {
            if value.is_null() {
                continue;
            }
            if value.is_object() {
                let child = target_map
                    .entry(key.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !child.is_object() {
                    *child = Value::Object(Map::new());
                }
                deep_merge(child, value);
            } else {
                target_map.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Dotted-path read on a JSON value.
pub fn dotted_get<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = root;
    for part in path.split('.') {
        current = current.as_object()?.get(part)?;
    }
    Some(current)
}

/// Dotted-path set creating intermediate objects. Returns false when an
/// intermediate is a non-object value other than null.
pub fn set_dotted_path(root: &mut Value, path: &str, value: Value) -> bool {
    let mut parts = path.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let mut current = root;
    let mut part = first;
    for next in parts {
        let Some(map) = current.as_object_mut() else {
            return false;
        };
        let entry = map
            .entry(part.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if entry.is_null() {
            *entry = Value::Object(Map::new());
        } else if !entry.is_object() {
            return false;
        }
        current = entry;
        part = next;
    }
    let Some(map) = current.as_object_mut() else {
        return false;
    };
    map.insert(part.to_string(), value);
    true
}

fn type_matches(ty: ValueType, value: &Value) -> bool {
    match ty {
        ValueType::Object => value.is_object(),
        ValueType::Array => value.is_array(),
        ValueType::String => value.is_string(),
        ValueType::Integer => match value {
            Value::Number(number) => {
                number
                    .as_i64()
                    .or_else(|| number.as_u64().and_then(|n| i64::try_from(n).ok()))
                    .is_some()
                    || number
                        .as_f64()
                        .is_some_and(|n| n.is_finite() && n.fract() == 0.0)
            }
            _ => false,
        },
        ValueType::Number => value.is_number(),
        ValueType::Boolean => value.is_boolean(),
        ValueType::Null => value.is_null(),
    }
}

fn value_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn validate(node: &Schema, value: &Value, path: &str) -> Result<(), String> {
    validate_type(node, value, path)?;
    validate_enum(node, value, path)?;
    validate_number(node, value, path)?;
    validate_string(node, value, path)?;
    validate_array(node, value, path)?;
    validate_object(node, value, path)
}

fn validate_type(node: &Schema, value: &Value, path: &str) -> Result<(), String> {
    if let Some(ty) = node.ty
        && !type_matches(ty, value)
    {
        return Err(format!(
            "{path}: expected {}, got {}",
            type_name(ty),
            value_type_name(value)
        ));
    }
    Ok(())
}

fn validate_enum(node: &Schema, value: &Value, path: &str) -> Result<(), String> {
    if let Some(values) = &node.enum_values
        && !values.iter().any(|candidate| candidate == value)
    {
        let rendered: Vec<String> = values.iter().map(|v| v.to_string()).collect();
        return Err(format!(
            "{path}: value {} not in enum [{}]",
            value,
            rendered.join(", ")
        ));
    }
    Ok(())
}

fn validate_number(node: &Schema, value: &Value, path: &str) -> Result<(), String> {
    let Value::Number(number) = value else {
        return Ok(());
    };
    let numeric = number.as_f64().unwrap_or(f64::NAN);
    if let Some(minimum) = node.minimum
        && numeric < minimum
    {
        return Err(format!("{path}: expected >= {minimum}, got {numeric}"));
    }
    if let Some(maximum) = node.maximum
        && numeric > maximum
    {
        return Err(format!("{path}: expected <= {maximum}, got {numeric}"));
    }
    Ok(())
}

fn validate_string(node: &Schema, value: &Value, path: &str) -> Result<(), String> {
    let Value::String(text) = value else {
        return Ok(());
    };
    let length = text.chars().count();
    if let Some(minimum) = node.min_length
        && length < minimum
    {
        return Err(format!(
            "{path}: expected length >= {minimum}, got {length}"
        ));
    }
    if let Some(maximum) = node.max_length
        && length > maximum
    {
        return Err(format!(
            "{path}: expected length <= {maximum}, got {length}"
        ));
    }
    Ok(())
}

fn validate_array(node: &Schema, value: &Value, path: &str) -> Result<(), String> {
    let Value::Array(items) = value else {
        return Ok(());
    };
    if let Some(minimum) = node.min_items
        && items.len() < minimum
    {
        return Err(format!(
            "{path}: expected at least {minimum} items, got {}",
            items.len()
        ));
    }
    if let Some(maximum) = node.max_items
        && items.len() > maximum
    {
        return Err(format!(
            "{path}: expected at most {maximum} items, got {}",
            items.len()
        ));
    }
    if let Some(item_schema) = &node.items {
        for (index, item) in items.iter().enumerate() {
            validate(item_schema, item, &format!("{path}[{index}]"))?;
        }
    }
    Ok(())
}

fn validate_object(node: &Schema, value: &Value, path: &str) -> Result<(), String> {
    let Some(map) = value.as_object() else {
        return Ok(());
    };
    for (key, child) in map {
        match node.properties.get(key) {
            Some(child_schema) => validate(child_schema, child, &format!("{path}.{key}"))?,
            None => {
                if node
                    .additional_properties
                    .as_ref()
                    .is_some_and(AdditionalProperties::is_closed)
                {
                    return Err(format!("{path}.{key}: additional property not allowed"));
                }
            }
        }
    }
    Ok(())
}

fn collect_errors(value: &Value, node: &Schema, path: &str, errors: &mut Vec<String>) {
    if node.ty == Some(ValueType::Object)
        && let Value::Object(map) = value
    {
        for (key, child) in map {
            let child_path = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            match node.properties.get(key) {
                Some(child_schema) => collect_errors(child, child_schema, &child_path, errors),
                None => {
                    if node
                        .additional_properties
                        .as_ref()
                        .is_some_and(AdditionalProperties::is_closed)
                    {
                        errors.push(format!("{child_path}: unknown property"));
                    }
                }
            }
        }
        return;
    }
    if let Err(error) = validate(node, value, path) {
        errors.push(error);
    }
}

fn type_name(ty: ValueType) -> &'static str {
    match ty {
        ValueType::String => "string",
        ValueType::Integer => "integer",
        ValueType::Number => "number",
        ValueType::Boolean => "boolean",
        ValueType::Null => "null",
        ValueType::Object => "object",
        ValueType::Array => "array",
    }
}

enum DocumentState {
    Absent,
    Unparseable,
    Ok(Value),
}

fn read_document(path: &Path) -> DocumentState {
    let Ok(contents) = fs::read_to_string(path) else {
        return DocumentState::Absent;
    };
    match serde_json::from_str::<Value>(&contents) {
        Ok(value) => DocumentState::Ok(value),
        Err(_) => DocumentState::Unparseable,
    }
}

fn reconcile_to_document(
    source: &Value,
    document: Option<&Value>,
    prefix: &str,
    session_sets: &BTreeSet<String>,
) -> Value {
    let mut out = Map::new();
    let Some(source_map) = source.as_object() else {
        return source.clone();
    };
    for (key, value) in source_map {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        let documented_value = document
            .and_then(Value::as_object)
            .and_then(|map| map.get(key));
        let documented = documented_value.is_some();
        let touched = session_sets.contains(&path);
        if value.is_object() {
            let kept = reconcile_to_document(value, documented_value, &path, session_sets);
            if touched {
                out.insert(key.clone(), value.clone());
            } else if kept.as_object().is_some_and(|map| !map.is_empty()) {
                out.insert(key.clone(), kept);
            }
            continue;
        }
        if documented || touched {
            out.insert(key.clone(), value.clone());
        }
    }
    Value::Object(out)
}

/// Coerce a CLI string to the existing field's type.
pub fn coerce_value(existing: Option<&Value>, raw: &str) -> Value {
    match existing {
        Some(Value::Number(_)) => {
            if let Ok(integer) = raw.parse::<i64>() {
                Value::Number(Number::from(integer))
            } else if let Ok(float) = raw.parse::<f64>()
                && !float.is_nan()
            {
                Value::Number(Number::from_f64(float).unwrap_or_else(|| Number::from(0)))
            } else {
                Value::String(raw.to_string())
            }
        }
        Some(Value::Bool(_)) => Value::Bool(raw == "true" || raw == "1"),
        _ => Value::String(raw.to_string()),
    }
}

/// Coerce a CLI string for array-valued fields: a JSON array argument parses
/// and anything else falls back to the raw string.
pub fn coerce_array_aware_value(existing: Option<&Value>, raw: &str) -> Value {
    if existing.is_some_and(Value::is_array)
        && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw)
    {
        return Value::Array(items);
    }
    coerce_value(existing, raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_path(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir()
            .join(format!("tinshell-config-test-{}-{n}", std::process::id()))
            .join(name)
    }

    fn dock_schema() -> Schema {
        Schema::from_value(&json!({
            "type": "object",
            "additionalProperties": false,
            "x-tier": "live",
            "properties": {
                "appearance": {
                    "type": "object",
                    "properties": {
                        "alpha": {"type": "number", "minimum": 0, "maximum": 1},
                        "colour": {"type": "string"},
                        "mode": {"type": "string", "enum": ["auto", "show", "hide"]},
                        "count": {"type": "integer", "minimum": 1},
                        "tags": {"type": "array", "items": {"type": "string"}, "maxItems": 2}
                    }
                },
                "timing": {
                    "type": "object",
                    "x-tier": "restart",
                    "properties": {
                        "clockTickMs": {"type": "number", "x-tier": "live"}
                    }
                }
            }
        }))
        .unwrap()
    }

    #[test]
    fn lenient_initial_load_merges_defaults_and_ignores_nulls() {
        let path = temp_path("initial/dock.json");
        write_atomic(
            &path,
            br#"{"appearance":{"alpha":0.25,"colour":null},"extra":1}"#,
        )
        .unwrap();
        let defaults =
            json!({"appearance":{"alpha":0.5,"colour":"#fff"},"timing":{"clockTickMs":250}});
        let store = ConfigStore::new(&path, dock_schema(), defaults);
        assert_eq!(store.get("appearance.alpha"), Some(&json!(0.25)));
        assert_eq!(store.get("appearance.colour"), Some(&json!("#fff")));
        assert_eq!(store.get("extra"), Some(&json!(1)));
        assert_eq!(store.get("timing.clockTickMs"), Some(&json!(250)));
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn reload_rejects_unknown_root_key_and_leaves_live_untouched() {
        let path = temp_path("closed/dock.json");
        let defaults = json!({"appearance":{"alpha":0.5}});
        let mut store = ConfigStore::new(&path, dock_schema(), defaults);
        store.set("appearance.alpha", json!(0.75)).unwrap();
        write_atomic(&path, br#"{"appearance":{"alpha":0.2},"bogus":true}"#).unwrap();
        let error = store.reload().unwrap_err();
        assert_eq!(error.message, "1 validation error(s)");
        assert_eq!(error.warnings, vec!["bogus: unknown property"]);
        assert_eq!(store.get("appearance.alpha"), Some(&json!(0.75)));
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn open_root_accepts_unknown_keys_on_reload() {
        let path = temp_path("open/notes.json");
        write_atomic(&path, br#"{"appearance":{"fontSize":14},"custom":{"x":1}}"#).unwrap();
        let schema = Schema::from_value(&json!({
            "type": "object",
            "properties": {"appearance": {"type": "object", "properties": {"fontSize": {"type": "number"}}}}
        }))
        .unwrap();
        let mut store = ConfigStore::new(&path, schema, json!({"appearance":{"fontSize":12}}));
        store.reload().unwrap();
        assert_eq!(store.get("custom.x"), Some(&json!(1)));
        assert_eq!(store.get("appearance.fontSize"), Some(&json!(14)));
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn closed_set_rejects_unknown_path_and_invalid_value() {
        let path = temp_path("validate/dock.json");
        let mut store = ConfigStore::new(&path, dock_schema(), json!({"appearance":{"alpha":0.5}}));
        assert_eq!(
            store.set("dnd.enabled", json!(true)),
            Err(ConfigError::Validation(
                "dnd.enabled: unknown config path".to_string()
            ))
        );
        assert_eq!(
            store.set("appearance.alpha", json!(1.5)),
            Err(ConfigError::Validation(
                "appearance.alpha: expected <= 1, got 1.5".to_string()
            ))
        );
        assert_eq!(
            store.set("appearance.mode", json!("bad")),
            Err(ConfigError::Validation(
                "appearance.mode: value \"bad\" not in enum [\"auto\", \"show\", \"hide\"]"
                    .to_string()
            ))
        );
        assert_eq!(
            store.set("appearance.tags", json!(["a", "b", "c"])),
            Err(ConfigError::Validation(
                "appearance.tags: expected at most 2 items, got 3".to_string()
            ))
        );
        assert_eq!(store.get("appearance.alpha"), Some(&json!(0.5)));
        assert!(!path.exists());
    }

    #[test]
    fn save_writes_only_documented_and_session_set_keys() {
        let path = temp_path("reconcile/dock.json");
        write_atomic(&path, br#"{"appearance":{"alpha":0.5}}"#).unwrap();
        let defaults = json!({
            "appearance": {"alpha": 0.5, "colour": "#fff"},
            "timing": {"clockTickMs": 250}
        });
        let mut store = ConfigStore::new(&path, dock_schema(), defaults);
        store.set("appearance.alpha", json!(0.75)).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"appearance\": {\n    \"alpha\": 0.75\n  }\n}\n"
        );
        store.set("timing.clockTickMs", json!(100)).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"appearance\": {\n    \"alpha\": 0.75\n  },\n  \"timing\": {\n    \"clockTickMs\": 100\n  }\n}\n"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn touched_object_writes_whole_subtree() {
        let path = temp_path("touched/dock.json");
        let defaults = json!({"appearance": {"alpha": 0.5, "colour": "#fff"}});
        let mut store = ConfigStore::new(&path, dock_schema(), defaults);
        store
            .set("appearance", json!({"alpha": 0.4, "colour": "#000"}))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&fs::read_to_string(&path).unwrap()).unwrap(),
            json!({"appearance": {"alpha": 0.4, "colour": "#000"}})
        );
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn absent_file_stays_absent_until_a_write_touches_a_path() {
        let path = temp_path("absent/dock.json");
        let mut store =
            ConfigStore::new(&path, dock_schema(), json!({"appearance": {"alpha": 0.5}}));
        let source = store.config().clone();
        store.queue_write(&source, &[]).unwrap();
        assert!(!path.exists());
        store.set("appearance.alpha", json!(0.25)).unwrap();
        assert!(path.exists());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"appearance\": {\n    \"alpha\": 0.25\n  }\n}\n"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn unparseable_file_is_replaced_by_live_tree() {
        let path = temp_path("corrupt/dock.json");
        write_atomic(&path, b"{not json").unwrap();
        let mut store =
            ConfigStore::new(&path, dock_schema(), json!({"appearance": {"alpha": 0.5}}));
        store.set("appearance.alpha", json!(0.6)).unwrap();
        let written: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written, json!({"appearance": {"alpha": 0.6}}));
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn delete_live_and_queue_write_prunes_legacy_key() {
        let path = temp_path("prune/dock.json");
        write_atomic(
            &path,
            br#"{"layout":{"position":"left-top","x":1},"appearance":{"alpha":0.5}}"#,
        )
        .unwrap();
        let schema = Schema::from_value(&json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "layout": {"type": "object", "properties": {"x": {"type": "number"}}},
                "appearance": {"type": "object", "properties": {"alpha": {"type": "number"}}}
            }
        }))
        .unwrap();
        let mut store = ConfigStore::new(
            &path,
            schema,
            json!({"layout": {"x": 1}, "appearance": {"alpha": 0.5}}),
        );
        assert_eq!(store.get("layout.position"), Some(&json!("left-top")));
        assert!(store.delete_live("layout.position"));
        let mut clone = store.config().clone();
        assert!(set_dotted_path(&mut clone, "layout.x", json!(2)));
        store.apply_to_live(clone.clone());
        store.queue_write(&clone, &[]).unwrap();
        let written: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"layout": {"x": 2}, "appearance": {"alpha": 0.5}})
        );
        assert!(store.reload().is_ok());
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn tier_falls_back_to_nearest_ancestor_and_root() {
        let path = temp_path("tier/dock.json");
        let store = ConfigStore::new(&path, dock_schema(), json!({}));
        assert_eq!(store.tier_of("timing.clockTickMs"), Tier::Live);
        assert_eq!(store.tier_of("timing.other"), Tier::Restart);
        assert_eq!(store.tier_of("appearance.alpha"), Tier::Live);
        assert_eq!(store.tier_of("unknown"), Tier::Live);

        let root_baked = Schema::from_value(&json!({"type": "object", "x-tier": "baked"})).unwrap();
        let store = ConfigStore::new(&path, root_baked, json!({}));
        assert_eq!(store.tier_of("anything"), Tier::Baked);
    }

    #[test]
    fn batch_validation_reports_every_error() {
        let path = temp_path("batch/dock.json");
        let store = ConfigStore::new(&path, dock_schema(), json!({}));
        let report = store.validate_batch(&[
            ConfigPair {
                path: "appearance.alpha".to_string(),
                value: json!(0.5),
            },
            ConfigPair {
                path: "appearance.count".to_string(),
                value: json!(0),
            },
            ConfigPair {
                path: "missing".to_string(),
                value: json!(true),
            },
        ]);
        assert!(!report.ok);
        assert_eq!(
            report.errors,
            vec![
                "appearance.count: expected >= 1, got 0".to_string(),
                "missing: unknown config path".to_string()
            ]
        );
    }

    #[test]
    fn dotted_path_helpers_handle_edge_inputs_without_panicking() {
        let mut root = json!({"a": {"b": 1}, "scalar": 2, "empty": null});
        assert!(set_dotted_path(&mut root, "a.b", json!(3)));
        assert_eq!(root["a"]["b"], json!(3));
        assert!(set_dotted_path(&mut root, "empty.child", json!(true)));
        assert_eq!(root["empty"]["child"], json!(true));
        assert!(set_dotted_path(&mut root, "new.child", json!(4)));
        assert_eq!(root["new"]["child"], json!(4));
        assert!(!set_dotted_path(&mut root, "scalar.child", json!(1)));
        assert!(!set_dotted_path(&mut root, "a.b.child", json!(1)));
        assert_eq!(root["scalar"], json!(2));
        assert_eq!(root["a"]["b"], json!(3));
        let mut array_root = json!([1]);
        assert!(!set_dotted_path(&mut array_root, "x", json!(1)));
    }

    #[test]
    fn delete_live_handles_missing_and_non_object_segments() {
        let path = temp_path("delete-edge/dock.json");
        let mut store = ConfigStore::new(
            &path,
            dock_schema(),
            json!({"appearance": {"alpha": 0.5}, "scalar": 2}),
        );
        assert!(store.delete_live("appearance.alpha"));
        assert!(!store.delete_live("appearance.alpha"));
        assert!(!store.delete_live("missing.path"));
        assert!(!store.delete_live("scalar.child"));
        assert!(!store.delete_live("appearance.alpha.deep"));
        assert_eq!(store.get("scalar"), Some(&json!(2)));
    }

    #[test]
    fn schema_from_json_rejects_malformed_schema() {
        assert!(Schema::from_json("{not json").is_err());
        assert!(Schema::from_value(&json!({"type": "not-a-type"})).is_err());
    }

    #[test]
    fn coercion_follows_existing_type() {
        assert_eq!(coerce_value(Some(&json!(12)), "42"), json!(42));
        assert_eq!(coerce_value(Some(&json!(12.5)), "42.5"), json!(42.5));
        assert_eq!(coerce_value(Some(&json!(12)), "nope"), json!("nope"));
        assert_eq!(coerce_value(Some(&json!(true)), "1"), json!(true));
        assert_eq!(coerce_value(Some(&json!(true)), "false"), json!(false));
        assert_eq!(coerce_value(Some(&json!("x")), "1"), json!("1"));
        assert_eq!(
            coerce_array_aware_value(Some(&json!(["a"])), "[\"x\",\"y\"]"),
            json!(["x", "y"])
        );
        assert_eq!(
            coerce_array_aware_value(Some(&json!(["a"])), "not-json"),
            json!("not-json")
        );
        assert_eq!(coerce_array_aware_value(Some(&json!(3)), "4"), json!(4));
    }
}
