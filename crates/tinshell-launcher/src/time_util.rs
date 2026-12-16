//! Civil date arithmetic and TZif zone offsets for time formatting.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone)]
struct ZoneType {
    offset: i32,
    abbreviation: String,
}

#[derive(Debug, Clone)]
struct TzData {
    transitions: Vec<i64>,
    type_indices: Vec<u8>,
    types: Vec<ZoneType>,
}

fn be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn be_i64(bytes: &[u8], offset: usize) -> Option<i64> {
    let slice = bytes.get(offset..offset + 8)?;
    Some(i64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn parse_block(bytes: &[u8], start: usize, wide: bool) -> Option<TzData> {
    if bytes.get(start..start + 4)? != b"TZif" {
        return None;
    }
    let timecnt = be_u32(bytes, start + 32)? as usize;
    let typecnt = be_u32(bytes, start + 36)? as usize;
    let charcnt = be_u32(bytes, start + 40)? as usize;
    let mut cursor = start + 44;
    let time_width = if wide { 8 } else { 4 };
    let mut transitions = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        if wide {
            transitions.push(be_i64(bytes, cursor)?);
            cursor += 8;
        } else {
            transitions.push(be_u32(bytes, cursor)? as i32 as i64);
            cursor += 4;
        }
    }
    let type_indices = bytes.get(cursor..cursor + timecnt)?.to_vec();
    cursor += timecnt;
    let mut raw_types = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        let offset = be_u32(bytes, cursor)? as i32;
        let is_dst = *bytes.get(cursor + 4)?;
        let index = *bytes.get(cursor + 5)? as usize;
        cursor += 6;
        let _ = is_dst;
        raw_types.push((offset, index));
    }
    let _ = time_width;
    let chars = bytes.get(cursor..cursor + charcnt)?;
    let types = raw_types
        .into_iter()
        .map(|(offset, index)| {
            let tail = chars.get(index..).unwrap_or(&[]);
            let end = tail
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(tail.len());
            let abbreviation = String::from_utf8_lossy(&tail[..end]).into_owned();
            ZoneType {
                offset,
                abbreviation,
            }
        })
        .collect();
    Some(TzData {
        transitions,
        type_indices,
        types,
    })
}

fn parse_tzif(bytes: &[u8]) -> Option<TzData> {
    let version = *bytes.get(4)?;
    if version == b'2' || version == b'3' || version == b'4' {
        let first = parse_block(bytes, 0, false)?;
        let v1_len = {
            let timecnt = be_u32(bytes, 32)? as usize;
            let typecnt = be_u32(bytes, 36)? as usize;
            let leapcnt = be_u32(bytes, 28)? as usize;
            let charcnt = be_u32(bytes, 40)? as usize;
            let stdcnt = be_u32(bytes, 20)? as usize;
            let gmtcnt = be_u32(bytes, 24)? as usize;
            44 + timecnt * 4 + timecnt + typecnt * 6 + leapcnt * 8 + stdcnt + gmtcnt + charcnt
        };
        let _ = first;
        if let Some(second) = parse_block(bytes, v1_len, true) {
            return Some(second);
        }
    }
    parse_block(bytes, 0, false)
}

fn cache() -> &'static Mutex<HashMap<String, Option<TzData>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<TzData>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn zoneinfo_dir() -> &'static str {
    "/usr/share/zoneinfo"
}

fn resolve_zone_path(zone: &str) -> Option<String> {
    if zone.starts_with('/') {
        return Path::new(zone).is_file().then(|| zone.to_string());
    }
    let direct = format!("{}/{}", zoneinfo_dir(), zone);
    if Path::new(&direct).is_file() {
        return Some(direct);
    }
    let mut current = PathBuf::from(zoneinfo_dir());
    for part in zone.split('/') {
        let entries = fs::read_dir(&current).ok()?;
        let mut matched = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case(part) {
                matched = Some(entry.path());
                break;
            }
        }
        current = matched?;
    }
    current
        .is_file()
        .then(|| current.to_string_lossy().into_owned())
}

fn zone_data(zone: &str) -> Option<TzData> {
    let key = zone.to_string();
    if let Ok(map) = cache().lock()
        && let Some(found) = map.get(&key)
    {
        return found.clone();
    }
    let loaded = resolve_zone_path(zone)
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| parse_tzif(&bytes));
    if let Ok(mut map) = cache().lock() {
        map.insert(key, loaded.clone());
    }
    loaded
}

/// True when the zone names a readable TZif file or a table offset.
pub fn is_known_zone(zone: &str) -> bool {
    if zone.is_empty() || zone.contains("..") || zone.starts_with('/') {
        return false;
    }
    zone_data(zone).is_some()
}

/// Offset and abbreviation for an IANA zone at an epoch instant.
pub fn zone_offset_and_abbrev(zone: &str, epoch_secs: i64) -> Option<(i64, String)> {
    let data = zone_data(zone)?;
    if data.types.is_empty() {
        return None;
    }
    let mut index = 0usize;
    for (position, transition) in data.transitions.iter().enumerate() {
        if *transition <= epoch_secs {
            index = position;
        } else {
            break;
        }
    }
    let type_index = data.type_indices.get(index).copied().unwrap_or(0) as usize;
    let zone_type = data.types.get(type_index).or_else(|| data.types.first())?;
    Some((zone_type.offset as i64, zone_type.abbreviation.clone()))
}

/// Local zone path: `TZ` when set to a readable zone, else `/etc/localtime`.
pub fn local_zone_id() -> String {
    if let Ok(tz) = std::env::var("TZ")
        && !tz.is_empty()
    {
        let trimmed = tz.trim_start_matches(':');
        if is_known_zone(trimmed) {
            return trimmed.to_string();
        }
    }
    "/etc/localtime".to_string()
}

pub fn local_offset_and_abbrev(epoch_secs: i64) -> (i64, String) {
    let zone = local_zone_id();
    zone_offset_and_abbrev(&zone, epoch_secs).unwrap_or((0, "UTC".to_string()))
}

/// Days since 1970-01-01 for a civil date.
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date from days since 1970-01-01.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}

/// Civil date and time for an instant shifted by an offset in seconds.
pub fn civil_parts(epoch_secs: i64, offset_secs: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let shifted = epoch_secs + offset_secs;
    let days = shifted.div_euclid(86_400);
    let rem = shifted.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = (rem / 3600) as u32;
    let minute = ((rem % 3600) / 60) as u32;
    let second = (rem % 60) as u32;
    let weekday = (days + 4).rem_euclid(7) as u32;
    (year, month, day, hour, minute, second, weekday)
}

/// Epoch seconds for a UTC civil date and time.
pub fn epoch_from_utc(year: i64, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
    days_from_civil(year, month, day) * 86_400
        + hour as i64 * 3600
        + minute as i64 * 60
        + second as i64
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn pad2(value: u32) -> String {
    format!("{value:02}")
}

pub fn stamp(epoch_secs: i64, offset_secs: i64) -> String {
    let (year, month, day, hour, minute, second, _) = civil_parts(epoch_secs, offset_secs);
    format!(
        "{year:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        month, day, hour, minute, second
    )
}

pub fn weekday_name(weekday: u32) -> &'static str {
    ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][weekday as usize % 7]
}

pub fn month_name(month: u32) -> &'static str {
    [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(month.clamp(1, 12) - 1) as usize]
}

/// `h:mm AM` in a shifted zone.
pub fn clock_12h(epoch_secs: i64, offset_secs: i64) -> String {
    let (_year, _month, _day, hour, minute, _second, _weekday) =
        civil_parts(epoch_secs, offset_secs);
    let (hour12, suffix) = if hour == 0 {
        (12, "AM")
    } else if hour < 12 {
        (hour, "AM")
    } else if hour == 12 {
        (12, "PM")
    } else {
        (hour - 12, "PM")
    };
    format!("{hour12}:{minute:02} {suffix}")
}

/// ISO-8601 UTC string with millisecond precision.
pub fn iso_utc(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let (year, month, day, hour, minute, second, _) = civil_parts(seconds, 0);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}
