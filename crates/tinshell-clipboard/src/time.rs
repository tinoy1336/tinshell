//! Timestamp formatting for metadata lines and picker labels.

use std::time::{SystemTime, UNIX_EPOCH};

use tinshell_app::localtime::local_offset_seconds;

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
}
