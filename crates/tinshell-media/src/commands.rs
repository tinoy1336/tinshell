//! Media command surface.

use tinshell_app::commands::ping;
use tinshell_app::{CommandRegistry, register_config_commands};
use tinshell_config::Tier;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::MediaApp;
use crate::types::MediaTransport;
use crate::zoom::parse_zoom_action;
use tinshell_services::media_preview::{PREVIEW_MIN_WIDTH, PreviewMode};

/// Command paths under `media`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["open"],
    &["new"],
    &["reopen-last"],
    &["ring"],
    &["close"],
    &["append"],
    &["toggle"],
    &["play"],
    &["pause"],
    &["seek"],
    &["volume"],
    &["mute"],
    &["next"],
    &["prev"],
    &["zoom"],
    &["playlist"],
    &["remove"],
    &["clear"],
    &["shuffle"],
    &["speed"],
    &["status"],
    &["preview"],
    &["debug", "viewer"],
    &["debug-unload"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

const NO_MEDIA: &str = "no media window open (use `media open <path>` or `media new`)";

pub fn register(registry: &mut CommandRegistry<MediaApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["ping"] => registry.register(path, ping),
            ["open"] => registry.register(path, open),
            ["new"] => registry.register(path, new_window),
            ["reopen-last"] => registry.register(path, reopen_last),
            ["ring"] => registry.register(path, ring),
            ["close"] => registry.register(path, close),
            ["append"] => registry.register(path, append),
            ["toggle"] => registry.register(path, toggle),
            ["play"] => registry.register(path, play),
            ["pause"] => registry.register(path, pause),
            ["seek"] => registry.register(path, seek),
            ["volume"] => registry.register(path, volume),
            ["mute"] => registry.register(path, mute),
            ["next"] => registry.register(path, next),
            ["prev"] => registry.register(path, prev),
            ["zoom"] => registry.register(path, zoom),
            ["playlist"] => registry.register(path, playlist),
            ["remove"] => registry.register(path, remove),
            ["clear"] => registry.register(path, clear),
            ["shuffle"] => registry.register(path, shuffle),
            ["speed"] => registry.register(path, speed),
            ["status"] => registry.register(path, status),
            ["preview"] => registry.register(path, preview),
            ["debug", "viewer"] => registry.register(path, debug_viewer),
            ["debug-unload"] => registry.register(path, debug_unload),
            ["config", "get"] | ["config", "set"] | ["config", "reload"] | ["config", "all"] => {}
            _ => registry.register_stub(path),
        }
    }
}

fn no_media() -> Reply {
    Reply::error(ErrorKind::Unavailable, NO_MEDIA)
}

fn require_transport(app: &MediaApp) -> Option<Reply> {
    if app.active_window_loading() {
        return Some(Reply::error(ErrorKind::Busy, "media loading"));
    }
    if app.active_transport_id().is_none() {
        return Some(no_media());
    }
    None
}

fn open(app: &mut MediaApp, args: &[String]) -> Reply {
    let joined = args.join(" ");
    let path = (!joined.is_empty()).then_some(joined.as_str());
    match app.open_path_deferred(path) {
        Ok(()) => Reply::text("ok"),
        Err(reason) => Reply::error(ErrorKind::InvalidValue, reason),
    }
}

fn new_window(app: &mut MediaApp, args: &[String]) -> Reply {
    let joined = args.join(" ");
    let path = (!joined.is_empty()).then_some(joined.as_str());
    match app.new_surface_deferred(path) {
        Ok(()) => Reply::text("ok"),
        Err(reason) => Reply::error(ErrorKind::InvalidValue, reason),
    }
}

fn reopen_last(app: &mut MediaApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: media reopen-last");
    }
    let now = app.now_ms.max(0.0) as u64;
    match app.reopen_or_open_window(now) {
        Ok(()) => Reply::text("ok"),
        Err(reason) => Reply::error(ErrorKind::InvalidValue, reason),
    }
}

fn ring(app: &mut MediaApp, args: &[String]) -> Reply {
    let target = args.join(" ");
    if target.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: ring <path|dir>");
    }
    match app.ring_path_deferred(&target) {
        Ok(()) => Reply::text("ok"),
        Err(reason) => Reply::error(ErrorKind::InvalidValue, reason),
    }
}

fn close(app: &mut MediaApp, _args: &[String]) -> Reply {
    if app.close_active() {
        Reply::text("ok")
    } else {
        Reply::error(ErrorKind::Unavailable, "no window")
    }
}

fn append(app: &mut MediaApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: append <path|url>");
    }
    let target = args.join(" ");
    match app.append_to_active(&target) {
        Ok(()) => Reply::text("ok"),
        Err(reason) => Reply::error(ErrorKind::InvalidValue, reason),
    }
}

fn toggle(app: &mut MediaApp, _args: &[String]) -> Reply {
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    app.transport_toggle();
    Reply::text("ok")
}

fn play(app: &mut MediaApp, args: &[String]) -> Reply {
    if let Some(token) = args.first() {
        if let Some(reply) = require_transport(app) {
            return reply;
        }
        let Some(index) = parse_js_int(token) else {
            return Reply::error(
                ErrorKind::InvalidValue,
                format!("bad playlist index: {token}"),
            );
        };
        let len = app.playlist().map_or(0, |playlist| playlist.len());
        if index < 0 || index as usize >= len {
            return Reply::error(
                ErrorKind::InvalidValue,
                format!("playlist index out of range: {index}"),
            );
        }
        if let Some(pipeline) = app.active_pipeline_mut() {
            pipeline.play_index(index as usize);
        }
        app.pump();
        app.mark_state_changed();
        return Reply::text("ok");
    }
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    app.transport_play();
    Reply::text("ok")
}

fn pause(app: &mut MediaApp, _args: &[String]) -> Reply {
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    app.transport_pause();
    Reply::text("ok")
}

fn seek(app: &mut MediaApp, args: &[String]) -> Reply {
    let Some(spec) = args.first() else {
        return Reply::error(ErrorKind::Usage, "usage: seek <+|-sec | sec | pct%>");
    };
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    let status = app.active_status().unwrap_or_default();
    if let Some(percent) = parse_percent(spec) {
        let Some(duration) = status.duration.filter(|duration| *duration > 0.0) else {
            return Reply::error(
                ErrorKind::InvalidValue,
                "cannot seek percent without a duration",
            );
        };
        if let Some(pipeline) = app.active_pipeline_mut() {
            pipeline.seek_seconds(percent / 100.0 * duration);
        }
        app.pump();
        app.mark_state_changed();
        return Reply::text("ok");
    }
    if starts_with_signed_digit(spec) {
        let Some(position) = status.time_pos else {
            return Reply::error(
                ErrorKind::InvalidValue,
                "cannot seek relative without a position",
            );
        };
        let delta = parse_float(spec).unwrap_or(0.0);
        if let Some(pipeline) = app.active_pipeline_mut() {
            pipeline.seek_seconds(position + delta);
        }
        app.pump();
        app.mark_state_changed();
        return Reply::text("ok");
    }
    let Some(seconds) = parse_float(spec) else {
        return Reply::error(ErrorKind::InvalidValue, format!("bad seek value: {spec}"));
    };
    if let Some(pipeline) = app.active_pipeline_mut() {
        pipeline.seek_seconds(seconds);
    }
    app.pump();
    app.mark_state_changed();
    Reply::text("ok")
}

fn volume(app: &mut MediaApp, args: &[String]) -> Reply {
    let Some(spec) = args.first() else {
        return Reply::error(ErrorKind::Usage, "usage: volume <0-100 | +N | -N>");
    };
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    if let Some(delta) = parse_volume_delta(spec) {
        let current = app.pipeline_volume();
        let next = (current + delta).clamp(0.0, 100.0);
        app.pipeline_set_volume(next);
        return Reply::text("ok");
    }
    let Some(value) = parse_float(spec) else {
        return Reply::error(ErrorKind::InvalidValue, format!("bad volume value: {spec}"));
    };
    app.pipeline_set_volume(value.clamp(0.0, 100.0));
    Reply::text("ok")
}

fn mute(app: &mut MediaApp, _args: &[String]) -> Reply {
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    if let Some(pipeline) = app.active_pipeline_mut() {
        pipeline.toggle_mute();
    }
    app.pump();
    app.mark_state_changed();
    Reply::text("ok")
}

fn next(app: &mut MediaApp, _args: &[String]) -> Reply {
    if app.active_viewer_has_ring() {
        app.step_active_viewer(1);
        return Reply::text("ok");
    }
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    app.transport_next();
    Reply::text("ok")
}

fn prev(app: &mut MediaApp, _args: &[String]) -> Reply {
    if app.active_viewer_has_ring() {
        app.step_active_viewer(-1);
        return Reply::text("ok");
    }
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    app.transport_prev();
    Reply::text("ok")
}

fn zoom(app: &mut MediaApp, args: &[String]) -> Reply {
    let Some(spec) = args.first() else {
        return Reply::error(ErrorKind::Usage, "usage: zoom fit|in|out|100");
    };
    let Some(action) = parse_zoom_action(spec) else {
        return Reply::error(ErrorKind::Usage, "usage: zoom fit|in|out|100");
    };
    if !app.set_active_zoom(action) {
        return Reply::error(ErrorKind::Unavailable, "no media window");
    }
    Reply::text("ok")
}

fn playlist(app: &mut MediaApp, _args: &[String]) -> Reply {
    let Some(entries) = app.playlist() else {
        return no_media();
    };
    match serde_json::to_value(entries) {
        Ok(value) => Reply::json(value),
        Err(error) => Reply::error(ErrorKind::Internal, error.to_string()),
    }
}

fn remove(app: &mut MediaApp, args: &[String]) -> Reply {
    let raw = args.first().map(String::as_str).unwrap_or("");
    let Some(index) = parse_js_int(raw) else {
        return Reply::error(ErrorKind::Usage, "usage: remove <idx>");
    };
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    if index >= 0
        && let Some(pipeline) = app.active_pipeline_mut()
    {
        pipeline.remove_index(index as usize);
    }
    app.pump();
    app.mark_state_changed();
    Reply::text("ok")
}

fn clear(app: &mut MediaApp, _args: &[String]) -> Reply {
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    if let Some(pipeline) = app.active_pipeline_mut() {
        pipeline.clear_playlist();
    }
    app.pump();
    app.mark_state_changed();
    Reply::text("ok")
}

fn shuffle(app: &mut MediaApp, _args: &[String]) -> Reply {
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    if let Some(pipeline) = app.active_pipeline_mut() {
        pipeline.shuffle();
    }
    app.pump();
    app.mark_state_changed();
    Reply::text("ok")
}

fn speed(app: &mut MediaApp, args: &[String]) -> Reply {
    let raw = args.first().map(String::as_str).unwrap_or("");
    let Some(value) = parse_float(raw).filter(|value| *value > 0.0) else {
        return Reply::error(ErrorKind::Usage, "usage: speed <x> (e.g. 1.5)");
    };
    if let Some(reply) = require_transport(app) {
        return reply;
    }
    if let Some(pipeline) = app.active_pipeline_mut() {
        pipeline.set_speed(value);
    }
    app.pump();
    app.mark_state_changed();
    Reply::text("ok")
}

fn status(app: &mut MediaApp, _args: &[String]) -> Reply {
    let Some(status) = app.active_status() else {
        return no_media();
    };
    match serde_json::to_value(status) {
        Ok(value) => Reply::json(value),
        Err(error) => Reply::error(ErrorKind::Internal, error.to_string()),
    }
}

fn preview(app: &mut MediaApp, args: &[String]) -> Reply {
    let verb = args.first().map(String::as_str).unwrap_or("");
    let arg = args.get(1).map(String::as_str);
    match verb {
        "on" => {
            app.preview_set_enabled(true);
        }
        "off" => {
            app.preview_set_enabled(false);
        }
        "toggle" => {
            app.preview_toggle();
        }
        "mode" => match arg.and_then(PreviewMode::parse) {
            Some(mode) => {
                app.preview_set_mode(mode);
            }
            None => return Reply::error(ErrorKind::Usage, "usage: preview mode pane|full"),
        },
        "width" => {
            let Some(width) = arg.and_then(parse_js_int) else {
                return Reply::error(ErrorKind::Usage, "usage: preview width <px>");
            };
            let settings = app.preview_set_width(width);
            if settings.width != width {
                return Reply::error(
                    ErrorKind::InvalidValue,
                    format!("width must be an integer >= {PREVIEW_MIN_WIDTH}"),
                );
            }
        }
        "status" => {}
        _ => {
            return Reply::error(
                ErrorKind::Usage,
                "usage: preview on|off|toggle|mode pane|full|width <px>|status",
            );
        }
    }
    Reply::json(app.preview_settings().to_json())
}

fn debug_viewer(app: &mut MediaApp, _args: &[String]) -> Reply {
    Reply::json(app.debug_viewer_json())
}

fn debug_unload(app: &mut MediaApp, _args: &[String]) -> Reply {
    app.unmount_lazy();
    Reply::text("ok: unloaded")
}

/// JavaScript parseInt(value, 10) over a leading optional sign and digits.
pub fn parse_js_int(text: &str) -> Option<i64> {
    let trimmed = text.trim_start();
    let mut chars = trimmed.chars().peekable();
    let mut sign = 1i64;
    if let Some(&first) = chars.peek() {
        if first == '-' {
            sign = -1;
            chars.next();
        } else if first == '+' {
            chars.next();
        }
    }
    let mut digits = String::new();
    while let Some(&ch) = chars.peek() {
        if ch.is_ascii_digit() {
            digits.push(ch);
            chars.next();
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return None;
    }
    digits
        .parse::<i64>()
        .ok()
        .and_then(|value| value.checked_mul(sign))
}

/// JavaScript parseFloat: a leading numeric prefix, else None.
pub fn parse_float(text: &str) -> Option<f64> {
    let trimmed = text.trim_start();
    let bytes = trimmed.as_bytes();
    let mut index = 0usize;
    if bytes
        .get(index)
        .is_some_and(|byte| matches!(byte, b'+' | b'-'))
    {
        index += 1;
    }
    let mut saw_digit = false;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        saw_digit = true;
        index += 1;
    }
    if bytes.get(index) == Some(&b'.') {
        let dot = index;
        index += 1;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            saw_digit = true;
            index += 1;
        }
        if !saw_digit {
            index = dot;
        }
    }
    if !saw_digit {
        return None;
    }
    if bytes
        .get(index)
        .is_some_and(|byte| matches!(byte, b'e' | b'E'))
    {
        let exponent_start = index;
        index += 1;
        if bytes
            .get(index)
            .is_some_and(|byte| matches!(byte, b'+' | b'-'))
        {
            index += 1;
        }
        let mut exponent_digits = false;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            exponent_digits = true;
            index += 1;
        }
        if !exponent_digits {
            index = exponent_start;
        }
    }
    trimmed[..index].parse::<f64>().ok()
}

fn parse_percent(spec: &str) -> Option<f64> {
    let body = spec.strip_suffix('%')?;
    let bytes = body.as_bytes();
    let mut index = 0usize;
    if bytes
        .get(index)
        .is_some_and(|byte| matches!(byte, b'+' | b'-'))
    {
        index += 1;
    }
    let digits_start = index;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if index == digits_start {
        return None;
    }
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let fraction_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == fraction_start {
            return None;
        }
    }
    if index != bytes.len() {
        return None;
    }
    body.parse::<f64>().ok()
}

fn starts_with_signed_digit(spec: &str) -> bool {
    let bytes = spec.as_bytes();
    bytes.len() >= 2 && matches!(bytes[0], b'+' | b'-') && bytes[1].is_ascii_digit()
}

fn parse_volume_delta(spec: &str) -> Option<f64> {
    let sign = spec.get(0..1)?;
    if sign != "+" && sign != "-" {
        return None;
    }
    let rest = spec.get(1..)?;
    let bytes = rest.as_bytes();
    let mut index = 0usize;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if index == 0 {
        return None;
    }
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let fraction_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == fraction_start {
            return None;
        }
    }
    if index != bytes.len() {
        return None;
    }
    let value = rest.parse::<f64>().ok()?;
    Some(if sign == "+" { value } else { -value })
}

fn shared_config_invoke(app: &mut MediaApp, argv: Vec<String>) -> Reply {
    let mut shared: CommandRegistry<MediaApp> = CommandRegistry::new("media");
    register_config_commands(&mut shared, true);
    shared.invoke(app, &argv)
}

/// Apply one config set and refresh open surfaces on live-tier writes.
pub fn config_set_with_refresh(app: &mut MediaApp, args: &[String]) -> Reply {
    let mut argv = vec!["media".to_string(), "config".to_string(), "set".to_string()];
    argv.extend(args.iter().cloned());
    let reply = shared_config_invoke(app, argv);
    if matches!(&reply, Reply::Text { text } if text == "ok")
        && let Some(path) = args.first()
        && app.config.tier_of(path) == Tier::Live
    {
        app.refresh_view();
    }
    reply
}

/// Reload the config and refresh open surfaces when it changed.
pub fn config_reload_with_refresh(app: &mut MediaApp, args: &[String]) -> Reply {
    let mut argv = vec![
        "media".to_string(),
        "config".to_string(),
        "reload".to_string(),
    ];
    argv.extend(args.iter().cloned());
    let reply = shared_config_invoke(app, argv);
    if matches!(&reply, Reply::Text { text } if text == "reloaded") {
        app.refresh_view();
    }
    reply
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
