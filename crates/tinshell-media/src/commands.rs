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
mod tests {
    use super::*;
    use crate::pipeline::{SimulatedBackend, UnavailableBackend};
    use crate::test_support::NoopHyprland;
    use serde_json::json;
    use std::path::PathBuf;
    use tinshell_app::{AppEnv, AppIdentity};
    use tinshell_paths::Paths;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-media-cmd-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env(dir: &std::path::Path) -> AppEnv {
        let map = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        let paths = Paths::resolve(&map).unwrap();
        AppEnv {
            identity: AppIdentity::development("media", "media"),
            paths,
        }
    }

    fn app_with(dir: &std::path::Path) -> MediaApp {
        let _ = std::fs::create_dir_all(dir);
        let mut app = MediaApp::mount_with_factory(
            env(dir),
            &[],
            Box::new(|| {
                let mut backend = SimulatedBackend::new(Some(60_000_000_000));
                backend.rate = 1.0;
                Box::new(backend)
            }),
        )
        .unwrap();
        app.set_hyprland(Box::new(NoopHyprland));
        app
    }

    fn app(dir: &std::path::Path) -> MediaApp {
        let _ = std::fs::create_dir_all(dir);
        let mut app =
            MediaApp::mount_with_factory(env(dir), &[], Box::new(|| Box::new(UnavailableBackend)))
                .unwrap();
        app.set_hyprland(Box::new(NoopHyprland));
        app
    }

    fn png(path: &std::path::Path) {
        let bytes = tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(4.0, 2.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_draw::Rect::new(0.0, 0.0, 4.0, 2.0),
                    tinshell_draw::Paint::new(1.0, 0.0, 0.0, 1.0),
                );
            },
        )
        .unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn settle_media_loads(state: &mut MediaApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.has_pending_loads() {
            assert!(
                std::time::Instant::now() < deadline,
                "media load did not settle"
            );
            let next = state.now_ms.max(0.0) as u64 + 20;
            state.tick(next as f64);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        state.tick(state.now_ms + 20.0);
    }

    fn invoke(app: &mut MediaApp, argv: &[&str]) -> Reply {
        let registry = app.register_commands();
        let argv: Vec<String> = argv.iter().map(|part| (*part).to_string()).collect();
        let reply = registry.invoke(app, &argv);
        if matches!(
            argv.get(1).map(String::as_str),
            Some("open" | "new" | "ring")
        ) {
            settle_media_loads(app);
        }
        reply
    }

    #[test]
    fn every_media_route_is_registered_and_basic_commands_work() {
        let dir = scratch("routes");
        let mut state = app(&dir);
        let registry = state.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("media", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut state, &["media".into(), "ping".into()]),
            Reply::text("pong")
        );
        assert_eq!(
            registry.invoke(
                &mut state,
                &[
                    "media".into(),
                    "config".into(),
                    "get".into(),
                    "window.width".into()
                ]
            ),
            Reply::json(serde_json::json!(670))
        );
        assert_eq!(invoke(&mut state, &["media", "status"]), no_media());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn open_refuses_bad_targets_and_loads_exactly_one_file() {
        let dir = scratch("open");
        let photo = dir.join("photo.png");
        png(&photo);
        let mut state = app(&dir);
        assert!(matches!(
            invoke(&mut state, &["media", "open", "/no/such/file.png"]),
            Reply::Error { .. }
        ));
        assert_eq!(state.window_count(), 0);
        assert_eq!(
            invoke(&mut state, &["media", "open", photo.to_str().unwrap()]),
            Reply::text("ok")
        );
        assert_eq!(state.window_count(), 1);
        let id = state.active_window_id().unwrap();
        assert!(!state.window_state(id).unwrap().has_ring());
        assert_eq!(invoke(&mut state, &["media", "open"]), Reply::text("ok"));
        assert_eq!(state.window_count(), 1);
        assert_eq!(
            invoke(&mut state, &["media", "new", photo.to_str().unwrap()]),
            Reply::text("ok")
        );
        assert_eq!(state.window_count(), 2);
        let ids = state.window_ids();
        assert_eq!(state.window_state(ids[0]).unwrap().spec.title(), "media");
        assert_eq!(state.window_state(ids[1]).unwrap().spec.title(), "media-2");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ring_loads_sorted_stills_and_next_steps_the_ring() {
        let dir = scratch("ring");
        png(&dir.join("b.png"));
        png(&dir.join("a.png"));
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let mut state = app(&dir);
        assert!(matches!(
            invoke(&mut state, &["media", "ring"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(
                &mut state,
                &["media", "ring", dir.join("notes.txt").to_str().unwrap()]
            ),
            Reply::Error { .. }
        ));
        assert_eq!(
            invoke(&mut state, &["media", "ring", dir.to_str().unwrap()]),
            Reply::text("ok")
        );
        let id = state.active_window_id().unwrap();
        assert_eq!(state.window_state(id).unwrap().dims_label(), "4×2 · 1/2");
        assert_eq!(invoke(&mut state, &["media", "next"]), Reply::text("ok"));
        assert_eq!(state.window_state(id).unwrap().dims_label(), "4×2 · 2/2");
        assert_eq!(invoke(&mut state, &["media", "prev"]), Reply::text("ok"));
        assert_eq!(state.window_state(id).unwrap().dims_label(), "4×2 · 1/2");
        assert_eq!(
            invoke(&mut state, &["media", "debug", "viewer"]),
            Reply::json(json!({
                "mode": "viewer",
                "path": dir.join("a.png").to_string_lossy(),
                "frames": 0
            }))
        );
        let gif = dir.join("anim.gif");
        std::fs::write(&gif, crate::animated::tests::two_frame_gif()).unwrap();
        assert_eq!(
            invoke(&mut state, &["media", "open", gif.to_str().unwrap()]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut state, &["media", "debug", "viewer"]),
            Reply::json(json!({
                "mode": "viewer",
                "path": gif.to_string_lossy(),
                "frames": 1
            }))
        );
        assert_eq!(invoke(&mut state, &["media", "close"]), Reply::text("ok"));
        assert!(matches!(
            invoke(&mut state, &["media", "close"]),
            Reply::Error {
                error: ErrorKind::Unavailable,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn audio(dir: &std::path::Path, name: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, b"generated audio fixture").unwrap();
        path.to_string_lossy().into_owned()
    }

    fn status_of(reply: Reply) -> serde_json::Value {
        match reply {
            Reply::Json { value } => value,
            other => panic!("expected json, got {other:?}"),
        }
    }

    #[test]
    fn transport_commands_drive_the_fake_backend_and_report_status() {
        let dir = scratch("transport");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let c = audio(&dir, "c.mp3");
        let mut state = app_with(&dir);
        assert_eq!(
            invoke(&mut state, &["media", "open", &a]),
            Reply::text("ok")
        );
        let status = status_of(invoke(&mut state, &["media", "status"]));
        assert_eq!(status["timePos"], 0.0);
        assert_eq!(status["duration"], 60.0);
        assert_eq!(status["title"], "a");
        assert_eq!(status["pause"], false);
        assert_eq!(status["volume"], 100.0);
        assert_eq!(status["mute"], false);
        assert_eq!(status["speed"], 1.0);
        assert_eq!(status["playlist"].as_array().unwrap().len(), 1);

        assert_eq!(invoke(&mut state, &["media", "pause"]), Reply::text("ok"));
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["pause"],
            true
        );
        assert_eq!(invoke(&mut state, &["media", "toggle"]), Reply::text("ok"));
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["pause"],
            false
        );
        assert_eq!(invoke(&mut state, &["media", "play"]), Reply::text("ok"));

        assert_eq!(
            invoke(&mut state, &["media", "seek", "12.5"]),
            Reply::text("ok")
        );
        assert!(
            (status_of(invoke(&mut state, &["media", "status"]))["timePos"]
                .as_f64()
                .unwrap()
                - 12.5)
                .abs()
                < 1e-9
        );
        assert_eq!(
            invoke(&mut state, &["media", "seek", "+2.5"]),
            Reply::text("ok")
        );
        assert!(
            (status_of(invoke(&mut state, &["media", "status"]))["timePos"]
                .as_f64()
                .unwrap()
                - 15.0)
                .abs()
                < 1e-9
        );
        assert_eq!(
            invoke(&mut state, &["media", "seek", "-5"]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut state, &["media", "seek", "50%"]),
            Reply::text("ok")
        );
        assert!(
            (status_of(invoke(&mut state, &["media", "status"]))["timePos"]
                .as_f64()
                .unwrap()
                - 30.0)
                .abs()
                < 1e-9
        );
        assert!(matches!(
            invoke(&mut state, &["media", "seek"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "seek", "nope"]),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));

        assert_eq!(
            invoke(&mut state, &["media", "volume", "50"]),
            Reply::text("ok")
        );
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["volume"],
            50.0
        );
        assert_eq!(
            invoke(&mut state, &["media", "volume", "+25"]),
            Reply::text("ok")
        );
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["volume"],
            75.0
        );
        assert_eq!(
            invoke(&mut state, &["media", "volume", "-100"]),
            Reply::text("ok")
        );
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["volume"],
            0.0
        );
        assert_eq!(
            invoke(&mut state, &["media", "volume", "200"]),
            Reply::text("ok")
        );
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["volume"],
            100.0
        );
        assert_eq!(invoke(&mut state, &["media", "mute"]), Reply::text("ok"));
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["mute"],
            true
        );
        assert!(matches!(
            invoke(&mut state, &["media", "volume"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "volume", "abc"]),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));

        assert_eq!(
            invoke(&mut state, &["media", "speed", "1.5"]),
            Reply::text("ok")
        );
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["speed"],
            1.5
        );
        assert!(matches!(
            invoke(&mut state, &["media", "speed", "0"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));

        assert_eq!(
            invoke(&mut state, &["media", "append", &b]),
            Reply::text("ok")
        );
        let playlist = status_of(invoke(&mut state, &["media", "playlist"]));
        assert_eq!(playlist.as_array().unwrap().len(), 2);
        assert_eq!(playlist[1]["current"], true);
        assert!(matches!(
            invoke(&mut state, &["media", "play", "x"]),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "play", "9"]),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        assert_eq!(
            invoke(&mut state, &["media", "play", "0"]),
            Reply::text("ok")
        );
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["title"],
            "a"
        );
        assert_eq!(invoke(&mut state, &["media", "next"]), Reply::text("ok"));
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["title"],
            "b"
        );
        assert_eq!(invoke(&mut state, &["media", "prev"]), Reply::text("ok"));
        assert_eq!(
            status_of(invoke(&mut state, &["media", "status"]))["title"],
            "a"
        );
        assert_eq!(
            invoke(&mut state, &["media", "append", &c]),
            Reply::text("ok")
        );
        assert_eq!(invoke(&mut state, &["media", "shuffle"]), Reply::text("ok"));
        assert_eq!(
            status_of(invoke(&mut state, &["media", "playlist"]))
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert!(matches!(
            invoke(&mut state, &["media", "remove"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert_eq!(
            invoke(&mut state, &["media", "remove", "2"]),
            Reply::text("ok")
        );
        assert_eq!(
            status_of(invoke(&mut state, &["media", "playlist"]))
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(invoke(&mut state, &["media", "clear"]), Reply::text("ok"));
        assert_eq!(
            status_of(invoke(&mut state, &["media", "playlist"]))
                .as_array()
                .unwrap()
                .len(),
            0
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn transport_commands_refuse_a_session_without_a_transport_window() {
        let dir = scratch("no-window");
        let mut state = app_with(&dir);
        for argv in [
            vec!["media", "status"],
            vec!["media", "toggle"],
            vec!["media", "play"],
            vec!["media", "pause"],
            vec!["media", "mute"],
            vec!["media", "next"],
            vec!["media", "prev"],
            vec!["media", "playlist"],
            vec!["media", "clear"],
            vec!["media", "shuffle"],
        ] {
            assert!(matches!(
                invoke(&mut state, &argv),
                Reply::Error {
                    error: ErrorKind::Unavailable,
                    message,
                } if message == NO_MEDIA
            ));
        }
        assert!(matches!(
            invoke(&mut state, &["media", "append"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "zoom", "fit"]),
            Reply::Error {
                error: ErrorKind::Unavailable,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn append_without_a_window_opens_the_first_transport_window() {
        let dir = scratch("append-open");
        let a = audio(&dir, "a.mp3");
        let mut state = app_with(&dir);
        assert_eq!(
            invoke(&mut state, &["media", "append", &a]),
            Reply::text("ok")
        );
        assert_eq!(state.window_count(), 1);
        assert!(state.active_transport_id().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn open_switches_the_same_window_between_viewer_and_transport() {
        let dir = scratch("switch");
        let photo = dir.join("photo.png");
        png(&photo);
        let a = audio(&dir, "a.mp3");
        let mut state = app_with(&dir);
        assert_eq!(
            invoke(&mut state, &["media", "open", photo.to_str().unwrap()]),
            Reply::text("ok")
        );
        let id = state.active_window_id().unwrap();
        assert_eq!(
            state.window_state(id).unwrap().mode,
            crate::window::MediaWindowMode::Viewer
        );
        assert_eq!(
            invoke(&mut state, &["media", "open", &a]),
            Reply::text("ok")
        );
        assert_eq!(state.window_count(), 1);
        assert_eq!(
            state.window_state(id).unwrap().mode,
            crate::window::MediaWindowMode::Transport
        );
        assert_eq!(state.active_transport_id(), Some(id));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_open_focuses_without_clobbering_and_new_creates_empty_window() {
        let dir = scratch("empty-open");
        let photo = dir.join("photo.png");
        png(&photo);
        let mut state = app(&dir);
        assert_eq!(invoke(&mut state, &["media", "open"]), Reply::text("ok"));
        assert_eq!(state.window_count(), 1);
        let id = state.active_window_id().unwrap();
        assert!(state.window_state(id).unwrap().empty);
        assert_eq!(
            invoke(&mut state, &["media", "open", photo.to_str().unwrap()]),
            Reply::text("ok")
        );
        assert_eq!(state.window_count(), 1);
        assert!(!state.window_state(id).unwrap().empty);
        assert_eq!(invoke(&mut state, &["media", "open"]), Reply::text("ok"));
        assert_eq!(
            state.window_state(id).unwrap().path,
            photo.to_string_lossy()
        );
        assert_eq!(invoke(&mut state, &["media", "new"]), Reply::text("ok"));
        assert_eq!(state.window_count(), 2);
        assert_eq!(
            invoke(&mut state, &["media", "debug", "viewer"]),
            Reply::json(json!({"error": "no viewer window"}))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn open_joins_tokens_and_accepts_paths_with_spaces() {
        let dir = scratch("spaces");
        let photo = dir.join("my clip.png");
        png(&photo);
        let mut state = app(&dir);
        let prefix = dir.join("my").to_string_lossy().into_owned();
        assert_eq!(
            invoke(&mut state, &["media", "open", &prefix, "clip.png"]),
            Reply::text("ok")
        );
        assert_eq!(
            state
                .window_state(state.active_window_id().unwrap())
                .unwrap()
                .path,
            photo.to_string_lossy()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn seek_relative_and_percent_errors_without_known_stream_values() {
        let dir = scratch("seek-errors");
        let a = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        assert_eq!(
            invoke(&mut state, &["media", "open", &a]),
            Reply::text("ok")
        );
        assert!(matches!(
            invoke(&mut state, &["media", "seek", "50%"]),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                message,
            } if message == "cannot seek percent without a duration"
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "seek", "+5"]),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                message,
            } if message == "cannot seek relative without a position"
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn viewer_zoom_commands_and_usage() {
        let dir = scratch("zoom");
        let photo = dir.join("photo.png");
        png(&photo);
        let mut state = app(&dir);
        assert_eq!(
            invoke(&mut state, &["media", "open", photo.to_str().unwrap()]),
            Reply::text("ok")
        );
        for spec in ["fit", "in", "out", "100"] {
            assert_eq!(
                invoke(&mut state, &["media", "zoom", spec]),
                Reply::text("ok")
            );
        }
        assert!(matches!(
            invoke(&mut state, &["media", "zoom", "50"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "zoom"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_commands_round_trip_the_shared_preference() {
        let dir = scratch("preview");
        let mut state = app(&dir);
        assert_eq!(
            invoke(&mut state, &["media", "preview", "status"]),
            Reply::json(json!({"enabled": false, "mode": "pane", "width": 260}))
        );
        assert_eq!(
            invoke(&mut state, &["media", "preview", "on"]),
            Reply::json(json!({"enabled": true, "mode": "pane", "width": 260}))
        );
        assert_eq!(
            invoke(&mut state, &["media", "preview", "toggle"]),
            Reply::json(json!({"enabled": false, "mode": "pane", "width": 260}))
        );
        assert_eq!(
            invoke(&mut state, &["media", "preview", "mode", "full"]),
            Reply::json(json!({"enabled": false, "mode": "full", "width": 260}))
        );
        assert_eq!(
            invoke(&mut state, &["media", "preview", "width", "320"]),
            Reply::json(json!({"enabled": false, "mode": "full", "width": 320}))
        );
        assert!(matches!(
            invoke(&mut state, &["media", "preview", "width", "199"]),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "preview", "width", "x"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "preview", "mode", "side"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut state, &["media", "preview", "bogus"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert_eq!(
            state.preview_settings().width,
            320,
            "rejected width leaves stored value unchanged"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn debug_unload_tears_down_windows() {
        let dir = scratch("unload");
        let photo = dir.join("photo.png");
        png(&photo);
        let mut state = app(&dir);
        assert_eq!(
            invoke(&mut state, &["media", "open", photo.to_str().unwrap()]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut state, &["media", "debug-unload"]),
            Reply::text("ok: unloaded")
        );
        assert_eq!(state.window_count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closed_config_rejects_unknown_keys_and_accepts_declared_ones() {
        let dir = scratch("config");
        let mut state = app(&dir);
        assert!(matches!(
            invoke(
                &mut state,
                &["media", "config", "set", "appearance.rounding", "8"]
            ),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        assert_eq!(
            invoke(
                &mut state,
                &["media", "config", "set", "window.width", "700"]
            ),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut state, &["media", "config", "get", "window.width"]),
            Reply::json(json!(700))
        );
        let all = invoke(&mut state, &["media", "config", "all"]);
        match all {
            Reply::Json { value } => assert_eq!(value["window"]["width"], json!(700)),
            other => panic!("expected json, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deferred_open_blocks_transport_commands_until_ready() {
        let dir = scratch("cmd-deferred");
        let a = audio(&dir, "a.mp3");
        let mut state = app_with(&dir);
        let registry = state.register_commands();
        let open_args = vec!["media".to_string(), "open".to_string(), a.clone()];
        assert_eq!(registry.invoke(&mut state, &open_args), Reply::text("ok"));
        assert!(state.active_window_loading());
        for argv in [
            vec!["media".to_string(), "toggle".to_string()],
            vec!["media".to_string(), "seek".to_string(), "+1".to_string()],
            vec!["media".to_string(), "volume".to_string(), "50".to_string()],
        ] {
            assert!(matches!(
                registry.invoke(&mut state, &argv),
                Reply::Error {
                    error: ErrorKind::Busy,
                    ..
                }
            ));
        }
        settle_media_loads(&mut state);
        assert_eq!(
            registry.invoke(&mut state, &["media".into(), "toggle".into()]),
            Reply::text("ok")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn startup_arguments_open_or_create_without_double_loading() {
        let dir = scratch("startup");
        let a = audio(&dir, "a.mp3");
        let mut state = MediaApp::mount_with_factory(
            env(&dir),
            &["open".into(), a.clone()],
            Box::new(|| Box::new(UnavailableBackend)),
        )
        .unwrap();
        assert_eq!(state.window_count(), 1);
        assert!(
            state
                .window_state(state.active_window_id().unwrap())
                .unwrap()
                .loading
        );
        settle_media_loads(&mut state);
        assert_eq!(
            state
                .window_state(state.active_window_id().unwrap())
                .unwrap()
                .path,
            a
        );
        let mut state = MediaApp::mount_with_factory(
            env(&dir),
            &["new".into(), a.clone()],
            Box::new(|| Box::new(UnavailableBackend)),
        )
        .unwrap();
        assert_eq!(state.window_count(), 1);
        settle_media_loads(&mut state);
        assert_eq!(
            state
                .window_state(state.active_window_id().unwrap())
                .unwrap()
                .path,
            a
        );
        assert!(matches!(
            MediaApp::mount(env(&dir), &["bogus".into()]),
            Err(tinshell_app::AppError::Config(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parse_helpers_match_javascript_prefix_parsing() {
        assert_eq!(parse_js_int("12abc"), Some(12));
        assert_eq!(parse_js_int("-3"), Some(-3));
        assert_eq!(parse_js_int("abc"), None);
        assert_eq!(parse_float("1.5x"), Some(1.5));
        assert_eq!(parse_float("  2e2"), Some(200.0));
        assert_eq!(parse_float("x"), None);
        assert_eq!(parse_volume_delta("+12.5"), Some(12.5));
        assert_eq!(parse_volume_delta("-3"), Some(-3.0));
        assert_eq!(parse_volume_delta("12"), None);
        assert_eq!(parse_percent("-25.5%"), Some(-25.5));
        assert_eq!(parse_percent("25%"), Some(25.0));
        assert_eq!(parse_percent("25"), None);
    }
}
