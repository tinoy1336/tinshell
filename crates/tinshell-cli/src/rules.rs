//! Hyprland rule and bind fragment generator.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

const PLACEHOLDER: &str = "00-placeholder.lua";
const ORDER_NOTE: &[&str] = &[
    "-- The compositor config requires this directory with a wildcard require.",
    "-- Files load in filename order and a later window rule overrides an earlier",
    "-- one for the same key.",
];
const BIND_NOTE: &[&str] = &[
    "-- A keybind is selected by modifier and key, not by declaration order.",
    "-- The check rejects a key declared twice.",
];
const START_NOTE: &[&str] =
    &["-- Commands run from the compositor start hook, not while the config loads."];

fn usage() -> &'static str {
    "usage: tinshell-rules <generate|check> [--target DIR] [--data PATH]"
}

fn lua_string(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn lua_value(value: &Value) -> String {
    match value {
        Value::Bool(flag) => flag.to_string(),
        Value::String(text) => lua_string(text),
        other => other.to_string(),
    }
}

fn regex_escape(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if !ch.is_ascii_alphanumeric() && ch != '_' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn render_match(rule: &Value) -> Result<String, String> {
    let mut parts = Vec::new();
    if let Some(namespace) = rule
        .get("match")
        .and_then(Value::as_object)
        .and_then(|object| object.get("namespace"))
    {
        let namespace = namespace
            .as_str()
            .ok_or_else(|| "rule namespace is not a string".to_string())?;
        parts.push(format!("namespace = {}", lua_string(namespace)));
    } else if let Some(title) = rule.get("title_pattern") {
        let title = title
            .as_str()
            .ok_or_else(|| "rule title_pattern is not a string".to_string())?;
        parts.push(format!("title = {}", lua_string(title)));
    } else if let Some(app_id) = rule.get("app_id") {
        let app_id = app_id
            .as_str()
            .ok_or_else(|| "rule app_id is not a string".to_string())?;
        let pattern = format!("^({})$", regex_escape(app_id));
        parts.push(format!("class = {}", lua_string(&pattern)));
    } else if let Some(class_literal) = rule.get("class_literal") {
        let class_literal = class_literal
            .as_str()
            .ok_or_else(|| "rule class_literal is not a string".to_string())?;
        let pattern = format!("^({})$", regex_escape(class_literal));
        parts.push(format!("class = {}", lua_string(&pattern)));
    } else {
        let name = rule.get("name").and_then(Value::as_str).unwrap_or("?");
        return Err(format!("rule {name}: no match selector"));
    }
    Ok("{ ".to_string() + &parts.join(", ") + " }")
}

fn render_layer_rule(rule: &Value) -> Result<String, String> {
    let mut parts = vec![format!("match = {}", render_match(rule)?)];
    for key in ["blur", "ignore_alpha", "no_anim"] {
        if let Some(value) = rule.get(key) {
            parts.push(format!("{key} = {}", lua_value(value)));
        }
    }
    Ok("hl.layer_rule({ ".to_string() + &parts.join(", ") + " })")
}

fn render_window_rule(rule: &Value) -> Result<String, String> {
    let name = rule
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "rule name missing".to_string())?;
    let mut parts = vec![
        format!("name = {}", lua_string(name)),
        format!("match = {}", render_match(rule)?),
    ];
    if let Some(value) = rule.get("float") {
        parts.push(format!("float = {}", lua_value(value)));
    }
    if let Some(size) = rule.get("size") {
        let app = size
            .get("app")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("rule {name}: size app missing"))?;
        parts.push(format!("size = {{ {app}W, {app}H }}"));
    }
    if let Some(move_value) = rule.get("move") {
        let x = move_value
            .get("x")
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("rule {name}: move x invalid"))?;
        let y = move_value
            .get("y")
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("rule {name}: move y invalid"))?;
        parts.push(format!("move = {{ {x}, {y} }}"));
    }
    Ok("hl.window_rule({ ".to_string() + &parts.join(", ") + " })")
}

fn map_size_reader() -> Vec<&'static str> {
    vec![
        "local function configMapSize(app, fallbackW, fallbackH)",
        "    local home = os.getenv(\"HOME\") or \"\"",
        "    local path = home .. \"/.config/tinshell/\" .. app .. \".json\"",
        "    local f = io.open(path, \"r\")",
        "    if f then",
        "        local s = f:read(\"*a\")",
        "        f:close()",
        "        local w = tonumber(s:match('\"width\"%s*:%s*(%d+)')) or",
        "            tonumber(s:match('\"defaultWidth\"%s*:%s*(%d+)'))",
        "        local h = tonumber(s:match('\"height\"%s*:%s*(%d+)')) or",
        "            tonumber(s:match('\"defaultHeight\"%s*:%s*(%d+)'))",
        "        if w and h then return w, h end",
        "    end",
        "    return fallbackW, fallbackH",
        "end",
    ]
}

fn comment_lines(text: &str, indent: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > 82 {
            lines.push(format!("{indent}-- {current}"));
            current = word.to_string();
        } else if current.is_empty() {
            current = word.to_string();
        } else {
            current.push(' ');
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(format!("{indent}-- {current}"));
    }
    lines
}

fn render_header(owner: &Value) -> Vec<String> {
    let mut lines = vec![
        "-- Generated by scripts/gen-hypr-rules.py. Do not edit.".to_string(),
        "-- Source: scripts/hypr-rules.json.".to_string(),
    ];
    if let Some(identity) = owner.get("identity").and_then(Value::as_str)
        && !identity.is_empty()
    {
        lines.push(format!("-- Identity: {identity}."));
    }
    lines.push("-- Check with scripts/check-hypr-rules.sh.".to_string());
    lines.push("--".to_string());
    lines.extend(ORDER_NOTE.iter().map(|line| (*line).to_string()));
    if owner
        .get("bind")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
    {
        lines.extend(BIND_NOTE.iter().map(|line| (*line).to_string()));
    }
    if owner
        .get("start")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
    {
        lines.extend(START_NOTE.iter().map(|line| (*line).to_string()));
    }
    lines
}

fn render_bind(entry: &Value) -> Result<String, String> {
    let keys = entry
        .get("keys")
        .and_then(Value::as_str)
        .ok_or_else(|| "bind keys missing".to_string())?;
    let action = if let Some(dispatch) = entry.get("dispatch") {
        let workspace = dispatch
            .get("workspace")
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("bind {keys} needs an integer workspace"))?;
        let kind = dispatch.get("kind").and_then(Value::as_str).unwrap_or("");
        if kind == "focus" {
            format!("hl.dsp.focus({{ workspace = {workspace} }})")
        } else {
            format!("hl.dsp.window.move({{ workspace = {workspace} }})")
        }
    } else {
        let cmd = entry
            .get("cmd")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("bind {keys} has no cmd"))?;
        format!("hl.dsp.exec_cmd(bin .. \"/\" .. {})", lua_string(cmd))
    };
    let mut opts = String::new();
    if let Some(opts_value) = entry.get("opts").and_then(Value::as_object) {
        let mut parts = Vec::new();
        for key in ["locked", "repeating", "mouse"] {
            if let Some(value) = opts_value.get(key) {
                parts.push(format!("{key} = {}", lua_value(value)));
            }
        }
        if !parts.is_empty() {
            opts = ", { ".to_string() + &parts.join(", ") + " }";
        }
    }
    Ok(format!("hl.bind({}, {action}{opts})", lua_string(keys)))
}

fn render_owner(owner: &Value, order: i64) -> Result<(String, String), String> {
    let owner_name = owner
        .get("owner")
        .and_then(Value::as_str)
        .ok_or_else(|| "owner name missing".to_string())?;
    let name = format!("{order:03}-{owner_name}.lua");
    let mut lines = render_header(owner);
    lines.push(String::new());
    if let Some(note) = owner.get("note").and_then(Value::as_str)
        && !note.is_empty()
    {
        lines.extend(comment_lines(note, ""));
        lines.push(String::new());
    }
    let mut sizes: Vec<(String, (i64, i64))> = Vec::new();
    if let Some(windows) = owner.get("window").and_then(Value::as_array) {
        for rule in windows {
            if let Some(size) = rule.get("size") {
                let app = size
                    .get("app")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "size app missing".to_string())?;
                let fallback = size
                    .get("fallback")
                    .and_then(Value::as_array)
                    .filter(|items| items.len() == 2)
                    .ok_or_else(|| format!("invalid size on rule {app}"))?;
                let width = fallback[0]
                    .as_i64()
                    .ok_or_else(|| "size width must be an integer".to_string())?;
                let height = fallback[1]
                    .as_i64()
                    .ok_or_else(|| "size height must be an integer".to_string())?;
                if let Some(slot) = sizes.iter_mut().find(|(existing, _)| existing == app) {
                    slot.1 = (width, height);
                } else {
                    sizes.push((app.to_string(), (width, height)));
                }
            }
        }
    }
    if !sizes.is_empty() {
        lines.extend(map_size_reader().iter().map(|line| (*line).to_string()));
        lines.push(String::new());
        for (app, (width, height)) in &sizes {
            lines.push(format!(
                "local {app}W, {app}H = configMapSize({}, {width}, {height})",
                lua_string(app)
            ));
        }
        lines.push(String::new());
    }
    if let Some(layers) = owner.get("layer").and_then(Value::as_array) {
        for rule in layers {
            lines.push(render_layer_rule(rule)?);
            lines.push(String::new());
        }
    }
    if let Some(windows) = owner.get("window").and_then(Value::as_array) {
        for rule in windows {
            lines.push(render_window_rule(rule)?);
            lines.push(String::new());
        }
    }
    let binds = owner
        .get("bind")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !binds.is_empty() {
        if binds.iter().any(|entry| entry.get("cmd").is_some()) {
            lines.push("local bin = (os.getenv(\"HOME\") or \"\") .. \"/.local/bin\"".to_string());
            lines.push(String::new());
        }
        for entry in &binds {
            if let Some(note) = entry.get("note").and_then(Value::as_str)
                && !note.is_empty()
            {
                lines.extend(comment_lines(note, ""));
            }
            lines.push(render_bind(entry)?);
            lines.push(String::new());
        }
    }
    let starts = owner
        .get("start")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !starts.is_empty() {
        lines.push("hl.on(\"hyprland.start\", function()".to_string());
        for entry in &starts {
            if let Some(note) = entry.get("note").and_then(Value::as_str)
                && !note.is_empty()
            {
                lines.extend(comment_lines(note, "    "));
            }
            let cmd = entry
                .get("cmd")
                .and_then(Value::as_str)
                .ok_or_else(|| "start entry has empty cmd".to_string())?;
            lines.push(format!("    hl.exec_cmd({})", lua_string(cmd)));
        }
        lines.push("end)".to_string());
        lines.push(String::new());
    }
    Ok((name, lines.join("\n") + "\n"))
}

fn placeholder_fragment() -> (String, String) {
    let lines = [
        "-- Generated by scripts/gen-hypr-rules.py. Do not edit.",
        "--",
        "-- Keeps the compositor's wildcard require matching while the directory",
        "-- holds no other fragment. This file registers no rule.",
        "",
    ];
    (PLACEHOLDER.to_string(), lines.join("\n"))
}

fn validate_owner(owner: &Value) -> Result<(), String> {
    let owner_name = owner
        .get("owner")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "owner name missing".to_string())?;
    let mut names = BTreeSet::new();
    if let Some(windows) = owner.get("window").and_then(Value::as_array) {
        for rule in windows {
            let name = rule
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| format!("{owner_name}: window rule name missing"))?;
            if !names.insert(name.to_string()) {
                return Err(format!("{owner_name}: duplicate window rule name {name}"));
            }
            if let Some(size) = rule.get("size") {
                let valid_app = size
                    .get("app")
                    .and_then(Value::as_str)
                    .is_some_and(|app| !app.is_empty());
                let valid_fallback = size
                    .get("fallback")
                    .and_then(Value::as_array)
                    .is_some_and(|items| items.len() == 2);
                if !valid_app || !valid_fallback {
                    return Err(format!("{owner_name}: invalid size on rule {name}"));
                }
            }
            if let Some(move_value) = rule.get("move") {
                let valid = ["x", "y"]
                    .iter()
                    .all(|key| move_value.get(*key).and_then(Value::as_i64).is_some());
                if !valid {
                    return Err(format!("{owner_name}: invalid move on rule {name}"));
                }
            }
        }
    }
    let binds = owner
        .get("bind")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut keys_seen = BTreeSet::new();
    for entry in &binds {
        let keys = entry
            .get("keys")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if keys.trim().is_empty() {
            return Err(format!("{owner_name}: bind has no keys"));
        }
        let normalized = normalize_keys(&keys);
        if !keys_seen.insert(normalized) {
            return Err(format!("{owner_name}: duplicate bind {keys}"));
        }
        let has_cmd = entry.get("cmd").is_some();
        let has_dispatch = entry.get("dispatch").is_some();
        if has_cmd == has_dispatch {
            return Err(format!(
                "{owner_name}: bind {keys} needs exactly one of cmd or dispatch"
            ));
        }
        if has_cmd {
            let cmd = entry.get("cmd").and_then(Value::as_str).unwrap_or("");
            if cmd.trim().is_empty() {
                return Err(format!("{owner_name}: bind {keys} has empty cmd"));
            }
            if cmd.contains("hl.dsp.") {
                return Err(format!(
                    "{owner_name}: bind {keys} cmd contains a Lua dispatcher"
                ));
            }
        } else if let Some(dispatch) = entry.get("dispatch") {
            let kind = dispatch.get("kind").and_then(Value::as_str).unwrap_or("");
            if !matches!(kind, "focus" | "move") {
                return Err(format!(
                    "{owner_name}: bind {keys} has invalid dispatch kind"
                ));
            }
            if dispatch.get("workspace").and_then(Value::as_i64).is_none() {
                return Err(format!(
                    "{owner_name}: bind {keys} needs an integer workspace"
                ));
            }
        }
    }
    if let Some(starts) = owner.get("start").and_then(Value::as_array) {
        for entry in starts {
            let cmd = entry.get("cmd").and_then(Value::as_str).unwrap_or("");
            if cmd.trim().is_empty() {
                return Err(format!("{owner_name}: start entry has empty cmd"));
            }
        }
    }
    Ok(())
}

fn normalize_keys(keys: &str) -> String {
    let mut parts: Vec<String> = keys
        .split('+')
        .map(|part| part.trim().to_uppercase())
        .collect();
    parts.sort();
    parts.join("+")
}

struct RulesData {
    order: BTreeMap<String, i64>,
    owners: Vec<Value>,
}

fn load_data(path: &Path) -> Result<RulesData, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let data: Value =
        serde_json::from_str(&text).map_err(|error| format!("invalid JSON: {error}"))?;
    let order_object = data
        .get("order")
        .and_then(Value::as_object)
        .ok_or_else(|| "data must carry order and owners".to_string())?;
    let owners = data
        .get("owners")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "data must carry order and owners".to_string())?;
    let mut order = BTreeMap::new();
    for (name, value) in order_object {
        let number = value
            .as_i64()
            .ok_or_else(|| format!("invalid order for {name}"))?;
        order.insert(name.clone(), number);
    }
    let mut seen = BTreeSet::new();
    let mut orders = BTreeSet::new();
    for owner in &owners {
        validate_owner(owner)?;
        let name = owner
            .get("owner")
            .and_then(Value::as_str)
            .ok_or_else(|| "owner name missing".to_string())?;
        if !seen.insert(name.to_string()) {
            return Err(format!("duplicate owner {name}"));
        }
        let Some(number) = order.get(name).copied() else {
            return Err(format!("no order for owner {name}"));
        };
        if !(0..=999).contains(&number) {
            return Err(format!("invalid order for {name}"));
        }
        if !orders.insert(number) {
            return Err(format!("duplicate order {number}"));
        }
    }
    let strays: Vec<String> = order
        .keys()
        .filter(|name| !seen.contains(*name))
        .cloned()
        .collect();
    if !strays.is_empty() {
        return Err(format!(
            "order names an owner with no rule set: {}",
            strays.join(", ")
        ));
    }
    Ok(RulesData { order, owners })
}

fn render_fragments(data: &RulesData) -> Result<Vec<(String, String)>, String> {
    let mut pairs: Vec<(String, &Value)> = Vec::new();
    for owner in &data.owners {
        let name = owner
            .get("owner")
            .and_then(Value::as_str)
            .ok_or_else(|| "owner name missing".to_string())?;
        pairs.push((name.to_string(), owner));
    }
    pairs.sort_by_key(|(name, _)| data.order.get(name).copied().unwrap_or(i64::MAX));
    let mut fragments = Vec::new();
    for (name, owner) in pairs {
        let order = data.order.get(&name).copied().unwrap_or(0);
        fragments.push(render_owner(owner, order)?);
    }
    fragments.push(placeholder_fragment());
    Ok(fragments)
}

fn duplicate_key_problems(fragments: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut first: BTreeMap<String, String> = BTreeMap::new();
    for (name, content) in fragments {
        let bytes = content.as_bytes();
        let mut index = 0;
        while let Some(found) = content[index..].find("hl.bind(") {
            let mut cursor = index + found + "hl.bind(".len();
            while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
                cursor += 1;
            }
            if bytes.get(cursor) == Some(&b'"') {
                cursor += 1;
                if let Some(end) = content[cursor..].find('"') {
                    let keys = &content[cursor..cursor + end];
                    let normalized = normalize_keys(keys);
                    if let Some(first_name) = first.get(&normalized) {
                        problems.push(format!(
                            "{name}: key \"{keys}\" is already bound by {first_name}"
                        ));
                    } else {
                        first.insert(normalized, name.clone());
                    }
                    index = cursor + end + 1;
                    continue;
                }
            }
            index = index + found + "hl.bind(".len();
        }
    }
    problems
}

fn has_hl_rule(content: &str) -> bool {
    let bytes = content.as_bytes();
    let mut index = 0;
    while let Some(found) = content[index..].find("hl.") {
        let start = index + found;
        let prior = start.checked_sub(1).and_then(|i| bytes.get(i).copied());
        let boundary = match prior {
            None => true,
            Some(byte) => !(byte.is_ascii_alphanumeric() || byte == b'_'),
        };
        if boundary {
            return true;
        }
        index = start + 3;
    }
    false
}

fn has_top_level_exec(content: &str) -> bool {
    content.lines().any(|line| line.starts_with("hl.exec_cmd("))
}

fn valid_fragment_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".lua") else {
        return false;
    };
    let bytes = stem.as_bytes();
    if bytes.len() < 5 {
        return false;
    }
    if !bytes[..3].iter().all(u8::is_ascii_digit) || bytes[3] != b'-' {
        return false;
    }
    if !bytes[4].is_ascii_lowercase() {
        return false;
    }
    bytes[5..]
        .iter()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

fn self_consistency_problems(fragments: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    let names: Vec<&str> = fragments.iter().map(|(name, _)| name.as_str()).collect();
    let unique: BTreeSet<&str> = names.iter().copied().collect();
    if unique.len() != names.len() {
        problems.push("two fragments share a file name".to_string());
    }
    let mut sorted_names = names.clone();
    sorted_names.sort();
    if sorted_names.first().copied() != Some(PLACEHOLDER) {
        problems.push(format!("{PLACEHOLDER} does not sort first"));
    }
    let mut previous = String::new();
    for (name, content) in fragments {
        if name != PLACEHOLDER {
            if !valid_fragment_name(name) {
                problems.push(format!("{name}: invalid fragment name"));
            }
            if !previous.is_empty() && name.as_str() <= previous.as_str() {
                problems.push(format!("{name}: does not sort after {previous}"));
            }
            previous = name.clone();
        }
        if !content.starts_with("-- Generated by scripts/gen-hypr-rules.py") {
            problems.push(format!("{name}: missing generated header"));
        }
        if !content.ends_with('\n') {
            problems.push(format!("{name}: missing trailing newline"));
        }
        if name == PLACEHOLDER {
            if has_hl_rule(content) {
                problems.push(format!("{name}: placeholder registers a rule"));
            }
        } else {
            if !has_hl_rule(content) {
                problems.push(format!("{name}: registers no rule"));
            }
            if has_top_level_exec(content) {
                problems.push(format!("{name}: top-level exec_cmd outside the start hook"));
            }
        }
    }
    problems
}

fn atomic_write(path: &Path, content: &str) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "fragment".to_string());
    let tmp = parent.join(format!(".{file_name}.{}.{nanos}", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        if let Ok(dir) = OpenOptions::new().read(true).open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn check_reproduced(fragments: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let scratch = std::env::temp_dir().join(format!(
        "tinshell-hypr-rules-{}-{nanos}",
        std::process::id()
    ));
    if let Err(error) = fs::create_dir_all(&scratch) {
        return vec![format!("render scratch failed: {error}")];
    }
    for (name, content) in fragments {
        if let Err(error) = atomic_write(&scratch.join(name), content) {
            problems.push(format!("{name}: render write failed: {error}"));
        }
    }
    for (name, content) in fragments {
        match fs::read_to_string(scratch.join(name)) {
            Ok(read_back) if read_back == *content => {}
            Ok(_) => problems.push(format!("{name}: atomic write did not reproduce the render")),
            Err(error) => problems.push(format!("{name}: read back failed: {error}")),
        }
    }
    let expected: BTreeSet<&str> = fragments.iter().map(|(name, _)| name.as_str()).collect();
    if let Ok(entries) = fs::read_dir(&scratch) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !expected.contains(name.as_str()) {
                problems.push(format!("{name}: unexpected file in render"));
            }
        }
    }
    println!(
        "rules render: {} fragments written and read back in {}",
        fragments.len(),
        scratch.display()
    );
    let _ = fs::remove_dir_all(&scratch);
    problems
}

fn local_problems(target: &Path, fragments: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    let target_name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| target.display().to_string());
    let expected: BTreeMap<&str, &str> = fragments
        .iter()
        .map(|(name, content)| (name.as_str(), content.as_str()))
        .collect();
    for (name, content) in &expected {
        let path = target.join(name);
        if !path.exists() {
            problems.push(format!("{target_name}/{name}: missing"));
        } else {
            match fs::read_to_string(&path) {
                Ok(existing) if existing == *content => {}
                Ok(_) => problems.push(format!("{target_name}/{name}: stale")),
                Err(_) => problems.push(format!("{target_name}/{name}: unreadable")),
            }
        }
    }
    if let Ok(entries) = fs::read_dir(target) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".lua") && !expected.contains_key(name.as_str()) {
                problems.push(format!("{target_name}/{name}: not generated by this build"));
            }
        }
    }
    problems
}

fn write_fragments(target: &Path, fragments: &[(String, String)]) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|error| format!("{}: {error}", target.display()))?;
    let mut written = 0;
    let mut unchanged = 0;
    let expected: BTreeSet<&str> = fragments.iter().map(|(name, _)| name.as_str()).collect();
    for (name, content) in fragments {
        let path = target.join(name);
        if path.exists() && fs::read_to_string(&path).ok().as_deref() == Some(content.as_str()) {
            unchanged += 1;
            println!("gen: {name} unchanged");
            continue;
        }
        atomic_write(&path, content).map_err(|error| format!("{name}: {error}"))?;
        written += 1;
        println!("gen: {name}");
    }
    if let Ok(entries) = fs::read_dir(target) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".lua") && !expected.contains(name.as_str()) {
                let _ = fs::remove_file(entry.path());
                println!("gen: {name} removed");
            }
        }
    }
    println!(
        "gen: hypr rules ok: {written} written, {unchanged} unchanged of {} in {}",
        fragments.len(),
        target.display()
    );
    Ok(())
}

fn default_target() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(".config/hypr/rules")
}

fn default_data() -> PathBuf {
    crate::common::tree_root().join("scripts/hypr-rules.json")
}

/// Run the rules CLI.
pub fn run(args: &[String]) -> i32 {
    let mut subcommand: Option<String> = None;
    let mut target = default_target();
    let mut data_path = default_data();
    let mut check = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "generate" | "check" => {
                let value = args[index].clone();
                if value == "check" {
                    check = true;
                }
                subcommand = Some(value);
                index += 1;
            }
            "--check" => {
                check = true;
                subcommand = Some("check".to_string());
                index += 1;
            }
            "--target" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("hypr rules: --target needs a value");
                    return 2;
                };
                target = PathBuf::from(value);
                index += 2;
            }
            "--data" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("hypr rules: --data needs a value");
                    return 2;
                };
                data_path = PathBuf::from(value);
                index += 2;
            }
            other if other.starts_with("--target=") => {
                target = PathBuf::from(&other["--target=".len()..]);
                index += 1;
            }
            other if other.starts_with("--data=") => {
                data_path = PathBuf::from(&other["--data=".len()..]);
                index += 1;
            }
            "-h" | "--help" => {
                println!("{}", usage());
                return 0;
            }
            other => {
                eprintln!("hypr rules: unexpected argument: {other}");
                return 2;
            }
        }
    }
    let _ = subcommand;
    let data = match load_data(&data_path) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("hypr rules: {error}");
            return 1;
        }
    };
    let fragments = match render_fragments(&data) {
        Ok(fragments) => fragments,
        Err(error) => {
            eprintln!("hypr rules: {error}");
            return 1;
        }
    };
    if !check {
        return match write_fragments(&target, &fragments) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("hypr rules: {error}");
                1
            }
        };
    }
    let second = match render_fragments(&data) {
        Ok(fragments) => fragments,
        Err(error) => {
            eprintln!("hypr rules: {error}");
            return 1;
        }
    };
    let mut problems = Vec::new();
    if fragments != second {
        problems.push("render is not deterministic".to_string());
    }
    problems.extend(self_consistency_problems(&fragments));
    problems.extend(duplicate_key_problems(&fragments));
    problems.extend(check_reproduced(&fragments));
    if target.exists() {
        problems.extend(local_problems(&target, &fragments));
    } else {
        println!(
            "rules local: no rules directory at {}; skipped local comparison",
            target.display()
        );
    }
    for problem in &problems {
        eprintln!("hypr rules: {problem}");
    }
    if !problems.is_empty() {
        eprintln!("hypr rules: {} problem(s)", problems.len());
        return 1;
    }
    println!("check: hypr rules ok ({} fragments)", fragments.len());
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_path() -> PathBuf {
        crate::common::tree_root().join("scripts/hypr-rules.json")
    }

    #[test]
    fn renders_fixed_width_fragments_and_placeholder() {
        let data = load_data(&data_path()).unwrap();
        let fragments = render_fragments(&data).unwrap();
        let mut names: Vec<String> = fragments.iter().map(|(name, _)| name.clone()).collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                "00-placeholder.lua",
                "005-shell.lua",
                "010-dock.lua",
                "020-launcher.lua",
                "030-notifications.lua",
                "040-keyboard.lua",
                "050-clipboard.lua",
                "060-promptd.lua",
                "070-session.lua",
                "080-notes.lua",
                "090-files.lua",
                "100-media.lua",
                "110-portal.lua",
                "120-annotate.lua",
            ]
        );
        assert!(fragments.iter().all(|(_, content)| content.ends_with('\n')));
        let placeholder = fragments
            .iter()
            .find(|(name, _)| name == PLACEHOLDER)
            .unwrap();
        assert!(!placeholder.1.contains("hl."));
    }

    #[test]
    fn render_is_deterministic_and_passes_self_checks() {
        let data = load_data(&data_path()).unwrap();
        let fragments = render_fragments(&data).unwrap();
        let second = render_fragments(&data).unwrap();
        assert_eq!(fragments, second);
        assert!(self_consistency_problems(&fragments).is_empty());
        assert!(duplicate_key_problems(&fragments).is_empty());
    }

    #[test]
    fn fragments_match_documented_bind_and_rule_shapes() {
        let data = load_data(&data_path()).unwrap();
        let fragments = render_fragments(&data).unwrap();
        let find = |name: &str| {
            fragments
                .iter()
                .find(|(candidate, _)| candidate == name)
                .map(|(_, content)| content.clone())
                .unwrap()
        };
        let launcher = find("020-launcher.lua");
        assert!(launcher.contains("bin .. \"/\" .. \"tinshell-route launcher toggle\""));
        let dock = find("010-dock.lua");
        assert!(dock.contains("bin .. \"/\" .. \"tinshell-ensure-screengrab\""));
        assert!(dock.contains("namespace = \"dock-.*\""));
        let notes = find("080-notes.lua");
        assert!(notes.contains("class = \"^(io\\\\.Astal\\\\.notes)$\""));
        assert!(notes.contains("configMapSize(\"notes\", 250, 250)"));
        let shell = find("005-shell.lua");
        assert!(shell.contains("hl.on(\"hyprland.start\", function()"));
        let media = find("100-media.lua");
        assert!(media.contains("match = { title = \"^media-6$\" }, move = { 560, 200 }"));
    }

    #[test]
    fn duplicate_normalized_keys_fail_validation() {
        let mut data: Value =
            serde_json::from_str(&fs::read_to_string(data_path()).unwrap()).unwrap();
        let owners = data
            .get_mut("owners")
            .and_then(Value::as_array_mut)
            .unwrap();
        let dock = owners
            .iter_mut()
            .find(|owner| owner.get("owner").and_then(Value::as_str) == Some("dock"))
            .unwrap();
        dock.get_mut("bind")
            .and_then(Value::as_array_mut)
            .unwrap()
            .push(serde_json::json!({
                "keys": "SHIFT + 0 + SUPER",
                "dispatch": {"kind": "focus", "workspace": 10}
            }));
        let error = validate_owner(dock).unwrap_err();
        assert!(error.contains("duplicate bind"));
    }

    #[test]
    fn write_then_check_detects_stale_missing_and_extra_fragments() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-rules-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = dir.join("rules");
        let data = load_data(&data_path()).unwrap();
        let fragments = render_fragments(&data).unwrap();
        write_fragments(&target, &fragments).unwrap();
        assert!(local_problems(&target, &fragments).is_empty());
        fs::write(target.join("010-dock.lua"), b"stale\n").unwrap();
        let stale = local_problems(&target, &fragments);
        assert!(
            stale
                .iter()
                .any(|problem| problem.contains("010-dock.lua: stale"))
        );
        fs::write(target.join("099-old.lua"), b"-- old\n").unwrap();
        let extra = local_problems(&target, &fragments);
        assert!(extra.iter().any(|problem| problem.contains("099-old.lua")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_key_across_owners_is_reported() {
        let fragments = vec![
            (
                "010-dock.lua".to_string(),
                "hl.bind(\"SUPER + SHIFT + V\", hl.dsp.exec_cmd(bin .. \"/\" .. \"x\"))\n"
                    .to_string(),
            ),
            (
                "050-clipboard.lua".to_string(),
                "hl.bind(\"SHIFT + SUPER + V\", hl.dsp.exec_cmd(bin .. \"/\" .. \"y\"))\n"
                    .to_string(),
            ),
        ];
        let problems = duplicate_key_problems(&fragments);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("already bound"));
    }
}
