//! On-demand frame cadence measurement and the per-run TSV log.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tinshell_paths::Paths;
use tinshell_window::{WindowKind, WindowSpec};

use crate::event::OutputInfo;

/// Default measurement duration in seconds.
pub const DEFAULT_SECONDS: u64 = 5;
/// Upper bound for one measurement in seconds.
pub const MAX_SECONDS: u64 = 60;
/// A frame interval above this ends the run early.
pub const STALL_US: u64 = 1_500_000;
/// Display period bucket for a 60 Hz deadline.
pub const PERIOD_60HZ_US: u64 = 16_700;
/// Display period bucket for a 30 Hz deadline.
pub const PERIOD_30HZ_US: u64 = 33_400;
/// Missing no-frame report note.
pub const NO_FRAME_NOTE: &str = "the window delivered no frame (surface not being drawn)";
/// First line written to a new frame-runs TSV file.
pub const RESULTS_HEADER: &str = "ts_iso\twindow\tseconds\tframes\tfps\tmean_ms\tp50_ms\tp95_ms\tworst_ms\tmissed_60hz\tmissed_30hz";

/// Parsed `debug frames [seconds] [window-label-prefix]` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameRequest {
    pub seconds: u64,
    pub prefix: String,
}

/// Parse and validate the optional duration and window prefix.
pub fn parse_frame_request(args: &[String]) -> Result<FrameRequest, String> {
    let raw = match args.first() {
        Some(text) => text
            .trim()
            .parse::<f64>()
            .map_err(|_| "usage: debug frames [seconds] [window-label-prefix]".to_string())?,
        None => DEFAULT_SECONDS as f64,
    };
    if !raw.is_finite() || raw <= 0.0 {
        return Err("usage: debug frames [seconds] [window-label-prefix]".to_string());
    }
    let seconds = raw.floor().min(MAX_SECONDS as f64) as u64;
    let prefix = args.get(1).cloned().unwrap_or_default();
    Ok(FrameRequest { seconds, prefix })
}

/// Window label used for prefix selection and reports: layer namespace, then
/// app id, then title.
pub fn window_label(spec: &WindowSpec) -> String {
    match &spec.kind {
        WindowKind::Layer(layer) => non_empty_or_unnamed(&layer.namespace),
        WindowKind::Xdg { app_id, title, .. } => {
            if !app_id.is_empty() {
                app_id.clone()
            } else {
                non_empty_or_unnamed(title)
            }
        }
        WindowKind::SessionLock(lock) => non_empty_or_unnamed(&lock.app_id),
        WindowKind::InputPanel { app_id, .. } => non_empty_or_unnamed(app_id),
    }
}

fn non_empty_or_unnamed(value: &str) -> String {
    if value.is_empty() {
        "unnamed".to_string()
    } else {
        value.to_string()
    }
}

/// Frame-runs log path under the configured state directory.
pub fn results_path(paths: &Paths) -> PathBuf {
    paths.state_dir.join("frame-runs.tsv")
}

/// Frame presentation recorder for one measurement.
#[derive(Debug, Default, Clone)]
pub struct FrameRecorder {
    last_frame: Option<Instant>,
    intervals_us: Vec<u64>,
}

/// Outcome of one presented frame timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameRecord {
    First,
    Interval(u64),
    Skipped,
    Stalled(u64),
}

impl FrameRecorder {
    /// Record one presented frame and return its interval status.
    pub fn record(&mut self, at: Instant) -> FrameRecord {
        let Some(last) = self.last_frame else {
            self.last_frame = Some(at);
            return FrameRecord::First;
        };
        let delta = at
            .saturating_duration_since(last)
            .as_micros()
            .min(u128::from(u64::MAX)) as u64;
        self.last_frame = Some(at);
        if delta == 0 {
            return FrameRecord::Skipped;
        }
        self.intervals_us.push(delta);
        if delta > STALL_US {
            FrameRecord::Stalled(delta)
        } else {
            FrameRecord::Interval(delta)
        }
    }

    /// Recorded frame intervals in presentation order.
    pub fn intervals_us(&self) -> &[u64] {
        &self.intervals_us
    }
}

/// Summary statistics for one measurement run.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameStats {
    pub frames: usize,
    pub fps: f64,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub worst_ms: f64,
    pub best_ms: f64,
    pub missed_60hz: usize,
    pub missed_30hz: usize,
}

fn percentile(sorted: &[u64], fraction: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let index = ((sorted.len() as f64 * fraction).floor() as usize).min(sorted.len() - 1);
    sorted[index]
}

/// Compute stats from recorded intervals and elapsed wall time.
pub fn compute_stats(intervals_us: &[u64], elapsed: Duration) -> Option<FrameStats> {
    if intervals_us.is_empty() {
        return None;
    }
    let mut sorted = intervals_us.to_vec();
    sorted.sort_unstable();
    let frames = intervals_us.len();
    let mean_us = intervals_us.iter().map(|value| *value as f64).sum::<f64>() / frames as f64;
    let elapsed_secs = elapsed.as_secs_f64();
    let fps = if elapsed_secs > 0.0 {
        frames as f64 / elapsed_secs
    } else {
        0.0
    };
    let missed_60hz = intervals_us
        .iter()
        .filter(|value| **value as f64 > PERIOD_60HZ_US as f64 * 1.5)
        .count();
    let missed_30hz = intervals_us
        .iter()
        .filter(|value| **value as f64 > PERIOD_30HZ_US as f64 * 1.5)
        .count();
    Some(FrameStats {
        frames,
        fps,
        mean_ms: mean_us / 1000.0,
        p50_ms: percentile(&sorted, 0.5) as f64 / 1000.0,
        p95_ms: percentile(&sorted, 0.95) as f64 / 1000.0,
        worst_ms: sorted[sorted.len() - 1] as f64 / 1000.0,
        best_ms: sorted[0] as f64 / 1000.0,
        missed_60hz,
        missed_30hz,
    })
}

/// Format a UTC epoch and local offset as `%FT%T%z`.
pub fn format_iso_local(epoch_secs: i64, offset_seconds: i32) -> String {
    let local = epoch_secs.saturating_add(i64::from(offset_seconds));
    let (year, month, day, hour, minute, second) = civil_from_epoch_secs(local);
    let sign = if offset_seconds < 0 { '-' } else { '+' };
    let absolute = offset_seconds.unsigned_abs();
    let offset_hour = absolute / 3600;
    let offset_minute = (absolute % 3600) / 60;
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{offset_hour:02}{offset_minute:02}"
    )
}

fn civil_from_epoch_secs(epoch_secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = epoch_secs.div_euclid(86_400);
    let time = epoch_secs.rem_euclid(86_400) as u32;
    let hour = time / 3600;
    let minute = (time % 3600) / 60;
    let second = time % 60;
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
    (year, month, day, hour, minute, second)
}

/// Format one TSV row with the v1 column order.
pub fn format_row(ts_iso: &str, label: &str, seconds: u64, stats: &FrameStats) -> String {
    format!(
        "{ts_iso}\t{label}\t{seconds}\t{}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{}\t{}",
        stats.frames,
        stats.fps,
        stats.mean_ms,
        stats.p50_ms,
        stats.p95_ms,
        stats.worst_ms,
        stats.missed_60hz,
        stats.missed_30hz
    )
}

/// Append one row, creating the file with its header when absent or empty.
pub fn append_tsv(path: &Path, row: &str) -> io::Result<()> {
    let previous = std::fs::read(path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let body = if previous.trim().is_empty() {
        format!("{RESULTS_HEADER}\n{row}\n")
    } else {
        format!("{}\n{row}\n", previous.trim_end())
    };
    tinshell_fs::write_atomic(path, body.as_bytes())
}

/// Report text when no frame interval was recorded.
pub fn report_no_frames(label: &str, elapsed: Duration, note: &str) -> String {
    format!(
        "window: {label}\nframes: none in {:.1}s — {note}",
        elapsed.as_secs_f64()
    )
}

/// Report text with measured frame statistics.
pub fn report_with_stats(
    label: &str,
    elapsed: Duration,
    stats: &FrameStats,
    note: Option<&str>,
    path: &Path,
    wrote: bool,
) -> String {
    let mut lines = vec![
        format!("window: {label}"),
        format!(
            "frames: {} over {:.1}s  →  {:.1} fps sustained",
            stats.frames,
            elapsed.as_secs_f64(),
            stats.fps
        ),
        format!(
            "intervals (ms): mean {:.1}  p50 {:.1}  p95 {:.1}  worst {:.1}  best {:.1}",
            stats.mean_ms, stats.p50_ms, stats.p95_ms, stats.worst_ms, stats.best_ms
        ),
        format!(
            "missed deadlines: {} past 1.5x60Hz, {} past 1.5x30Hz",
            stats.missed_60hz, stats.missed_30hz
        ),
    ];
    if let Some(note) = note {
        lines.push(format!("note: {note}"));
    }
    if wrote {
        lines.push(format!("logged to {}", path.display()));
    } else {
        lines.push(format!("note: could not write {}", path.display()));
    }
    lines.join("\n")
}

/// Note for a run ended by a stalled frame interval.
pub fn stall_note(delta_us: u64) -> String {
    format!(
        "stopped early: a frame took {:.1} ms",
        delta_us as f64 / 1000.0
    )
}

/// Forced repaint period from the fastest active output refresh rate.
pub fn frame_period(outputs: &[OutputInfo]) -> Duration {
    let refresh_mhz = outputs
        .iter()
        .map(|output| output.refresh_mhz)
        .filter(|value| *value > 0)
        .max()
        .unwrap_or(60_000) as u64;
    let nanos = (1_000_000_000_000u64 / refresh_mhz).clamp(1_000_000, 1_000_000_000);
    Duration::from_nanos(nanos)
}

#[cfg(test)]
mod tests;
