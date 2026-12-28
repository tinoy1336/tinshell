//! Value tools shared by the bang catalogue: encoding, JSON, colour, instants,
//! cron, JWT, services, translate targets and typed shapes.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::time_util;

use tinshell_app::base64::ALPHABET as B64_ALPHABET;

/// Standard base64 of UTF-8 bytes.
pub fn base64_encode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b0 = bytes[i];
        let b1 = bytes.get(i + 1).copied();
        let b2 = bytes.get(i + 2).copied();
        out.push(B64_ALPHABET[(b0 >> 2) as usize] as char);
        out.push(B64_ALPHABET[(((b0 & 0x03) << 4) | (b1.unwrap_or(0) >> 4)) as usize] as char);
        out.push(match b1 {
            None => '=',
            Some(value) => {
                B64_ALPHABET[(((value & 0x0f) << 2) | (b2.unwrap_or(0) >> 6)) as usize] as char
            }
        });
        out.push(match b2 {
            None => '=',
            Some(value) => B64_ALPHABET[(value & 0x3f) as usize] as char,
        });
        i += 3;
    }
    out
}

fn b64_value(ch: u8) -> Option<i32> {
    if ch == b'=' {
        return Some(-1);
    }
    B64_ALPHABET
        .iter()
        .position(|candidate| *candidate == ch)
        .map(|position| position as i32)
}

/// Decode standard or URL-safe base64. Returns null on malformed input.
pub fn base64_decode(text: &str) -> Option<String> {
    let cleaned: String = text
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| match ch {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    if cleaned.is_empty() {
        return Some(String::new());
    }
    let bytes = cleaned.as_bytes();
    let pad_len = (4 - bytes.len() % 4) % 4;
    let mut padded: Vec<u8> = bytes.to_vec();
    padded.extend(std::iter::repeat_n(b'=', pad_len));
    if !padded.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::new();
    for chunk in padded.chunks(4) {
        let mut values = [0i32; 4];
        for (index, byte) in chunk.iter().enumerate() {
            if !byte.is_ascii_alphanumeric() && *byte != b'+' && *byte != b'/' && *byte != b'=' {
                return None;
            }
            values[index] = b64_value(*byte)?;
        }
        if chunk[0] == b'=' || chunk[1] == b'=' {
            return None;
        }
        out.push(((values[0] << 2) | (values[1] >> 4)) as u8);
        if values[2] >= 0 {
            out.push((((values[1] & 0x0f) << 4) | (values[2] >> 2)) as u8);
        }
        if values[3] >= 0 {
            if values[2] < 0 {
                return None;
            }
            out.push((((values[2] & 0x03) << 6) | values[3]) as u8);
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
        )
}

/// Percent-encode like JavaScript encodeURIComponent.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        if is_unreserved(*byte) {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

/// Percent-decode with `+` as space. Returns null on malformed escapes.
pub fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.replace('+', " ").into_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = *bytes.get(i + 1)?;
            let lo = *bytes.get(i + 2)?;
            let value = u8::from_str_radix(&format!("{}{}", hi as char, lo as char), 16).ok()?;
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// Trimmed, percent-encoded URL argument.
pub fn url_arg(text: &str) -> String {
    percent_encode(text.trim())
}

/// Site URL builders shared by bangs and shortcut schemes.
pub fn site_search(base: &str, arg: &str) -> Option<String> {
    (!arg.trim().is_empty()).then(|| format!("{base}{}", url_arg(arg)))
}

pub fn site_wikipedia(arg: &str) -> Option<String> {
    (!arg.trim().is_empty()).then(|| {
        format!(
            "https://en.wikipedia.org/w/index.php?search={}",
            url_arg(arg)
        )
    })
}

pub fn site_arch_wiki(arg: &str) -> Option<String> {
    (!arg.trim().is_empty()).then(|| {
        format!(
            "https://wiki.archlinux.org/index.php?search={}",
            url_arg(arg)
        )
    })
}

pub fn site_github(arg: &str) -> Option<String> {
    let q = arg.trim();
    if q.is_empty() {
        return None;
    }
    let valid_repo = q.split_once('/').is_some_and(|(owner, repo)| {
        !owner.is_empty()
            && !repo.is_empty()
            && !repo.contains('/')
            && owner
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-'))
            && repo
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-'))
    });
    Some(if valid_repo {
        format!("https://github.com/{q}")
    } else {
        format!(
            "https://github.com/search?q={}&type=repositories",
            url_arg(q)
        )
    })
}

pub fn site_youtube(arg: &str) -> Option<String> {
    (!arg.trim().is_empty()).then(|| {
        format!(
            "https://www.youtube.com/results?search_query={}",
            url_arg(arg)
        )
    })
}

pub fn site_arch_package(arg: &str) -> Option<String> {
    (!arg.trim().is_empty()).then(|| format!("https://archlinux.org/packages/?q={}", url_arg(arg)))
}

pub fn site_aur(arg: &str) -> Option<String> {
    (!arg.trim().is_empty())
        .then(|| format!("https://aur.archlinux.org/packages?K={}", url_arg(arg)))
}

pub fn site_dictionary(arg: &str) -> Option<String> {
    (!arg.trim().is_empty()).then(|| format!("https://en.wiktionary.org/wiki/{}", url_arg(arg)))
}

pub fn site_translate(text: &str, target: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| {
        format!(
            "https://translate.google.com/?sl=auto&tl={}&text={}&op=translate",
            url_arg(target),
            url_arg(text)
        )
    })
}

/// Canonical two-space JSON, or null when the text does not parse.
pub fn pretty_json(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    serde_json::to_string_pretty(&value).ok()
}

/// Top-level entry count of a parsed JSON value.
pub fn json_size(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.len(),
        Value::Object(map) => map.len(),
        _ => 0,
    }
}

pub fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// Parsed colour code with derived formats.
#[derive(Debug, Clone, PartialEq)]
pub struct ColourInfo {
    pub hex: String,
    pub hex_alpha: String,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f64,
    pub css: String,
    pub hsl: String,
    pub luminance: f64,
    pub contrast_on_white: f64,
    pub contrast_on_black: f64,
}

fn clamp_byte(value: f64) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

fn hex_pair(byte: f64) -> String {
    format!("{:02X}", clamp_byte(byte))
}

fn hsl_of(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let rn = r / 255.0;
    let gn = g / 255.0;
    let bn = b / 255.0;
    let max = rn.max(gn).max(bn);
    let min = rn.min(gn).min(bn);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let mut h = if max == rn {
        ((gn - bn) / d) % 6.0
    } else if max == gn {
        (bn - rn) / d + 2.0
    } else {
        (rn - gn) / d + 4.0
    };
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    (h, s, l)
}

fn luminance_of(r: f64, g: f64, b: f64) -> f64 {
    let channel = |value: f64| {
        let c = value / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

fn contrast(a: f64, b: f64) -> f64 {
    let hi = a.max(b);
    let lo = a.min(b);
    (hi + 0.05) / (lo + 0.05)
}

fn parse_alpha(raw: &str) -> Option<f64> {
    let value = if let Some(percent) = raw.strip_suffix('%') {
        percent.parse::<f64>().ok()? / 100.0
    } else {
        raw.parse::<f64>().ok()?
    };
    (value.is_finite() && (0.0..=1.0).contains(&value)).then_some(value)
}

/// Parse `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()` or a channel triplet.
pub fn parse_colour(input: &str) -> Option<ColourInfo> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let stripped = text.strip_prefix('#').unwrap_or(text);
    let is_hex = stripped.len() != text.len()
        && matches!(stripped.len(), 3 | 4 | 6 | 8)
        && stripped.chars().all(|ch| ch.is_ascii_hexdigit());
    let (r, g, b, a) = if is_hex {
        parse_hex_colour(stripped)?
    } else {
        parse_functional_colour(text)?
    };
    Some(colour_info(r, g, b, a))
}

fn parse_hex_colour(hex: &str) -> Option<(f64, f64, f64, f64)> {
    let channel = |text: &str| u8::from_str_radix(text, 16).ok().map(f64::from);
    let mut a = 1.0f64;
    let (r, g, b) = if hex.len() == 3 || hex.len() == 4 {
        let digits: Vec<char> = hex.chars().collect();
        let pair = |ch: char| format!("{ch}{ch}");
        if digits.len() == 4 {
            a = channel(&pair(digits[3]))? / 255.0;
        }
        (
            channel(&pair(digits[0]))?,
            channel(&pair(digits[1]))?,
            channel(&pair(digits[2]))?,
        )
    } else {
        if hex.len() == 8 {
            a = channel(&hex[6..8])? / 255.0;
        }
        (
            channel(&hex[0..2])?,
            channel(&hex[2..4])?,
            channel(&hex[4..6])?,
        )
    };
    Some((r, g, b, a))
}

fn functional_colour_body(lower: &str) -> Option<&str> {
    if let Some(rest) = lower.strip_prefix("rgba(") {
        return rest.strip_suffix(')');
    }
    if let Some(rest) = lower.strip_prefix("rgb(") {
        return rest.strip_suffix(')');
    }
    if lower.starts_with("rgb") {
        return None;
    }
    Some(lower)
}

fn rgb_channels(parts: &[&str]) -> Option<(f64, f64, f64)> {
    let r = parts[0].parse::<f64>().ok()?;
    let g = parts[1].parse::<f64>().ok()?;
    let b = parts[2].parse::<f64>().ok()?;
    if !(0.0..=255.0).contains(&r) || !(0.0..=255.0).contains(&g) || !(0.0..=255.0).contains(&b) {
        return None;
    }
    Some((r, g, b))
}

fn parse_functional_colour(text: &str) -> Option<(f64, f64, f64, f64)> {
    let lower = text.to_lowercase();
    let body = functional_colour_body(&lower)?;
    let normalized = body.replace([',', '/'], " ");
    let parts: Vec<&str> = normalized.split_whitespace().collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let (r, g, b) = rgb_channels(&parts)?;
    let a = if parts.len() == 4 {
        parse_alpha(parts[3])?
    } else {
        1.0
    };
    Some((r, g, b, a))
}

fn colour_info(r: f64, g: f64, b: f64, a: f64) -> ColourInfo {
    let (h, s, l) = hsl_of(r, g, b);
    let lum = luminance_of(r, g, b);
    let rounded = |value: f64| clamp_byte(value) as f64;
    let r = rounded(r);
    let g = rounded(g);
    let b = rounded(b);
    let hex = format!("#{}{}{}", hex_pair(r), hex_pair(g), hex_pair(b));
    let hex_alpha = format!("{hex}{}", hex_pair(a * 255.0));
    let alpha_short = (a * 1000.0).round() / 1000.0;
    let css = if a < 1.0 {
        format!(
            "rgba({}, {}, {}, {})",
            r as u8, g as u8, b as u8, alpha_short
        )
    } else {
        format!("rgb({}, {}, {})", r as u8, g as u8, b as u8)
    };
    ColourInfo {
        hex,
        hex_alpha,
        r: r as u8,
        g: g as u8,
        b: b as u8,
        a,
        css,
        hsl: format!(
            "hsl({}, {}%, {}%)",
            h.round() as i64,
            (s * 100.0).round() as i64,
            (l * 100.0).round() as i64
        ),
        luminance: lum,
        contrast_on_white: contrast(lum, 1.0),
        contrast_on_black: contrast(lum, 0.0),
    }
}

/// Formatted instant in UTC and local time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instant {
    pub ms: i64,
    pub utc: String,
    pub local: String,
    pub iso: String,
}

fn parse_date_string(text: &str) -> Option<i64> {
    // Supported forms: YYYY-MM-DD, YYYY-MM-DD HH:MM[:SS], RFC3339.
    let trimmed = text.trim();
    let (date_part, rest) = trimmed.split_once(['T', ' ']).unwrap_or((trimmed, ""));
    let date_fields: Vec<&str> = date_part.split('-').collect();
    if date_fields.len() != 3 {
        return None;
    }
    let year: i64 = date_fields[0].parse().ok()?;
    let month: u32 = date_fields[1].parse().ok()?;
    let day: u32 = date_fields[2].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let rest = rest.trim_end_matches('Z');
    let time_part = rest.split(['+', '-']).next().unwrap_or(rest);
    let mut hms = time_part.split(':');
    let hour: u32 = hms.next().unwrap_or("0").parse().ok()?;
    let minute: u32 = hms.next().unwrap_or("0").parse().ok()?;
    let second: u32 = hms
        .next()
        .unwrap_or("0")
        .split('.')
        .next()
        .unwrap_or("0")
        .parse()
        .ok()?;
    let ms = trimmed
        .split('.')
        .nth(1)
        .and_then(|tail| tail.split(|ch: char| !ch.is_ascii_digit()).next())
        .and_then(|digits| digits.get(..3))
        .and_then(|digits| digits.parse::<i64>().ok())
        .unwrap_or(0);
    Some(time_util::epoch_from_utc(year, month, day, hour, minute, second) * 1000 + ms)
}

/// Parse an epoch number or a date string to milliseconds.
pub fn parse_epoch_input(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let numeric = t.strip_prefix('-').unwrap_or(t);
    if !numeric.is_empty() && numeric.chars().all(|ch| ch.is_ascii_digit()) {
        let digits = numeric.len();
        let value: i64 = t.parse().ok()?;
        if digits <= 10 {
            return Some(value * 1000);
        }
        if digits <= 13 {
            return Some(value);
        }
        return None;
    }
    parse_date_string(t)
}

/// Render milliseconds in UTC and local time.
pub fn format_instant(ms: i64) -> Instant {
    let seconds = ms.div_euclid(1000);
    let utc_stamp = time_util::stamp(seconds, 0);
    let (offset, _abbrev) = time_util::local_offset_and_abbrev(seconds);
    let local_stamp = time_util::stamp(seconds, offset);
    let iso = time_util::iso_utc(ms);
    Instant {
        ms,
        utc: format!("{utc_stamp} UTC"),
        local: local_stamp,
        iso,
    }
}

/// Coarse relative phrase such as `3 hours ago`.
pub fn format_relative(ms: i64, now_ms: i64) -> String {
    let delta = now_ms - ms;
    let past = delta >= 0;
    let seconds = (delta.abs() as f64) / 1000.0;
    if seconds < 45.0 {
        return "just now".to_string();
    }
    let mut unit = "minute";
    let mut divisor = 60.0;
    for (name, per_unit) in [
        ("minute", 60.0),
        ("hour", 3600.0),
        ("day", 86_400.0),
        ("month", 2_592_000.0),
        ("year", 31_536_000.0),
    ] {
        if seconds >= per_unit {
            unit = name;
            divisor = per_unit;
        }
    }
    let count = ((seconds / divisor).floor() as i64).max(1);
    format!(
        "{count} {unit}{} {}",
        if count == 1 { "" } else { "s" },
        if past { "ago" } else { "from now" }
    )
}

fn cron_macro(expr: &str) -> Option<&'static str> {
    match expr {
        "@yearly" | "@annually" => Some("0 0 1 1 *"),
        "@monthly" => Some("0 0 1 * *"),
        "@weekly" => Some("0 0 * * 0"),
        "@daily" | "@midnight" => Some("0 0 * * *"),
        "@hourly" => Some("0 * * * *"),
        _ => None,
    }
}

fn cron_step(step_part: Option<&str>) -> Option<i64> {
    let Some(step) = step_part else {
        return Some(1);
    };
    let value: i64 = step.parse().ok()?;
    (value > 0).then_some(value)
}

fn cron_bound(token: &str, names: Option<&[(&str, i64)]>) -> Option<i64> {
    let key = token.to_lowercase();
    if let Some(names) = names
        && let Some((_, value)) = names.iter().find(|(name, _)| *name == key)
    {
        return Some(*value);
    }
    if !token.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    token.parse().ok()
}

fn cron_field_range(
    range_part: &str,
    has_step: bool,
    min: i64,
    max: i64,
    names: Option<&[(&str, i64)]>,
) -> Option<(i64, i64)> {
    if range_part == "*" {
        return Some((min, max));
    }
    if let Some((a, b)) = range_part.split_once('-') {
        return Some((cron_bound(a, names)?, cron_bound(b, names)?));
    }
    let start = cron_bound(range_part, names)?;
    Some((start, if has_step { max } else { start }))
}

fn parse_cron_field(
    raw: &str,
    min: i64,
    max: i64,
    names: Option<&[(&str, i64)]>,
) -> Option<Vec<i64>> {
    let mut values = std::collections::BTreeSet::new();
    for part in raw.split(',') {
        if part.is_empty() {
            return None;
        }
        let (range_part, step_part) = match part.split_once('/') {
            Some((range, step)) => (range, Some(step)),
            None => (part, None),
        };
        let step = cron_step(step_part)?;
        let (from, to) = cron_field_range(range_part, step_part.is_some(), min, max, names)?;
        if from < min || to > max || from > to {
            return None;
        }
        let mut value = from;
        while value <= to {
            values.insert(value);
            value += step;
        }
    }
    Some(values.into_iter().collect())
}

fn join_list(parts: &[String]) -> String {
    match parts.len() {
        0 => String::new(),
        1 => parts[0].clone(),
        2 => format!("{} and {}", parts[0], parts[1]),
        _ => format!(
            "{} and {}",
            parts[..parts.len() - 1].join(", "),
            parts[parts.len() - 1]
        ),
    }
}

fn ranges_text(values: &[i64], labels: Option<&[&str]>, pad: bool) -> String {
    let mut runs: Vec<(i64, i64)> = Vec::new();
    for value in values {
        match runs.last_mut() {
            Some(last) if *value == last.1 + 1 => last.1 = *value,
            _ => runs.push((*value, *value)),
        }
    }
    let name = |value: i64| -> String {
        if let Some(labels) = labels {
            labels
                .get(value as usize)
                .map(|label| (*label).to_string())
                .unwrap_or_else(|| value.to_string())
        } else if pad {
            format!("{value:02}")
        } else {
            value.to_string()
        }
    };
    let parts: Vec<String> = runs
        .into_iter()
        .map(|(a, b)| {
            if a == b {
                name(a)
            } else if b - a >= 2 {
                format!("{} to {}", name(a), name(b))
            } else {
                join_list(&[name(a), name(b)])
            }
        })
        .collect();
    join_list(&parts)
}

const CRON_MONTH_NAMES: &[(&str, i64)] = &[
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("dec", 12),
];
const CRON_DOW_NAMES: &[(&str, i64)] = &[
    ("sun", 0),
    ("mon", 1),
    ("tue", 2),
    ("wed", 3),
    ("thu", 4),
    ("fri", 5),
    ("sat", 6),
];
const CRON_MONTH_LABELS: &[&str] = &[
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const CRON_DOW_LABELS: &[&str] = &[
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Describe a five-field cron expression or `@daily`-style macro.
pub fn describe_cron(expr: &str) -> Option<String> {
    let text = expr.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    if lower == "@reboot" {
        return Some("At every boot".to_string());
    }
    let expanded: String = if lower.starts_with('@') {
        cron_macro(&lower)?.to_string()
    } else {
        text.to_string()
    };
    let fields: Vec<&str> = expanded.split_whitespace().collect();
    if fields.len() != 5 {
        return None;
    }
    let minute = parse_cron_field(fields[0], 0, 59, None)?;
    let hour = parse_cron_field(fields[1], 0, 23, None)?;
    let dom = parse_cron_field(fields[2], 1, 31, None)?;
    let month = parse_cron_field(fields[3], 1, 12, Some(CRON_MONTH_NAMES))?;
    let dow = parse_cron_field(fields[4], 0, 7, Some(CRON_DOW_NAMES))?;
    let mut dow_normalized: Vec<i64> = dow
        .iter()
        .map(|day| if *day == 7 { 0 } else { *day })
        .collect();
    dow_normalized.sort_unstable();
    dow_normalized.dedup();

    let time = cron_time_text(&minute, &hour, fields[0], fields[1]);
    let date = cron_date_text(&dom, &month, &dow_normalized);
    let both_days = dom.len() != 31 && dow_normalized.len() != 7;
    Some(format!(
        "{time}{date}{}",
        if both_days {
            " (day-of-month or weekday)"
        } else {
            ""
        }
    ))
}

fn cron_time_text(minute: &[i64], hour: &[i64], minute_field: &str, hour_field: &str) -> String {
    let minute_any = minute.len() == 60;
    let hour_any = hour.len() == 24;
    let step_of = |raw: &str| -> Option<i64> {
        raw.trim()
            .strip_prefix("*/")
            .and_then(|rest| rest.parse().ok())
    };
    let minute_step = step_of(minute_field);
    let hour_step = step_of(hour_field);
    if minute_any && hour_any {
        "Every minute".to_string()
    } else if let Some(step) = minute_step.filter(|_| hour_any) {
        format!("Every {step} minutes")
    } else if let Some(step) = minute_step {
        format!(
            "Every {step} minutes in hour {}",
            ranges_text(hour, None, false)
        )
    } else if let Some(step) = hour_step.filter(|_| minute.len() == 1) {
        format!("Every {step} hours at minute {:02}", minute[0])
    } else if minute_any {
        format!("Every minute of hour {}", ranges_text(hour, None, false))
    } else if hour_any {
        format!("Every hour at minute {}", ranges_text(minute, None, true))
    } else if minute.len() == 1 && hour.len() == 1 {
        format!("At {:02}:{:02}", hour[0], minute[0])
    } else if minute.len() == 1 {
        format!(
            "At {:02} minutes past hour {}",
            minute[0],
            ranges_text(hour, None, false)
        )
    } else if hour.len() == 1 {
        format!(
            "At minute {} of hour {:02}",
            ranges_text(minute, None, true),
            hour[0]
        )
    } else {
        format!(
            "At minute {} of hours {}",
            ranges_text(minute, None, true),
            ranges_text(hour, None, false)
        )
    }
}

fn cron_date_text(dom: &[i64], month: &[i64], dow: &[i64]) -> String {
    let mut date_parts = Vec::new();
    if dom.len() != 31 {
        date_parts.push(format!(
            "on day {} of the month",
            ranges_text(dom, None, false)
        ));
    }
    if month.len() != 12 {
        let months: Vec<i64> = month.iter().map(|value| value - 1).collect();
        date_parts.push(format!(
            "in {}",
            ranges_text(&months, Some(CRON_MONTH_LABELS), false)
        ));
    }
    if dow.len() != 7 {
        date_parts.push(format!(
            "on {}",
            ranges_text(dow, Some(CRON_DOW_LABELS), false)
        ));
    }
    if date_parts.is_empty() {
        String::new()
    } else {
        format!(" {}", date_parts.join(", "))
    }
}

/// Decoded JWT header and payload.
#[derive(Debug, Clone, PartialEq)]
pub struct JwtParts {
    pub header: serde_json::Map<String, Value>,
    pub payload: serde_json::Map<String, Value>,
}

fn decode_segment(segment: &str) -> Option<serde_json::Map<String, Value>> {
    let json = base64_decode(segment)?;
    let value = parse_json(&json)?;
    value.as_object().cloned()
}

/// Decode a JWT without verifying its signature.
pub fn decode_jwt(token: &str) -> Option<JwtParts> {
    let trimmed = token.trim();
    let stripped = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .unwrap_or(trimmed);
    let parts: Vec<&str> = stripped.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    Some(JwtParts {
        header: decode_segment(parts[0])?,
        payload: decode_segment(parts[1])?,
    })
}

/// Port to service entry table from `/etc/services` text.
#[derive(Debug, Clone, Default)]
pub struct ServiceTable {
    pub by_port: BTreeMap<u16, Vec<String>>,
}

/// Parse `/etc/services` text into entries keyed by port.
pub fn parse_services(text: &str) -> ServiceTable {
    let mut by_port: BTreeMap<u16, Vec<String>> = BTreeMap::new();
    for line in text.lines() {
        let body = line.split('#').next().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let fields: Vec<&str> = body.split_whitespace().collect();
        if fields.len() < 2 {
            continue;
        }
        let Some((port_text, proto)) = fields[1].split_once('/') else {
            continue;
        };
        let Ok(port) = port_text.parse::<u16>() else {
            continue;
        };
        if proto.is_empty() {
            continue;
        }
        let entry = format!("{}/{proto}", fields[0]);
        let list = by_port.entry(port).or_default();
        if !list.contains(&entry) {
            list.push(entry);
        }
    }
    ServiceTable { by_port }
}

pub fn services_for_port(table: &ServiceTable, port: u16, cap: usize) -> Vec<String> {
    table
        .by_port
        .get(&port)
        .map(|items| items.iter().take(cap).cloned().collect())
        .unwrap_or_default()
}

/// Parse a port number in 1..=65535.
pub fn parse_port(text: &str) -> Option<u16> {
    let t = text.trim();
    if t.is_empty() || !t.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let port: u32 = t.parse().ok()?;
    (1..=65535).contains(&port).then_some(port as u16)
}

fn language_table() -> &'static [(&'static str, &'static str)] {
    &[
        ("ar", "Arabic"),
        ("bg", "Bulgarian"),
        ("ca", "Catalan"),
        ("cs", "Czech"),
        ("cy", "Welsh"),
        ("da", "Danish"),
        ("de", "German"),
        ("el", "Greek"),
        ("en", "English"),
        ("eo", "Esperanto"),
        ("es", "Spanish"),
        ("et", "Estonian"),
        ("fa", "Persian"),
        ("fi", "Finnish"),
        ("fr", "French"),
        ("ga", "Irish"),
        ("he", "Hebrew"),
        ("hi", "Hindi"),
        ("hr", "Croatian"),
        ("hu", "Hungarian"),
        ("id", "Indonesian"),
        ("is", "Icelandic"),
        ("it", "Italian"),
        ("ja", "Japanese"),
        ("ko", "Korean"),
        ("la", "Latin"),
        ("lt", "Lithuanian"),
        ("lv", "Latvian"),
        ("mk", "Macedonian"),
        ("nl", "Dutch"),
        ("no", "Norwegian"),
        ("pl", "Polish"),
        ("pt", "Portuguese"),
        ("ro", "Romanian"),
        ("ru", "Russian"),
        ("sk", "Slovak"),
        ("sl", "Slovenian"),
        ("sq", "Albanian"),
        ("sr", "Serbian"),
        ("sv", "Swedish"),
        ("sw", "Swahili"),
        ("th", "Thai"),
        ("tr", "Turkish"),
        ("uk", "Ukrainian"),
        ("ur", "Urdu"),
        ("vi", "Vietnamese"),
        ("zh", "Chinese"),
    ]
}

/// English name for a language code, or the code itself.
pub fn language_name(code: &str) -> String {
    let lower = code.to_lowercase();
    language_table()
        .iter()
        .find(|(key, _)| *key == lower)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| code.to_string())
}

/// Split a translate argument into text and target language code.
pub fn split_translate_target(text: &str) -> (String, String) {
    let trimmed = text.trim_end();
    if let Some(index) = trimmed.rfind(" to ") {
        let candidate = &trimmed[index + 4..];
        let code = candidate.trim().to_lowercase();
        if (2..=5).contains(&code.len()) && code.chars().all(|ch| ch.is_ascii_alphabetic()) {
            let base = code.split('-').next().unwrap_or("");
            if language_table().iter().any(|(key, _)| *key == base) {
                return (trimmed[..index].trim().to_string(), code);
            }
        }
    }
    (text.trim().to_string(), "en".to_string())
}

/// Parsed IPv4 address with prefix length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Address {
    pub octets: [u8; 4],
    pub prefix: u8,
    pub value: u32,
}

/// Parse `a.b.c.d` or `a.b.c.d/n`.
pub fn parse_ipv4(input: &str) -> Option<Ipv4Address> {
    let text = input.trim();
    let (address, prefix_text) = match text.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (text, None),
    };
    let parts: Vec<&str> = address.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut octets = [0u8; 4];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 3 || !part.chars().all(|ch| ch.is_ascii_digit()) {
            return None;
        }
        let value: u16 = part.parse().ok()?;
        if value > 255 {
            return None;
        }
        octets[index] = value as u8;
    }
    let prefix = match prefix_text {
        Some(prefix) => {
            if prefix.is_empty()
                || prefix.len() > 2
                || !prefix.chars().all(|ch| ch.is_ascii_digit())
            {
                return None;
            }
            let value: u8 = prefix.parse().ok()?;
            if value > 32 {
                return None;
            }
            value
        }
        None => 32,
    };
    let value = u32::from_be_bytes(octets);
    Some(Ipv4Address {
        octets,
        prefix,
        value,
    })
}

fn ipv4_text(value: u32) -> String {
    let bytes = value.to_be_bytes();
    format!("{}.{}.{}.{}", bytes[0], bytes[1], bytes[2], bytes[3])
}

fn ipv4_scope(address: &Ipv4Address) -> &'static str {
    let [a, b, _, _] = address.octets;
    if a == 127 {
        "loopback"
    } else if a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) {
        "private (RFC1918)"
    } else if a == 169 && b == 254 {
        "link-local"
    } else if a == 100 && (64..=127).contains(&b) {
        "carrier NAT"
    } else if (224..=239).contains(&a) {
        "multicast"
    } else if a >= 240 {
        "reserved"
    } else {
        "public"
    }
}

/// One bare typed shape row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeRow {
    pub title: String,
    pub description: String,
    pub copy: Option<String>,
}

fn jwt_description(parts: &JwtParts, now_ms: i64) -> String {
    let alg = parts
        .header
        .get("alg")
        .map(|value| match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .unwrap_or_else(|| "none".to_string());
    let mut bits = vec![format!("alg {alg}")];
    if let Some(exp) = parts.payload.get("exp").and_then(Value::as_i64) {
        let instant = format_instant(exp * 1000);
        bits.push(format!(
            "expires {} ({})",
            instant.utc,
            format_relative(exp * 1000, now_ms)
        ));
    } else {
        let claims: Vec<&String> = parts.payload.keys().take(6).collect();
        if !claims.is_empty() {
            bits.push(format!(
                "claims: {}",
                claims
                    .iter()
                    .map(|claim| claim.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    format!(
        "{} — decode only, the signature is NOT verified",
        bits.join(" · ")
    )
}

/// Rows for bare typed shapes: colour, JWT, IPv4 or CIDR.
pub fn shape_rows(input: &str, now_ms: i64) -> Vec<ShapeRow> {
    let text = input.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let colour_spelled = text.starts_with('#')
        || text.to_lowercase().starts_with("rgb(")
        || text.to_lowercase().starts_with("rgba(")
        || text.contains(',');
    if colour_spelled && let Some(colour) = parse_colour(text) {
        let copy = if colour.a < 1.0 {
            colour.hex_alpha.clone()
        } else {
            colour.hex.clone()
        };
        return vec![ShapeRow {
            title: format!("{} — {}", colour.hex, colour.css),
            description: format!(
                "{} · luminance {:.3} · contrast {:.2}:1 on white, {:.2}:1 on black — Enter copies {}",
                colour.hsl,
                colour.luminance,
                colour.contrast_on_white,
                colour.contrast_on_black,
                copy
            ),
            copy: Some(copy),
        }];
    }
    if text.split('.').count() == 3
        && let Some(parts) = decode_jwt(text)
    {
        let copy = serde_json::to_string_pretty(&Value::Object(parts.payload.clone())).ok();
        return vec![ShapeRow {
            title: "JWT".to_string(),
            description: jwt_description(&parts, now_ms),
            copy,
        }];
    }
    if let Some(ip) = parse_ipv4(text) {
        if ip.prefix == 32 {
            let hex = format!("0x{:08X}", ip.value);
            let binary = ip
                .octets
                .iter()
                .map(|octet| format!("{octet:08b}"))
                .collect::<Vec<_>>()
                .join(".");
            return vec![ShapeRow {
                title: format!("{} — {}", ipv4_text(ip.value), ipv4_scope(&ip)),
                description: format!("integer {} · hex {} · binary {}", ip.value, hex, binary),
                copy: Some(ipv4_text(ip.value)),
            }];
        }
        let mask = if ip.prefix == 0 {
            0u32
        } else {
            u32::MAX << (32 - ip.prefix)
        };
        let network = ip.value & mask;
        let broadcast = network | !mask;
        let hosts: u64 = if ip.prefix >= 31 {
            0
        } else {
            (1u64 << (32 - ip.prefix)) - 2
        };
        let cidr = format!("{}/{}", ipv4_text(network), ip.prefix);
        return vec![ShapeRow {
            title: format!(
                "{} — {} host{}",
                cidr,
                hosts,
                if hosts == 1 { "" } else { "s" }
            ),
            description: format!(
                "network {} · broadcast {} · mask {} · {} is {} — Enter copies {}",
                ipv4_text(network),
                ipv4_text(broadcast),
                ipv4_text(mask),
                ipv4_text(ip.value),
                if ip.value == network {
                    "the network address"
                } else {
                    "a host address"
                },
                cidr
            ),
            copy: Some(cidr),
        }];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_percent_round_trip_edge_forms() {
        assert_eq!(base64_encode("hello"), "aGVsbG8=");
        assert_eq!(base64_decode("aGVsbG8=").as_deref(), Some("hello"));
        assert_eq!(base64_decode("aGVsbG8").as_deref(), Some("hello"));
        assert_eq!(base64_decode("@@@"), None);
        assert_eq!(percent_encode("a b&c"), "a%20b%26c");
        assert_eq!(percent_decode("a%20b+c").as_deref(), Some("a b c"));
        assert_eq!(percent_decode("%zz"), None);
        assert_eq!(url_arg("  a&b  "), "a%26b");
    }

    #[test]
    fn site_builders_match_catalogue() {
        assert_eq!(
            site_search("https://google.test/q=", "a b").as_deref(),
            Some("https://google.test/q=a%20b")
        );
        assert_eq!(site_search("base", "  "), None);
        assert_eq!(
            site_github("owner/repo").as_deref(),
            Some("https://github.com/owner/repo")
        );
        assert!(
            site_github("two words")
                .unwrap()
                .contains("type=repositories")
        );
        assert_eq!(
            site_wikipedia("x").as_deref(),
            Some("https://en.wikipedia.org/w/index.php?search=x")
        );
        assert_eq!(site_github(""), None);
    }

    #[test]
    fn colour_formats_and_rejects() {
        let red = parse_colour("#ff0000").unwrap();
        assert_eq!(red.hex, "#FF0000");
        assert_eq!(red.css, "rgb(255, 0, 0)");
        assert_eq!(red.hsl, "hsl(0, 100%, 50%)");
        assert_eq!(red.luminance, 0.2126);
        assert_eq!(parse_colour("#f00").unwrap().hex, "#FF0000");
        assert_eq!(parse_colour("#ff000080").unwrap().a, 128.0 / 255.0);
        assert_eq!(parse_colour("rgb(1, 2, 3)").unwrap().hex, "#010203");
        assert_eq!(parse_colour("1 2 3").unwrap().hex, "#010203");
        assert_eq!(
            parse_colour("rgba(1,2,3,0.5)").unwrap().css,
            "rgba(1, 2, 3, 0.5)"
        );
        assert!(parse_colour("fff").is_none());
        assert!(parse_colour("rgb(300,0,0)").is_none());
        assert!(parse_colour("").is_none());
    }

    #[test]
    fn epoch_and_relative_formatting() {
        assert_eq!(parse_epoch_input("1700000000"), Some(1_700_000_000_000));
        assert_eq!(parse_epoch_input("1700000000000"), Some(1_700_000_000_000));
        assert_eq!(parse_epoch_input("17000000000000"), None);
        assert_eq!(
            parse_epoch_input("2023-11-14 22:13:20"),
            Some(1_700_000_000_000)
        );
        let instant = format_instant(1_700_000_000_000);
        assert_eq!(instant.utc, "2023-11-14 22:13:20 UTC");
        assert_eq!(instant.iso, "2023-11-14T22:13:20.000Z");
        assert_eq!(format_relative(1_000_000, 1_000_000 + 30_000), "just now");
        assert_eq!(format_relative(0, 3 * 3_600_000), "3 hours ago");
        assert_eq!(format_relative(3_600_000, 0), "1 hour from now");
    }

    #[test]
    fn cron_descriptions_follow_old_shapes() {
        assert_eq!(describe_cron("@reboot").as_deref(), Some("At every boot"));
        assert_eq!(describe_cron("@daily").as_deref(), Some("At 00:00"));
        assert_eq!(
            describe_cron("*/5 * * * *").as_deref(),
            Some("Every 5 minutes")
        );
        assert_eq!(
            describe_cron("0 9 * * 1-5").as_deref(),
            Some("At 09:00 on Monday to Friday")
        );
        assert_eq!(
            describe_cron("0 0 1 * *").as_deref(),
            Some("At 00:00 on day 1 of the month")
        );
        assert_eq!(
            describe_cron("0 0 1 1 *").as_deref(),
            Some("At 00:00 on day 1 of the month, in January")
        );
        assert!(describe_cron("bad").is_none());
        assert!(describe_cron("* * * * * *").is_none());
    }

    #[test]
    fn jwt_and_services_parse() {
        let token = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIn0.sig";
        let parts = decode_jwt(token).unwrap();
        assert_eq!(
            parts.header.get("alg").and_then(Value::as_str),
            Some("HS256")
        );
        assert_eq!(
            parts.payload.get("sub").and_then(Value::as_str),
            Some("1234567890")
        );
        let table = parse_services("ssh 22/tcp al\nhttp 80/tcp web\n# c\ndns 53/udp\nbad\n");
        assert_eq!(services_for_port(&table, 22, 6), vec!["ssh/tcp"]);
        assert_eq!(services_for_port(&table, 80, 6), vec!["http/tcp"]);
        assert!(services_for_port(&table, 9999, 6).is_empty());
        assert_eq!(parse_port("22"), Some(22));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("65536"), None);
    }

    #[test]
    fn translate_and_ipv4_shapes() {
        assert_eq!(language_name("FR"), "French");
        assert_eq!(language_name("xx"), "xx");
        assert_eq!(
            split_translate_target("hello to fr"),
            ("hello".to_string(), "fr".to_string())
        );
        assert_eq!(
            split_translate_target("I want to go"),
            ("I want to go".to_string(), "en".to_string())
        );
        let ip = parse_ipv4("192.168.1.10").unwrap();
        assert_eq!(ip.prefix, 32);
        let cidr = parse_ipv4("192.168.1.10/24").unwrap();
        assert_eq!(cidr.prefix, 24);
        assert!(parse_ipv4("1.2.3.256").is_none());
        assert!(parse_ipv4("1.2.3.4/33").is_none());
    }

    #[test]
    fn bare_shape_rows_cover_colour_jwt_and_ipv4() {
        let colour = shape_rows("#ff0000", 0);
        assert_eq!(colour[0].title, "#FF0000 — rgb(255, 0, 0)");
        let cidr = shape_rows("192.168.1.10/24", 0);
        assert_eq!(cidr[0].title, "192.168.1.0/24 — 254 hosts");
        assert!(shape_rows("fff", 0).is_empty());
        assert!(shape_rows("192.168.1.10", 0)[0].title.contains("private"));
    }
}
