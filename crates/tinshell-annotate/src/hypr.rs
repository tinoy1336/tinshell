//! Cascade placement for editor windows and bounded compositor calls.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::window::CASCADE_STEP;

/// Hyprland command timeout in milliseconds.
pub const HYPRCTL_TIMEOUT_MS: u64 = 3_000;

/// Focused monitor box in logical layout pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Requests sent to Hyprland for placement.
pub trait HyprSource {
    fn monitors_json(&self) -> Option<String>;
    fn eval_rule(&self, code: &str) -> Result<(), String>;
}

/// Default Hyprland source backed by `hyprctl` with a bounded wait.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemHypr;

impl HyprSource for SystemHypr {
    fn monitors_json(&self) -> Option<String> {
        run_bounded("hyprctl", &["-j", "monitors"]).ok()
    }

    fn eval_rule(&self, code: &str) -> Result<(), String> {
        run_bounded("hyprctl", &["eval", code]).map(|_| ())
    }
}

fn run_bounded(program: &str, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let deadline = Instant::now() + Duration::from_millis(HYPRCTL_TIMEOUT_MS);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let output = child
                    .wait_with_output()
                    .map_err(|error| error.to_string())?;
                if output.status.success() {
                    return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
                }
                return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("hyprctl timed out".to_string());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// Read the focused monitor from a `hyprctl -j monitors` reply.
///
/// The monitor reports native pixels plus a scale and transform; layout space
/// divides by scale and swaps the axes on a quarter-turn transform.
pub fn monitor_box_from_json(text: &str) -> Option<MonitorBox> {
    let parsed: Value = serde_json::from_str(text).ok()?;
    let list = parsed.as_array()?;
    let monitor = list
        .iter()
        .find(|entry| entry.get("focused").and_then(Value::as_bool) == Some(true))
        .or_else(|| list.first())?;
    let width = monitor.get("width").and_then(Value::as_f64)?;
    let height = monitor.get("height").and_then(Value::as_f64)?;
    let scale = monitor
        .get("scale")
        .and_then(Value::as_f64)
        .filter(|value| *value > 0.0)
        .unwrap_or(1.0);
    let transformed = monitor
        .get("transform")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .rem_euclid(2)
        == 1;
    let w = ((if transformed { height } else { width }) / scale).round();
    let h = ((if transformed { width } else { height }) / scale).round();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    Some(MonitorBox {
        x: monitor.get("x").and_then(Value::as_f64).unwrap_or(0.0),
        y: monitor.get("y").and_then(Value::as_f64).unwrap_or(0.0),
        w,
        h,
    })
}

fn clamp_round(value: f64, min: f64, max: f64) -> f64 {
    let bounded = if max < min {
        min
    } else {
        value.clamp(min, max)
    };
    bounded.round()
}

/// Cascade slot for one new window inside a monitor box.
///
/// The origin is the compositor's centred float position. Each slot steps down
/// and right by one step, and slots wrap modulo the count that fits before the
/// far edge so a window never leaves the output.
pub fn cascade_target(slot: usize, mon: MonitorBox, size: (f64, f64)) -> (i64, i64) {
    let (w, h) = size;
    let base_x = clamp_round(mon.x + (mon.w - w) / 2.0, mon.x, mon.x + mon.w - w);
    let base_y = clamp_round(mon.y + (mon.h - h) / 2.0, mon.y, mon.y + mon.h - h);
    let slots_x = ((mon.x + mon.w - w - base_x) / CASCADE_STEP).floor() + 1.0;
    let slots_y = ((mon.y + mon.h - h - base_y) / CASCADE_STEP).floor() + 1.0;
    let slots = slots_x.min(slots_y).max(1.0);
    let k = (slot as f64) % slots;
    let x = clamp_round(base_x + k * CASCADE_STEP, mon.x, mon.x + mon.w - w);
    let y = clamp_round(base_y + k * CASCADE_STEP, mon.y, mon.y + mon.h - h);
    (x as i64, y as i64)
}

/// Escape regular-expression metacharacters for the Lua class match.
fn regex_escape(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if matches!(
            ch,
            '.' | '\\' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Lua rule code that pins one editor's cascade position.
pub fn cascade_rule_code(
    slot: usize,
    stamp_micros: u128,
    app_id: &str,
    size: (f64, f64),
    target: (i64, i64),
) -> String {
    let class = regex_escape(app_id);
    format!(
        "hl.window_rule({{ name = [[annotate-cascade-{slot}-{stamp_micros}]], match = {{ class = [[^({class})$]] }}, float = true, size = {{ {}, {} }}, move = {{ {}, {} }} }})",
        size.0.round() as i64,
        size.1.round() as i64,
        target.0,
        target.1
    )
}

/// Monotonic microseconds since boot, used to keep each rule name unique for
/// the compositor session.
pub fn monotonic_micros() -> u128 {
    if let Ok(text) = std::fs::read_to_string("/proc/uptime")
        && let Some(seconds) = text
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<f64>().ok())
    {
        return (seconds * 1_000_000.0).round().max(0.0) as u128;
    }
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_box_prefers_focused_scales_and_rotates() {
        let json = r#"[
            {"x": 0, "y": 0, "width": 1000, "height": 500, "scale": 1, "transform": 0, "focused": false},
            {"x": 100, "y": 50, "width": 2880, "height": 1800, "scale": 2, "transform": 1, "focused": true}
        ]"#;
        let mon = monitor_box_from_json(json).unwrap();
        assert_eq!(
            mon,
            MonitorBox {
                x: 100.0,
                y: 50.0,
                w: 900.0,
                h: 1440.0
            }
        );
        assert!(monitor_box_from_json("[]").is_none());
        assert!(monitor_box_from_json("not json").is_none());
    }

    #[test]
    fn cascade_centres_and_wraps_within_the_output() {
        let mon = MonitorBox {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        };
        assert_eq!(cascade_target(0, mon, (630.0, 450.0)), (645, 315));
        assert_eq!(cascade_target(1, mon, (630.0, 450.0)), (675, 345));
        // 1920-630-645 = 645, floor(645/30)+1 = 22 slots on the wide axis;
        // 1080-450-315 = 315, floor(315/30)+1 = 11 slots on the tall axis.
        assert_eq!(cascade_target(10, mon, (630.0, 450.0)), (945, 615));
        assert_eq!(cascade_target(11, mon, (630.0, 450.0)), (645, 315));
    }

    #[test]
    fn oversized_window_pins_to_the_monitor_edge() {
        let mon = MonitorBox {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 300.0,
        };
        assert_eq!(cascade_target(3, mon, (630.0, 450.0)), (0, 0));
    }

    #[test]
    fn rule_code_escapes_the_app_id_and_carries_name_size_and_move() {
        let code = cascade_rule_code(2, 12345, "io.Astal.annotate", (630.0, 450.0), (675, 345));
        assert!(code.starts_with("hl.window_rule({ name = [[annotate-cascade-2-12345]]"));
        assert!(code.contains("class = [[^(io\\.Astal\\.annotate)$]]"));
        assert!(code.contains("float = true"));
        assert!(code.contains("size = { 630, 450 }"));
        assert!(code.contains("move = { 675, 345 }"));
        assert!(monotonic_micros() > 0);
    }
}
