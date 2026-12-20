//! Local wall-clock formatting for the greeter clock.
//!
//! strftime is not available in safe std, and the configured formats use a
//! small set of keys. The timezone offset is read from the TZif file at
//! `/etc/localtime` so the clock matches the system's local time.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq)]
struct Zone {
    transitions: Vec<i64>,
    transition_types: Vec<u8>,
    offsets: Vec<i64>,
    default_offset: i64,
}

fn read_be_i32(bytes: &[u8]) -> i64 {
    i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as i64
}

fn read_be_i64(bytes: &[u8]) -> i64 {
    i64::from_be_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}

fn parse_tzif(bytes: &[u8]) -> Option<Zone> {
    if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
        return None;
    }
    let version = bytes[4];
    let counts = |offset: usize| -> Option<(usize, usize, usize, usize, usize, usize)> {
        if bytes.len() < offset + 44 {
            return None;
        }
        Some((
            u32::from_be_bytes([
                bytes[offset + 20],
                bytes[offset + 21],
                bytes[offset + 22],
                bytes[offset + 23],
            ]) as usize,
            u32::from_be_bytes([
                bytes[offset + 24],
                bytes[offset + 25],
                bytes[offset + 26],
                bytes[offset + 27],
            ]) as usize,
            u32::from_be_bytes([
                bytes[offset + 28],
                bytes[offset + 29],
                bytes[offset + 30],
                bytes[offset + 31],
            ]) as usize,
            u32::from_be_bytes([
                bytes[offset + 32],
                bytes[offset + 33],
                bytes[offset + 34],
                bytes[offset + 35],
            ]) as usize,
            u32::from_be_bytes([
                bytes[offset + 36],
                bytes[offset + 37],
                bytes[offset + 38],
                bytes[offset + 39],
            ]) as usize,
            u32::from_be_bytes([
                bytes[offset + 40],
                bytes[offset + 41],
                bytes[offset + 42],
                bytes[offset + 43],
            ]) as usize,
        ))
    };
    let (isgmt1, isstd1, leap1, time1, type1, char1) = counts(0)?;
    let mut data_offset = 44 + time1 * 4 + time1 + type1 * 6 + char1 + leap1 * 8 + isstd1 + isgmt1;
    let (time_count, type_count, is_64) = if version == b'2' || version == b'3' || version == b'4' {
        if bytes.len() < data_offset + 44 {
            return None;
        }
        let (isgmt2, isstd2, leap2, time2, type2, char2) = counts(data_offset)?;
        data_offset += 44;
        let _ = (isgmt2, isstd2, leap2, char2);
        (time2, type2, true)
    } else {
        (time1, type1, false)
    };
    let time_width = if is_64 { 8 } else { 4 };
    let mut cursor = data_offset;
    if bytes.len() < cursor + time_count * time_width + time_count + type_count * 6 {
        return None;
    }
    let mut transitions = Vec::with_capacity(time_count);
    for _ in 0..time_count {
        transitions.push(if is_64 {
            read_be_i64(&bytes[cursor..cursor + 8])
        } else {
            read_be_i32(&bytes[cursor..cursor + 4])
        });
        cursor += time_width;
    }
    let transition_types = bytes[cursor..cursor + time_count].to_vec();
    cursor += time_count;
    let mut offsets = Vec::with_capacity(type_count);
    for _ in 0..type_count {
        offsets.push(read_be_i32(&bytes[cursor..cursor + 4]));
        cursor += 6;
    }
    let default_offset = offsets
        .iter()
        .copied()
        .find(|offset| *offset != 0)
        .or_else(|| offsets.first().copied())
        .unwrap_or(0);
    Some(Zone {
        transitions,
        transition_types,
        offsets,
        default_offset,
    })
}

fn system_zone() -> &'static Zone {
    static ZONE: OnceLock<Zone> = OnceLock::new();
    ZONE.get_or_init(|| {
        std::fs::read("/etc/localtime")
            .ok()
            .and_then(|bytes| parse_tzif(&bytes))
            .unwrap_or(Zone {
                transitions: Vec::new(),
                transition_types: Vec::new(),
                offsets: Vec::new(),
                default_offset: 0,
            })
    })
}

/// Local offset from UTC in seconds at the given epoch seconds.
pub fn local_offset_seconds(epoch: i64) -> i64 {
    let zone = system_zone();
    if zone.transitions.is_empty() {
        return zone.default_offset;
    }
    let index = zone
        .transitions
        .partition_point(|transition| *transition <= epoch);
    if index == 0 {
        return zone.default_offset;
    }
    let type_index = zone.transition_types[index - 1] as usize;
    zone.offsets
        .get(type_index)
        .copied()
        .unwrap_or(zone.default_offset)
}

/// Civil date and time components in an offset from UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub weekday: u32,
}

fn civil_from_epoch(epoch: i64, offset: i64) -> Civil {
    let local = epoch + offset;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let hour = (secs / 3600) as u32;
    let minute = ((secs % 3600) / 60) as u32;
    let second = (secs % 60) as u32;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    let weekday = (days + 4).rem_euclid(7) as u32;
    Civil {
        year,
        month,
        day,
        hour,
        minute,
        second,
        weekday,
    }
}

/// Epoch seconds for a `SystemTime`, clamped before 1970 to zero.
pub fn epoch_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(error) => -(error.duration().as_secs() as i64),
    }
}

/// Format an epoch time in an explicit offset with the strftime keys the
/// greeter config uses.
pub fn format_local(epoch: i64, offset: i64, format: &str) -> String {
    let civil = civil_from_epoch(epoch, offset);
    let weekdays = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut out = String::new();
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        let mut no_pad = false;
        let mut spec = match chars.next() {
            Some(character) => character,
            None => {
                out.push('%');
                break;
            }
        };
        if spec == '-' {
            no_pad = true;
            spec = match chars.next() {
                Some(character) => character,
                None => {
                    out.push('%');
                    out.push('-');
                    break;
                }
            };
        }
        match spec {
            'H' => out.push_str(&format!("{:02}", civil.hour)),
            'M' => out.push_str(&format!("{:02}", civil.minute)),
            'S' => out.push_str(&format!("{:02}", civil.second)),
            'I' => {
                let hour = civil.hour % 12;
                out.push_str(&format!("{:02}", if hour == 0 { 12 } else { hour }));
            }
            'p' => out.push_str(if civil.hour < 12 { "AM" } else { "PM" }),
            'a' => out.push_str(weekdays[civil.weekday as usize]),
            'A' => out.push_str(match civil.weekday {
                0 => "Sunday",
                1 => "Monday",
                2 => "Tuesday",
                3 => "Wednesday",
                4 => "Thursday",
                5 => "Friday",
                _ => "Saturday",
            }),
            'b' | 'h' => out.push_str(months[(civil.month - 1) as usize]),
            'B' => out.push_str(match civil.month {
                1 => "January",
                2 => "February",
                3 => "March",
                4 => "April",
                5 => "May",
                6 => "June",
                7 => "July",
                8 => "August",
                9 => "September",
                10 => "October",
                11 => "November",
                _ => "December",
            }),
            'd' => out.push_str(&if no_pad {
                format!("{}", civil.day)
            } else {
                format!("{:02}", civil.day)
            }),
            'e' => out.push_str(&if no_pad {
                format!("{}", civil.day)
            } else {
                format!("{:2}", civil.day)
            }),
            'm' => out.push_str(&if no_pad {
                format!("{}", civil.month)
            } else {
                format!("{:02}", civil.month)
            }),
            'Y' => out.push_str(&format!("{}", civil.year)),
            'y' => out.push_str(&format!("{:02}", civil.year.rem_euclid(100))),
            'F' => out.push_str(&format!(
                "{:04}-{:02}-{:02}",
                civil.year, civil.month, civil.day
            )),
            'R' => out.push_str(&format!("{:02}:{:02}", civil.hour, civil.minute)),
            'T' => out.push_str(&format!(
                "{:02}:{:02}:{:02}",
                civil.hour, civil.minute, civil.second
            )),
            '%' => out.push('%'),
            other => {
                out.push('%');
                if no_pad {
                    out.push('-');
                }
                out.push(other);
            }
        }
    }
    out
}

/// Current epoch seconds.
pub fn now_epoch() -> i64 {
    epoch_seconds(SystemTime::now())
}

/// Current wall clock in epoch milliseconds. Fractional milliseconds carry
/// the sub-second phase used to align the next clock tick.
pub fn now_epoch_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i64,
        Err(error) => -(error.duration().as_millis() as i64),
    }
}

/// Milliseconds from `epoch_ms` until the next whole wall-clock second.
pub fn millis_until_next_second(epoch_ms: i64) -> u64 {
    let rem = epoch_ms.rem_euclid(1000) as u64;
    if rem == 0 { 1000 } else { 1000 - rem }
}

/// Format the current local time with the given time and date formats.
pub fn clock_strings(epoch: i64, time_format: &str, date_format: &str) -> (String, String) {
    let offset = local_offset_seconds(epoch);
    (
        format_local(epoch, offset, time_format),
        format_local(epoch, offset, date_format),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_conversion_handles_epoch_dates_and_time() {
        let civil = civil_from_epoch(0, 0);
        assert_eq!(
            (
                civil.year,
                civil.month,
                civil.day,
                civil.hour,
                civil.minute,
                civil.second
            ),
            (1970, 1, 1, 0, 0, 0)
        );
        assert_eq!(civil.weekday, 4);
        let later = civil_from_epoch(1_722_988_800, 0);
        assert_eq!((later.year, later.month, later.day), (2024, 8, 7));
        assert_eq!(later.hour, 0);
        let shifted = civil_from_epoch(0, 3600);
        assert_eq!(shifted.hour, 1);
    }

    #[test]
    fn default_formats_match_the_clock_and_date_keys() {
        let epoch = 1_722_988_800 + 9 * 3600 + 5 * 60;
        assert_eq!(format_local(epoch, 0, "%H:%M"), "09:05");
        assert_eq!(format_local(epoch, 0, "%a, %b %-e"), "Wed, Aug 7");
        assert_eq!(format_local(epoch, 0, "%F %T"), "2024-08-07 09:05:00");
        assert_eq!(format_local(epoch, 0, "%I:%M %p"), "09:05 AM");
        assert_eq!(format_local(epoch, 0, "100%%"), "100%");
        let (time, date) = clock_strings(epoch, "%H:%M", "%a, %b %-e");
        assert_eq!(time.len(), 5);
        assert!(!date.is_empty());
    }

    #[test]
    fn next_second_delay_aligns_to_the_wall_boundary() {
        assert_eq!(millis_until_next_second(1_000), 1000);
        assert_eq!(millis_until_next_second(1_250), 750);
        assert_eq!(millis_until_next_second(1_999), 1);
    }

    #[test]
    fn tzif_parser_reads_transitions_and_offsets() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TZif2");
        bytes.extend_from_slice(&[0u8; 15]);
        for count in [0u32, 0, 0, 1, 2, 0] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        // Version 1 block: one 4-byte transition, one type index, two ttinfo.
        bytes.extend_from_slice(&0i32.to_be_bytes());
        bytes.push(1);
        bytes.extend_from_slice(&0i32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(&3600i32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        // Version 2 header.
        bytes.extend_from_slice(b"TZif2");
        bytes.extend_from_slice(&[0u8; 15]);
        for count in [0u32, 0, 0, 2, 2, 0] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&0i64.to_be_bytes());
        bytes.extend_from_slice(&1_000i64.to_be_bytes());
        bytes.push(0);
        bytes.push(1);
        bytes.extend_from_slice(&0i32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(&3600i32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        let zone = parse_tzif(&bytes).unwrap();
        assert_eq!(zone.transitions, vec![0, 1000]);
        assert_eq!(zone.offsets, vec![0, 3600]);
        assert_eq!(zone.transition_types, vec![0, 1]);
        assert_eq!(parse_tzif(b"not tzif"), None);
    }
}
