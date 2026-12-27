use super::*;

pub(super) fn validate_owner(owner: &Value) -> Result<(), String> {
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

pub(super) fn normalize_keys(keys: &str) -> String {
    let mut parts: Vec<String> = keys
        .split('+')
        .map(|part| part.trim().to_uppercase())
        .collect();
    parts.sort();
    parts.join("+")
}

pub(super) struct RulesData {
    pub(super) order: BTreeMap<String, i64>,
    pub(super) owners: Vec<Value>,
}

pub(super) fn load_data(path: &Path) -> Result<RulesData, String> {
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

pub(super) fn render_fragments(data: &RulesData) -> Result<Vec<(String, String)>, String> {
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

pub(super) fn duplicate_key_problems(fragments: &[(String, String)]) -> Vec<String> {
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

pub(super) fn has_hl_rule(content: &str) -> bool {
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

pub(super) fn has_top_level_exec(content: &str) -> bool {
    content.lines().any(|line| line.starts_with("hl.exec_cmd("))
}

pub(super) fn valid_fragment_name(name: &str) -> bool {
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

pub(super) fn self_consistency_problems(fragments: &[(String, String)]) -> Vec<String> {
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
