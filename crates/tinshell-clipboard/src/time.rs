//! Timestamp formatting for metadata lines and picker labels.

use std::env;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Convert epoch milliseconds to a UTC civil date and time.
fn civil_from_epoch_ms(ts_ms: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let secs = ts_ms.div_euclid(1000);
    let millis = ts_ms.rem_euclid(1000) as u32;
    let days = secs.div_euclid(86_400);
    let time = secs.rem_euclid(86_400) as u32;
    let hour = time / 3600;
    let minute = (time % 3600) / 60;
    let second = time % 60;

    // Civil date from days since 1970-01-01, proleptic Gregorian.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day, hour, minute, second, millis)
}

/// Format milliseconds as the ISO string used in metadata lines.
pub fn format_iso(ts_ms: i64) -> String {
    let (year, month, day, hour, minute, second, millis) = civil_from_epoch_ms(ts_ms);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Read an i32 big-endian at `offset`.
fn read_be_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(i32::from_be_bytes(slice.try_into().ok()?))
}

/// Read an i64 big-endian at `offset`.
fn read_be_i64(bytes: &[u8], offset: usize) -> Option<i64> {
    let slice = bytes.get(offset..offset + 8)?;
    Some(i64::from_be_bytes(slice.try_into().ok()?))
}

/// Read a u32 big-endian at `offset`.
fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes(slice.try_into().ok()?))
}

struct TzifBlock {
    transitions: Vec<i64>,
    indices: Vec<u8>,
    offsets: Vec<i32>,
    is_dst: Vec<u8>,
}

fn parse_tzif_block(bytes: &[u8], start: usize, wide: bool) -> Option<(TzifBlock, usize)> {
    let header = bytes.get(start..start + 44)?;
    if &header[0..4] != b"TZif" {
        return None;
    }
    let isutcnt = read_be_u32(header, 20)? as usize;
    let isstdcnt = read_be_u32(header, 24)? as usize;
    let leapcnt = read_be_u32(header, 28)? as usize;
    let timecnt = read_be_u32(header, 32)? as usize;
    let typecnt = read_be_u32(header, 36)? as usize;
    let charcnt = read_be_u32(header, 40)? as usize;

    let mut cursor = start + 44;
    let mut transitions = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        let value = if wide {
            read_be_i64(bytes, cursor)?
        } else {
            i64::from(read_be_i32(bytes, cursor)?)
        };
        transitions.push(value);
        cursor += if wide { 8 } else { 4 };
    }
    let indices = bytes.get(cursor..cursor + timecnt)?.to_vec();
    cursor += timecnt;
    let mut offsets = Vec::with_capacity(typecnt);
    let mut is_dst = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        offsets.push(read_be_i32(bytes, cursor)?);
        is_dst.push(*bytes.get(cursor + 4)?);
        cursor += 6;
    }
    cursor += charcnt;
    cursor += leapcnt * if wide { 12 } else { 8 };
    cursor += isstdcnt + isutcnt;
    Some((
        TzifBlock {
            transitions,
            indices,
            offsets,
            is_dst,
        },
        cursor,
    ))
}

fn tzif_offset(bytes: &[u8], epoch_secs: i64) -> Option<i32> {
    if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
        return None;
    }
    let version = bytes[4];
    let (block, next) = if version == b'2' || version == b'3' {
        let (_, after_v1) = parse_tzif_block(bytes, 0, false)?;
        parse_tzif_block(bytes, after_v1, true)?
    } else {
        parse_tzif_block(bytes, 0, false)?
    };
    let _ = next;
    if block.offsets.is_empty() {
        return None;
    }
    let mut chosen = block.is_dst.iter().position(|flag| *flag == 0).unwrap_or(0);
    for (index, transition) in block.transitions.iter().enumerate() {
        if *transition <= epoch_secs {
            if let Some(kind) = block.indices.get(index) {
                chosen = usize::from(*kind);
            }
        } else {
            break;
        }
    }
    block.offsets.get(chosen).copied()
}

/// Local timezone offset in seconds at `epoch_secs`, read from the TZif file.
/// Falls back to UTC when no zone file can be read.
pub fn local_offset_seconds(epoch_secs: i64) -> i32 {
    let path = match env::var("TZ") {
        Ok(value) if value.starts_with(':') => value[1..].to_string(),
        Ok(value) if value.starts_with('/') => value,
        Ok(value) if !value.is_empty() => {
            if value == "UTC" || value == "GMT" {
                return 0;
            }
            format!("/usr/share/zoneinfo/{value}")
        }
        _ => "/etc/localtime".to_string(),
    };
    fs::read(&path)
        .ok()
        .and_then(|bytes| tzif_offset(&bytes, epoch_secs))
        .unwrap_or_default()
}

/// Picker timestamp with a supplied local offset in seconds. Today's rows
/// show `HH:MM`; earlier rows show `MM/DD HH:MM`.
pub fn format_picker_ts_with_offset(ts_ms: i64, now_ms: i64, offset_seconds: i32) -> String {
    let offset_ms = i64::from(offset_seconds) * 1000;
    let (year, month, day, hour, minute, ..) = civil_from_epoch_ms(ts_ms + offset_ms);
    let (ny, nm, nd, ..) = civil_from_epoch_ms(now_ms + offset_ms);
    if year == ny && month == nm && day == nd {
        format!("{hour:02}:{minute:02}")
    } else {
        format!("{month:02}/{day:02} {hour:02}:{minute:02}")
    }
}

/// Picker timestamp in the system local timezone.
pub fn format_picker_ts(ts_ms: i64, now_ms: i64) -> String {
    let offset = local_offset_seconds(ts_ms.div_euclid(1000));
    format_picker_ts_with_offset(ts_ms, now_ms, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_matches_utc_shape_and_epoch() {
        assert_eq!(format_iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_iso(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn picker_time_uses_time_only_for_today() {
        let now = 1_700_000_000_000;
        assert_eq!(format_picker_ts_with_offset(now - 60_000, now, 0), "22:12");
        assert_eq!(
            format_picker_ts_with_offset(now - 86_400_000, now, 0),
            "11/13 22:13"
        );
    }

    #[test]
    fn offset_shifts_local_date_across_midnight() {
        let now = 1_700_000_000_000; // 2023-11-14T22:13:20Z
        let ts = now - 600_000;
        assert_eq!(format_picker_ts_with_offset(ts, now, 2 * 3600), "00:03");
        assert_eq!(format_picker_ts_with_offset(ts, now, 0), "22:03");
        assert_eq!(
            format_picker_ts_with_offset(now - 86_400_000, now, 2 * 3600),
            "11/14 00:13"
        );
    }

    #[test]
    fn synthetic_tzif_transition_selects_offset() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TZif2");
        bytes.extend_from_slice(&[0u8; 15]);
        // counts: isutcnt, isstdcnt, leapcnt, timecnt, typecnt, charcnt
        for count in [0u32, 0, 0, 1, 2, 1] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&0_i32.to_be_bytes());
        bytes.push(1);
        bytes.extend_from_slice(&0_i32.to_be_bytes());
        bytes.push(0);
        bytes.push(0);
        bytes.extend_from_slice(&3600_i32.to_be_bytes());
        bytes.push(1);
        bytes.push(0);
        bytes.push(b'U');
        // Second 64-bit block header.
        bytes.extend_from_slice(b"TZif2");
        bytes.extend_from_slice(&[0u8; 15]);
        for count in [0u32, 0, 0, 2, 2, 1] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&0_i64.to_be_bytes());
        bytes.extend_from_slice(&100_i64.to_be_bytes());
        bytes.push(0);
        bytes.push(1);
        for (offset, dst) in [(0_i32, 0_u8), (3600_i32, 1_u8)] {
            bytes.extend_from_slice(&offset.to_be_bytes());
            bytes.push(dst);
            bytes.push(0);
        }
        bytes.push(b'U');
        assert_eq!(tzif_offset(&bytes, -5), Some(0));
        assert_eq!(tzif_offset(&bytes, 50), Some(0));
        assert_eq!(tzif_offset(&bytes, 150), Some(3600));
    }
}
