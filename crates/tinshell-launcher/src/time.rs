//! Time-zone conversion source.

use crate::time_util;
use crate::types::{LauncherRow, RowAction, RowCategory};
use crate::zones::ZONES;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ZoneInfo {
    zone: String,
    std: String,
    dst: Option<String>,
    offset_ms: Option<i64>,
}

impl ZoneInfo {
    fn local() -> Self {
        Self {
            zone: String::new(),
            std: String::new(),
            dst: None,
            offset_ms: None,
        }
    }

    fn is_local(&self) -> bool {
        self.zone.is_empty() && self.std.is_empty() && self.offset_ms.is_none()
    }
}

#[derive(Debug, Clone)]
struct Parsed {
    epoch_ms: i64,
    from: ZoneInfo,
    to: ZoneInfo,
}

fn resolve_zone_info(token: &str) -> Option<ZoneInfo> {
    let t = token
        .trim()
        .to_lowercase()
        .split_whitespace()
        .filter(|word| *word != "time")
        .collect::<Vec<_>>()
        .join(" ");
    if t.is_empty() {
        return None;
    }
    if t == "local" {
        return Some(ZoneInfo::local());
    }
    if let Some(row) = ZONES.iter().find(|row| row.key == t) {
        return Some(ZoneInfo {
            zone: row.zone.to_string(),
            std: row.std.to_string(),
            dst: (!row.dst.is_empty()).then(|| row.dst.to_string()),
            offset_ms: (row.offset_ms != 0).then_some(row.offset_ms),
        });
    }
    if let Some(offset) = parse_offset(&t) {
        return Some(offset);
    }
    if !time_util::is_known_zone(&t) {
        return None;
    }
    if let Some(row) = ZONES.iter().find(|row| row.zone.to_lowercase() == t) {
        return Some(ZoneInfo {
            zone: row.zone.to_string(),
            std: row.std.to_string(),
            dst: (!row.dst.is_empty()).then(|| row.dst.to_string()),
            offset_ms: (row.offset_ms != 0).then_some(row.offset_ms),
        });
    }
    Some(ZoneInfo {
        zone: t,
        std: String::new(),
        dst: None,
        offset_ms: None,
    })
}

fn parse_offset(token: &str) -> Option<ZoneInfo> {
    let (prefix, rest) = if let Some(rest) = token.strip_prefix("utc") {
        ("UTC", rest)
    } else if let Some(rest) = token.strip_prefix("gmt") {
        ("GMT", rest)
    } else {
        ("UTC", token)
    };
    let mut chars = rest.chars();
    let sign = chars.next()?;
    if sign != '+' && sign != '-' {
        return None;
    }
    let tail = chars.as_str();
    if tail.is_empty() {
        return None;
    }
    let (hour_text, minute_text) = match tail.split_once(':') {
        Some((hour, minute)) => (hour, Some(minute)),
        None => {
            if tail.len() > 2 {
                (&tail[..tail.len() - 2], Some(&tail[tail.len() - 2..]))
            } else {
                (tail, None)
            }
        }
    };
    if hour_text.is_empty() || !hour_text.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let hour: i64 = hour_text.parse().ok()?;
    let minute: i64 = match minute_text {
        Some(minute) => {
            if minute.is_empty() || !minute.chars().all(|ch| ch.is_ascii_digit()) {
                return None;
            }
            minute.parse().ok()?
        }
        None => 0,
    };
    if hour > 23 || minute > 59 {
        return None;
    }
    let sign_value = if sign == '-' { -1 } else { 1 };
    let mins = minute_text
        .map(|minute| format!(":{minute:0>2}"))
        .unwrap_or_default();
    Some(ZoneInfo {
        zone: String::new(),
        std: format!("{prefix}{sign}{hour}{mins}"),
        dst: None,
        offset_ms: Some(sign_value * (hour * 3600 + minute * 60) * 1000),
    })
}

fn zone_offset_ms(info: &ZoneInfo, epoch_secs: i64) -> i64 {
    if info.is_local() {
        let (offset, _) = time_util::local_offset_and_abbrev(epoch_secs);
        return offset * 1000;
    }
    if let Some(offset) = info.offset_ms {
        return offset;
    }
    time_util::zone_offset_and_abbrev(&info.zone, epoch_secs)
        .map(|(offset, _)| offset * 1000)
        .unwrap_or(0)
}

fn standard_offset_ms(info: &ZoneInfo, epoch_secs: i64) -> i64 {
    let (year, _, _, _, _, _, _) = time_util::civil_parts(epoch_secs, 0);
    let jan = time_util::epoch_from_utc(year, 1, 1, 12, 0, 0);
    let jul = time_util::epoch_from_utc(year, 7, 1, 12, 0, 0);
    zone_offset_ms(info, jan).min(zone_offset_ms(info, jul))
}

fn zone_abbrev(info: &ZoneInfo, epoch_secs: i64) -> String {
    if info.is_local() {
        return time_util::local_offset_and_abbrev(epoch_secs).1;
    }
    if info.offset_ms.is_some() {
        return info.std.clone();
    }
    if let Some(dst) = &info.dst {
        if zone_offset_ms(info, epoch_secs) > standard_offset_ms(info, epoch_secs) {
            return dst.clone();
        }
        return info.std.clone();
    }
    if !info.std.is_empty() {
        return info.std.clone();
    }
    time_util::zone_offset_and_abbrev(&info.zone, epoch_secs)
        .map(|(_, abbreviation)| abbreviation)
        .unwrap_or_default()
}

fn fmt_zone(info: &ZoneInfo, epoch_ms: i64, with_date: bool) -> String {
    let epoch_secs = epoch_ms.div_euclid(1000);
    let offset_secs = zone_offset_ms(info, epoch_secs) / 1000;
    let clock = time_util::clock_12h(epoch_secs, offset_secs);
    let abbreviation = zone_abbrev(info, epoch_secs);
    let clock_part = if abbreviation.is_empty() {
        clock
    } else {
        format!("{clock} {abbreviation}")
    };
    if with_date {
        let (_, month, day, _, _, _, weekday) = time_util::civil_parts(epoch_secs, offset_secs);
        format!(
            "{}, {} {}, {}",
            time_util::weekday_name(weekday),
            time_util::month_name(month),
            day,
            clock_part
        )
    } else {
        clock_part
    }
}

fn day_key(info: &ZoneInfo, epoch_ms: i64) -> String {
    let epoch_secs = epoch_ms.div_euclid(1000);
    let offset_secs = zone_offset_ms(info, epoch_secs) / 1000;
    let (_, month, day, _, _, _, weekday) = time_util::civil_parts(epoch_secs, offset_secs);
    format!(
        "{}, {} {}",
        time_util::weekday_name(weekday),
        time_util::month_name(month),
        day
    )
}

fn zoned_wall_to_utc(zone: &str, year: i64, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
    let target = time_util::epoch_from_utc(year, month, day, hour, minute, 0);
    let mut utc = target;
    for _ in 0..3 {
        let Some((offset, _)) = time_util::zone_offset_and_abbrev(zone, utc) else {
            return utc;
        };
        let (y, mo, d, h, mi, _, _) = time_util::civil_parts(utc, offset);
        let as_utc = time_util::epoch_from_utc(y, mo, d, h, mi, 0);
        if as_utc == target {
            break;
        }
        utc += target - as_utc;
    }
    utc
}

fn instant_for(info: &ZoneInfo, hour: u32, minute: u32, now_ms: i64) -> i64 {
    let now_secs = now_ms / 1000;
    let (local_offset, _) = time_util::local_offset_and_abbrev(now_secs);
    let (y, mo, d, _, _, _, _) = time_util::civil_parts(now_secs, local_offset);
    if info.is_local() {
        let guess = time_util::epoch_from_utc(y, mo, d, hour, minute, 0);
        let (offset, _) = time_util::local_offset_and_abbrev(guess);
        let adjusted = guess - offset;
        let (offset2, _) = time_util::local_offset_and_abbrev(adjusted);
        return (guess - offset2) * 1000;
    }
    if let Some(offset_ms) = info.offset_ms {
        return (time_util::epoch_from_utc(y, mo, d, hour, minute, 0) - offset_ms / 1000) * 1000;
    }
    zoned_wall_to_utc(&info.zone, y, mo, d, hour, minute) * 1000
}

fn zone_of(part: &str) -> Option<ZoneInfo> {
    let trimmed = part.trim();
    let lower = trimmed.to_lowercase();
    let without_time = lower
        .strip_suffix(" time")
        .map(str::trim)
        .unwrap_or(trimmed);
    if without_time.is_empty() {
        None
    } else {
        resolve_zone_info(without_time)
    }
}

fn split_meridiem(text: &str) -> (&str, Option<String>) {
    for suffix in ["a.m.", "p.m.", "am", "pm"] {
        if let Some(rest) = text.strip_suffix(suffix) {
            return (rest.trim(), Some(suffix.replace('.', "")));
        }
    }
    (text.trim(), None)
}

fn parse_clock_minute(minute: Option<&str>) -> Option<u32> {
    let Some(minute) = minute else {
        return Some(0);
    };
    if minute.is_empty() || minute.len() > 2 || !minute.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let minute: u32 = minute.parse().ok()?;
    (minute <= 59).then_some(minute)
}

fn apply_meridiem(hour: u32, minute: u32, meridiem: Option<&str>) -> Option<(u32, u32)> {
    let Some(mer) = meridiem else {
        return (hour <= 23).then_some((hour, minute));
    };
    if !(1..=12).contains(&hour) {
        return None;
    }
    if mer.starts_with("pm") && hour != 12 {
        return Some((hour + 12, minute));
    }
    if mer.starts_with("am") && hour == 12 {
        return Some((0, minute));
    }
    Some((hour, minute))
}

fn clock_of(part: &str) -> Option<(u32, u32)> {
    let lower = part.trim().to_lowercase();
    if lower == "noon" {
        return Some((12, 0));
    }
    if lower == "midnight" {
        return Some((0, 0));
    }
    let (text, meridiem) = split_meridiem(&lower);
    let (hour_text, minute_text) = match text.split_once(':') {
        Some((hour, minute)) => (hour.trim(), Some(minute.trim())),
        None => (text, None),
    };
    if hour_text.is_empty()
        || hour_text.len() > 2
        || !hour_text.chars().all(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    let hour: u32 = hour_text.parse().ok()?;
    let minute = parse_clock_minute(minute_text)?;
    apply_meridiem(hour, minute, meridiem.as_deref())
}

struct Left {
    clock: Option<(u32, u32)>,
    zone: Option<ZoneInfo>,
}

fn left_side(part: &str) -> Option<Left> {
    let trimmed = part.trim();
    let lower = trimmed.to_lowercase();
    let without_now = if lower == "now" {
        ""
    } else if lower.starts_with("now ") || lower.starts_with("now\t") {
        trimmed[3..].trim()
    } else {
        trimmed
    };
    if without_now.is_empty() {
        return Some(Left {
            clock: None,
            zone: None,
        });
    }
    if let Some(zone) = zone_of(without_now) {
        return Some(Left {
            clock: None,
            zone: Some(zone),
        });
    }
    let words: Vec<&str> = without_now.split_whitespace().collect();
    for i in (0..words.len()).rev() {
        let clock_text = words[..=i].join(" ");
        let Some(clock) = clock_of(&clock_text) else {
            continue;
        };
        let rest = words[i + 1..].join(" ");
        let zone = if rest.is_empty() {
            None
        } else {
            match zone_of(&rest) {
                Some(found) => Some(found),
                None => return None,
            }
        };
        return Some(Left {
            clock: Some(clock),
            zone,
        });
    }
    if lower == "now" {
        Some(Left {
            clock: None,
            zone: None,
        })
    } else {
        None
    }
}

fn date_of_side(side: &Left, now_ms: i64) -> i64 {
    match side.clock {
        Some((hour, minute)) => instant_for(
            side.zone.as_ref().unwrap_or(&ZoneInfo::local()),
            hour,
            minute,
            now_ms,
        ),
        None => now_ms,
    }
}

struct Separator {
    start: usize,
    end: usize,
    word: String,
}

fn find_separator(s: &str) -> Option<Separator> {
    let bytes = s.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        let mut end = start;
        while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
            end += 1;
        }
        let word = s[start..end].to_lowercase();
        if matches!(word.as_str(), "to" | "in" | "at" | "→" | "->" | "=") {
            let before_ws = start > 0;
            let after_ws = end < bytes.len();
            if before_ws && after_ws {
                let left_ws = bytes[start - 1].is_ascii_whitespace();
                let right_ws = bytes[end].is_ascii_whitespace();
                if left_ws && right_ws {
                    return Some(Separator { start, end, word });
                }
            }
        }
        start = end;
        while start < bytes.len() && bytes[start].is_ascii_whitespace() {
            start += 1;
        }
    }
    None
}

fn strip_spoken_opener(text: &str) -> String {
    let lower = text.to_lowercase();
    let candidates = [
        "what's the time",
        "what’s the time",
        "whats the time",
        "what time is it",
        "what time",
        "current time",
        "the time",
        "time",
    ];
    for candidate in candidates {
        if lower.starts_with(candidate) {
            let rest = text[candidate.len()..].trim_start();
            let rest_lower = rest.to_lowercase();
            for lead in ["in ", "at ", "for "] {
                if rest_lower.starts_with(lead) {
                    return format!("now in {}", rest[lead.len()..].trim());
                }
            }
        }
    }
    text.trim().to_string()
}

fn parsed_now(to: ZoneInfo, now_ms: i64) -> Parsed {
    Parsed {
        epoch_ms: now_ms,
        from: ZoneInfo::local(),
        to,
    }
}

fn parse_separator_query(s: &str, sep: &Separator, now_ms: i64) -> Option<Parsed> {
    let left = s[..sep.start].trim();
    let right = s[sep.end..].trim();
    let to = zone_of(right)?;
    if left.is_empty() {
        return Some(parsed_now(to, now_ms));
    }
    let side = left_side(left)?;
    let directional = matches!(sep.word.as_str(), "to" | "→" | "->" | "=");
    if !directional
        && let Some((hour, minute)) = side.clock
        && side.zone.is_none()
    {
        return Some(Parsed {
            epoch_ms: instant_for(&to, hour, minute, now_ms),
            from: to,
            to: ZoneInfo::local(),
        });
    }
    let date = date_of_side(&side, now_ms);
    Some(Parsed {
        epoch_ms: date,
        from: side.zone.unwrap_or_else(ZoneInfo::local),
        to,
    })
}

fn parse_leading_zone(s: &str, now_ms: i64) -> Option<Parsed> {
    let lower = s.to_lowercase();
    for lead in ["to ", "in ", "at ", "→ ", "-> ", "= "] {
        if lower.starts_with(lead) {
            let rest = s[lead.len()..].trim();
            if let Some(to) = zone_of(rest) {
                return Some(parsed_now(to, now_ms));
            }
        }
    }
    let lower_trimmed = s.trim().to_lowercase();
    if let Some(prefix) = lower_trimmed.strip_suffix(" time")
        && let Some(to) = zone_of(prefix)
    {
        return Some(parsed_now(to, now_ms));
    }
    None
}

fn parse_clock_zone(s: &str, now_ms: i64) -> Option<Parsed> {
    let words: Vec<&str> = s.split_whitespace().collect();
    if words.len() < 2 {
        return None;
    }
    let first = words[0];
    let rest = words[1..].join(" ");
    if !(first.eq_ignore_ascii_case("now") || clock_of(first).is_some()) {
        return None;
    }
    let zone = zone_of(&rest)?;
    let side = left_side(first)?;
    if let Some((hour, minute)) = side.clock {
        return Some(Parsed {
            epoch_ms: instant_for(&zone, hour, minute, now_ms),
            from: zone,
            to: ZoneInfo::local(),
        });
    }
    Some(parsed_now(zone, now_ms))
}

fn parse_time_query(q: &str, now_ms: i64) -> Option<Parsed> {
    let s = strip_spoken_opener(q);
    if s.is_empty() {
        return None;
    }
    if let Some(sep) = find_separator(&s) {
        return parse_separator_query(&s, &sep, now_ms);
    }
    parse_leading_zone(&s, now_ms).or_else(|| parse_clock_zone(&s, now_ms))
}

/// Convert a time-zone query to zero or one row at a fixed clock.
pub fn time_convert_at(q: &str, now_ms: i64) -> Vec<LauncherRow> {
    let Some(parsed) = parse_time_query(q, now_ms) else {
        return Vec::new();
    };
    let title = format!(
        "{} → {}",
        fmt_zone(&parsed.from, parsed.epoch_ms, false),
        fmt_zone(&parsed.to, parsed.epoch_ms, false)
    );
    let from_day = day_key(&parsed.from, parsed.epoch_ms);
    let to_day = day_key(&parsed.to, parsed.epoch_ms);
    let description = if from_day == to_day {
        to_day
    } else {
        format!("{from_day} → {to_day}")
    };
    vec![
        LauncherRow::new("time", title, RowCategory::Time)
            .description(description)
            .icon("x-office-calendar")
            .action(RowAction::Preview),
    ]
}

/// Convert a time-zone query using the current clock.
pub fn time_convert(q: &str) -> Vec<LauncherRow> {
    time_convert_at(q, tinshell_app::localtime::now_ms())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: i64 = 1_700_000_000_000;

    fn rows(q: &str) -> Vec<LauncherRow> {
        time_convert_at(q, NOON)
    }

    fn count(q: &str) -> usize {
        rows(q).len()
    }

    #[test]
    fn shapes_answer_or_refuse() {
        for q in [
            "local to tokyo",
            "tokyo to est",
            "to tokyo",
            "in jst",
            "what time is it in tokyo",
            "time in oslo",
            "tokyo time",
            "now tokyo",
            "9pm tokyo",
            "9pm at tokyo",
            "9pm tokyo to est",
            "9pm to utc",
            "now utc to pst",
            "noon est to utc",
            "midnight utc to est",
            "9:30 am jst to utc",
            "21:00 jst to utc",
            "utc+5:30 to local",
            "europe/london to tokyo",
        ] {
            assert_eq!(count(q), 1, "query {q}");
        }
        for q in [
            "tokyo",
            "9pm",
            "10 usd to cad",
            "5 kg to lb",
            "you to cat",
            "25:99 jst to utc",
            "13pm jst to utc",
            "",
        ] {
            assert_eq!(count(q), 0, "query {q}");
        }
    }

    #[test]
    fn in_and_clock_only_zone_read_from_that_zone() {
        assert!(rows("9pm in tokyo")[0].title.starts_with("9:00 PM JST"));
        assert!(rows("9pm tokyo")[0].title.starts_with("9:00 PM JST"));
    }

    #[test]
    fn rows_have_arrow_and_description() {
        let row = &rows("9pm utc to est")[0];
        assert!(row.title.contains('→'));
        assert!(row.description.is_some());
        assert_eq!(row.category, RowCategory::Time);
        assert_eq!(row.action, RowAction::Preview);
    }
}
