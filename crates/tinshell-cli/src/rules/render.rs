use super::*;

pub(super) fn usage() -> &'static str {
    "usage: tinshell-rules <generate|check> [--target DIR] [--data PATH]"
}

pub(super) fn lua_string(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub(super) fn lua_value(value: &Value) -> String {
    match value {
        Value::Bool(flag) => flag.to_string(),
        Value::String(text) => lua_string(text),
        other => other.to_string(),
    }
}

pub(super) fn regex_escape(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if !ch.is_ascii_alphanumeric() && ch != '_' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(super) fn render_match(rule: &Value) -> Result<String, String> {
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

pub(super) fn render_layer_rule(rule: &Value) -> Result<String, String> {
    let mut parts = vec![format!("match = {}", render_match(rule)?)];
    for key in ["blur", "ignore_alpha", "no_anim"] {
        if let Some(value) = rule.get(key) {
            parts.push(format!("{key} = {}", lua_value(value)));
        }
    }
    Ok("hl.layer_rule({ ".to_string() + &parts.join(", ") + " })")
}

pub(super) fn render_window_rule(rule: &Value) -> Result<String, String> {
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

pub(super) fn map_size_reader() -> Vec<&'static str> {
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

pub(super) fn comment_lines(text: &str, indent: &str) -> Vec<String> {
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

pub(super) fn render_header(owner: &Value) -> Vec<String> {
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

pub(super) fn render_bind(entry: &Value) -> Result<String, String> {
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

pub(super) fn render_owner(owner: &Value, order: i64) -> Result<(String, String), String> {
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
    let sizes = collect_window_sizes(owner)?;
    if !sizes.is_empty() {
        lines.extend(map_size_reader().iter().map(|line| (*line).to_string()));
        lines.push(String::new());
        for size in &sizes {
            let WindowSize { app, width, height } = size;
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
    render_binds(owner, &mut lines)?;
    render_starts(owner, &mut lines)?;
    Ok((name, lines.join("\n") + "\n"))
}

struct WindowSize {
    app: String,
    width: i64,
    height: i64,
}

fn collect_window_sizes(owner: &Value) -> Result<Vec<WindowSize>, String> {
    let mut sizes: Vec<WindowSize> = Vec::new();
    let Some(windows) = owner.get("window").and_then(Value::as_array) else {
        return Ok(sizes);
    };
    for rule in windows {
        let Some(size) = rule.get("size") else {
            continue;
        };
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
        if let Some(slot) = sizes.iter_mut().find(|size| size.app == app) {
            slot.width = width;
            slot.height = height;
        } else {
            sizes.push(WindowSize {
                app: app.to_string(),
                width,
                height,
            });
        }
    }
    Ok(sizes)
}

fn render_binds(owner: &Value, lines: &mut Vec<String>) -> Result<(), String> {
    let binds = owner
        .get("bind")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if binds.is_empty() {
        return Ok(());
    }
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
    Ok(())
}

fn render_starts(owner: &Value, lines: &mut Vec<String>) -> Result<(), String> {
    let starts = owner
        .get("start")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if starts.is_empty() {
        return Ok(());
    }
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
    Ok(())
}

pub(super) fn placeholder_fragment() -> (String, String) {
    let lines = [
        "-- Generated by scripts/gen-hypr-rules.py. Do not edit.",
        "--",
        "-- Keeps the compositor's wildcard require matching while the directory",
        "-- holds no other fragment. This file registers no rule.",
        "",
    ];
    (PLACEHOLDER.to_string(), lines.join("\n"))
}
