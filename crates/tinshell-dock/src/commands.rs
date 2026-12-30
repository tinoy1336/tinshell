//! Dock command surface and applet backend namespace registration.
use crate::config::{
    APPLET_BLUETOOTH, APPLET_BRIGHTNESS, APPLET_OVERFLOW, APPLET_SCREENGRAB, APPLET_VOLUME,
    APPLET_WIFI,
};

use serde_json::Value;
use tinshell_app::commands::ping;
use tinshell_app::{
    CommandRegistry, InputSource as RuntimeInputSource, PointerKind, TouchPhase, WindowEvent,
    WindowId,
};
use tinshell_config::{ConfigPair, Tier, set_dotted_path};
use tinshell_ipc::applets::AppletEnvelope;
use tinshell_ipc::{ErrorKind, Reply};
use tinshell_ui::InputSource;
use tinshell_window::LayerNamespace;

use crate::app::{DockApp, MenuKind};
use crate::config::{ClockMode, DockConfig};
use crate::input::RouteEvent;
use crate::layout::{Axis, POSITIONS, RowAlign, dock_geometry};
use crate::state::OverflowMode;

/// Command paths under `dock`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "update"],
    &["debug", "geo"],
    &["debug", "gc"],
    &["debug", "windows"],
    &["debug", "toplevels"],
    &["debug", "state"],
    &["debug", "redraw"],
    &["debug", "live"],
    &["debug", "pointer"],
    &["debug", "menu"],
    &["debug", APPLET_WIFI],
    &["debug", APPLET_SCREENGRAB],
    &["debug", APPLET_OVERFLOW],
    &["debug", "region"],
    &["debug", "focus"],
    &["menu", APPLET_WIFI],
    &["menu", APPLET_BLUETOOTH],
    &["menu", "close"],
    &["menu", "screengrab-capture"],
    &["menu", "screengrab-settings"],
    &[APPLET_SCREENGRAB, "capture"],
    &["tablet", "get"],
    &["tablet", "set"],
    &["quit"],
];

/// Register every `dock` route and the `applets` backend namespace.
pub fn register(registry: &mut CommandRegistry<DockApp>) {
    registry.register(&["ping"], ping);
    registry.register(&["config", "update"], command_config_update);
    registry.register(&["debug", "geo"], command_debug_geo);
    registry.register(&["debug", "gc"], command_debug_gc);
    registry.register(&["debug", "windows"], command_debug_windows);
    registry.register(&["debug", "toplevels"], command_debug_toplevels);
    registry.register(&["debug", "state"], command_debug_state);
    registry.register(&["debug", "redraw"], command_debug_redraw);
    registry.register(&["debug", "live"], command_debug_live);
    registry.register(&["debug", "pointer"], command_debug_pointer);
    registry.register(&["debug", "menu"], command_debug_menu);
    registry.register(&["debug", APPLET_WIFI], command_debug_applet_only);
    registry.register(&["debug", APPLET_SCREENGRAB], command_debug_applet_only);
    registry.register(&["debug", APPLET_OVERFLOW], command_debug_overflow);
    registry.register(&["debug", "region"], command_debug_region);
    registry.register(&["debug", "focus"], command_debug_focus);
    registry.register(&["menu", APPLET_WIFI], command_menu_wifi);
    registry.register(&["menu", APPLET_BLUETOOTH], command_menu_bluetooth);
    registry.register(&["menu", "close"], command_menu_close);
    registry.register(
        &["menu", "screengrab-capture"],
        command_menu_screengrab_capture,
    );
    registry.register(
        &["menu", "screengrab-settings"],
        command_menu_screengrab_settings,
    );
    registry.register(&[APPLET_SCREENGRAB, "capture"], command_screengrab_capture);
    registry.register(&["tablet", "get"], command_tablet_get);
    registry.register(&["tablet", "set"], command_tablet_set);
    registry.register(&["quit"], command_quit);
    registry.register_namespace("applets");
    registry.register_in("applets", &[], handle_applets);
}

fn handle_applets(app: &mut DockApp, args: &[String]) -> Reply {
    let domain = args.first().cloned();
    let reply = tinshell_applets::commands::dispatch(&mut app.backend, args);
    if let Some(domain) = domain
        && matches!(domain.as_str(), APPLET_VOLUME | APPLET_BRIGHTNESS)
    {
        let now = app.current_host_now_ms();
        app.refresh_applet_backend(&domain, now);
    }
    reply
}

fn command_quit(app: &mut DockApp, _args: &[String]) -> Reply {
    app.begin_shutdown(app.current_host_now_ms());
    Reply::text("quitting")
}

fn command_config_update(app: &mut DockApp, args: &[String]) -> Reply {
    let raw = args.join(" ");
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            return Reply::error(ErrorKind::InvalidValue, format!("malformed JSON: {error}"));
        }
    };
    let Value::Object(map) = parsed else {
        return Reply::error(
            ErrorKind::Usage,
            "update requires a JSON object of { \"path\": value }",
        );
    };
    if map.is_empty() {
        return Reply::error(ErrorKind::Usage, "update object was empty");
    }
    let pairs: Vec<ConfigPair> = map
        .iter()
        .map(|(path, value)| ConfigPair {
            path: path.clone(),
            value: value.clone(),
        })
        .collect();
    let validation = app.config.validate_batch(&pairs);
    if !validation.ok {
        return Reply::error(ErrorKind::InvalidValue, validation.errors.join("; "));
    }
    let mut clone = app.config.config().clone();
    for pair in &pairs {
        if !set_dotted_path(&mut clone, &pair.path, pair.value.clone()) {
            return Reply::error(ErrorKind::InvalidValue, format!("cannot set {}", pair.path));
        }
    }
    let paths: Vec<String> = pairs.iter().map(|pair| pair.path.clone()).collect();
    if let Err(error) = app.config.queue_write(&clone, &paths) {
        return Reply::error(ErrorKind::InvalidValue, format!("write failed: {error}"));
    }
    app.config.apply_to_live(clone);
    let tiers: Vec<Tier> = pairs
        .iter()
        .map(|pair| app.config.tier_of(&pair.path))
        .collect();
    app.sync_config();
    if tiers.contains(&Tier::Baked) {
        app.rebuild_row();
    }
    let note = if tiers.contains(&Tier::Restart) {
        " (poll intervals take effect on restart)"
    } else {
        ""
    };
    Reply::text(format!("ok{note}"))
}

fn command_debug_geo(app: &mut DockApp, _args: &[String]) -> Reply {
    let lines: Vec<String> = POSITIONS
        .iter()
        .map(|position| {
            let geometry = dock_geometry(position, &app.typed_config.layout);
            format!(
                "{position}: rot={} growDir={} rowAxis={} align={}",
                geometry.rotation,
                geometry.grow_dir,
                match geometry.row_axis {
                    Axis::X => "x",
                    Axis::Y => "y",
                },
                match geometry.row_align {
                    RowAlign::Center => "center",
                    RowAlign::Start => "start",
                    RowAlign::End => "end",
                }
            )
        })
        .collect();
    Reply::text(lines.join("\n"))
}

fn rss_megabytes() -> String {
    let Ok(text) = std::fs::read_to_string("/proc/self/status") else {
        return "?".to_string();
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:")
            && let Some(kb) = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
        {
            return format!("{}MB", (kb + 512) / 1024);
        }
    }
    "?".to_string()
}

fn command_debug_gc(_app: &mut DockApp, _args: &[String]) -> Reply {
    let rss = rss_megabytes();
    Reply::text(format!("gc: {rss} -> {rss} (0ms)"))
}

fn command_debug_windows(app: &mut DockApp, _args: &[String]) -> Reply {
    let names: Vec<&str> = app
        .row
        .entries()
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    Reply::text(format!("1 rows; {}", names.join(",")))
}

fn command_debug_toplevels(_app: &mut DockApp, _args: &[String]) -> Reply {
    Reply::text("0 toplevel(s): ")
}

fn command_debug_state(app: &mut DockApp, _args: &[String]) -> Reply {
    Reply::text(app.state.dump())
}

fn command_debug_redraw(_app: &mut DockApp, _args: &[String]) -> Reply {
    Reply::text("queued")
}

fn command_debug_live(app: &mut DockApp, args: &[String]) -> Reply {
    match args.first().map(String::as_str) {
        Some("refresh") => {
            let now = app.current_host_now_ms();
            if let Some(name) = args.get(1).map(String::as_str) {
                if name == APPLET_VOLUME || name == APPLET_BRIGHTNESS {
                    app.refresh_applet_backend(name, now);
                } else {
                    let config = app.typed_config.clone();
                    app.models.refresh_group(
                        &mut app.backend,
                        &config,
                        name,
                        now,
                        app.live.panel.name.as_deref(),
                        None,
                    );
                }
            } else {
                app.refresh_applet_backend(APPLET_VOLUME, now);
                app.refresh_applet_backend(APPLET_BRIGHTNESS, now);
                app.refresh_all_models(now);
            }
            app.sync_model_visibility();
            app.refresh_live_samples();
            Reply::text(app.live_snapshot_all())
        }
        Some(name) => Reply::text(app.live_snapshot(name)),
        None => Reply::text(app.live_snapshot_all()),
    }
}

fn debug_pointer_point(app: &DockApp, name: &str) -> Option<(f64, f64)> {
    let entry = app.row.entry(name)?;
    let icon = app.typed_config.layout.icon_size;
    let slot = entry.slot - app.router.band_start;
    let half = icon / 2.0;
    let geometry = app.row.geometry();
    Some(match geometry.grow_axis {
        Axis::Y => (
            slot + half,
            if geometry.grow_dir < 0 {
                app.typed_config.layout.pill_height - half
            } else {
                half
            },
        ),
        Axis::X => (
            if geometry.grow_dir < 0 {
                app.typed_config.layout.pill_height - half
            } else {
                half
            },
            slot + half,
        ),
    })
}

fn command_debug_pointer(app: &mut DockApp, args: &[String]) -> Reply {
    let Some(name) = args.first().map(String::as_str) else {
        return Reply::error(
            ErrorKind::Usage,
            "usage: debug pointer <applet> <enter|leave|press|touch|refresh>",
        );
    };
    let Some(action) = args.get(1).map(String::as_str) else {
        return Reply::error(
            ErrorKind::Usage,
            "usage: debug pointer <applet> <enter|leave|press|touch|refresh>",
        );
    };
    if action == "refresh" {
        let now = app.current_host_now_ms();
        if name == APPLET_VOLUME || name == APPLET_BRIGHTNESS {
            app.refresh_applet_backend(name, now);
        } else {
            let config = app.typed_config.clone();
            app.models.refresh_group(
                &mut app.backend,
                &config,
                name,
                now,
                app.live.panel.name.as_deref(),
                None,
            );
            app.sync_model_visibility();
            app.refresh_live_samples();
        }
        return Reply::text(app.live_snapshot(name));
    }
    let window = app
        .windows
        .iter()
        .find(|(_, role)| **role == crate::host::DockWindowRole::Pill)
        .map(|(id, _)| *id)
        .unwrap_or(WindowId(0));
    app.windows
        .entry(window)
        .or_insert(crate::host::DockWindowRole::Pill);
    let (x, y) = match (
        args.get(2).and_then(|raw| raw.parse::<f64>().ok()),
        args.get(3).and_then(|raw| raw.parse::<f64>().ok()),
    ) {
        (Some(x), Some(y)) => (x, y),
        _ => debug_pointer_point(app, name).unwrap_or((0.0, 0.0)),
    };
    let now_ms = app.current_host_now_ms();
    let event = match action {
        "enter" => WindowEvent::Pointer {
            window,
            kind: PointerKind::Enter,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        "leave" => WindowEvent::Pointer {
            window,
            kind: PointerKind::Leave,
            source: RuntimeInputSource::Pointer,
            x: 0.0,
            y: 0.0,
            modifiers: Default::default(),
            serial: None,
        },
        "press" => WindowEvent::Pointer {
            window,
            kind: PointerKind::Press(0x110),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        "release" => WindowEvent::Pointer {
            window,
            kind: PointerKind::Release(0x110),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        "motion" => WindowEvent::Pointer {
            window,
            kind: PointerKind::Motion,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        "touch" => WindowEvent::Touch {
            window,
            phase: TouchPhase::Down,
            id: 1,
            x,
            y,
        },
        other => {
            return Reply::error(
                ErrorKind::Usage,
                format!(
                    "unknown pointer action '{other}'; usage: debug pointer <applet> <enter|motion|leave|press|release|touch|refresh> [x y]"
                ),
            );
        }
    };
    app.handle_window_event(&event, now_ms);
    Reply::text(format!("ok {action} {name}"))
}

fn command_debug_menu(app: &mut DockApp, _args: &[String]) -> Reply {
    Reply::text(app.menus.debug_info(&app.typed_config))
}

fn command_debug_applet_only(_app: &mut DockApp, _args: &[String]) -> Reply {
    Reply::error(
        ErrorKind::Unavailable,
        "debug command is owned by the applet module",
    )
}

fn route_event_for(app: &mut DockApp, name: &str, x: f64, y: f64) -> Option<Vec<RouteEvent>> {
    let config = app.typed_config.clone();
    match name {
        "enter" => Some(
            app.router
                .route_enter(&app.row, &config, x, y, InputSource::Pointer, 0.0),
        ),
        "motion" => {
            Some(
                app.router
                    .route_motion(&app.row, &config, x, y, InputSource::Pointer, 0.0),
            )
        }
        "leave" => Some(app.router.route_leave(InputSource::Pointer, 0.0)),
        "press" => Some(
            app.router
                .route_press(&app.row, &config, x, y, InputSource::Pointer, 0.0),
        ),
        "release" => {
            Some(
                app.router
                    .route_release(&app.row, &config, x, y, InputSource::Pointer, 0.0),
            )
        }
        _ => None,
    }
}

fn command_debug_overflow(app: &mut DockApp, args: &[String]) -> Reply {
    let first = args.first().map(String::as_str);
    let second = args.get(1).map(String::as_str);
    let Some(command) = first else {
        let mut out = format!("[monitor 0] {}\n", app.row.debug_info());
        out.push_str(&app.clock_snapshot());
        return Reply::text(out);
    };
    match command {
        "reveal" => {
            app.row.begin_reveal(0.0);
            app.row.complete_session(0.0);
            let _ = app.router.settle_band(&app.row, &app.typed_config, 0.0);
            Reply::text("ok")
        }
        "mode" => {
            let Some(mode) = second.and_then(OverflowMode::parse) else {
                return Reply::error(
                    ErrorKind::Usage,
                    "usage: debug overflow mode <auto|show|hide>",
                );
            };
            app.apply_overflow_mode(mode);
            Reply::text("ok")
        }
        "move" => {
            if app.row.is_move_mode() {
                app.cancel_move_mode(0);
            } else {
                app.row.enter_move_mode(0.0);
                app.router
                    .collapse_to_slot(&app.row, &app.typed_config, APPLET_OVERFLOW, 0.0);
            }
            Reply::text("ok")
        }
        "snap-info" => Reply::text(app.row.debug_snap_info()),
        "panel" => {
            let open = !app.row.is_overflow_panel_open();
            app.row.set_overflow_panel_open(open, 0.0);
            app.clock.panel_toggled = open;
            if open {
                app.row.begin_reveal(0.0);
                app.row.complete_session(0.0);
            } else {
                app.row.end_reveal(0.0);
            }
            let _ = app.router.settle_band(&app.row, &app.typed_config, 0.0);
            Reply::text("ok")
        }
        "move-commit" => {
            if let Some(pos) = app.row.move_snap_pos().map(ToString::to_string) {
                app.state.set_position(&pos);
            }
            app.cancel_move_mode(0);
            Reply::text("ok")
        }
        "move-drag" => command_debug_overflow_move_drag(app, args),
        "dock" => command_debug_overflow_dock(app, second),
        "auto" => command_debug_overflow_auto(app, second, args),
        "route" => command_debug_overflow_route(app, second, args),
        other => {
            let _ = other;
            Reply::error(
                ErrorKind::Usage,
                "usage: debug overflow [reveal|mode <auto|show|hide>|move|panel|move-commit|move-drag <dx> <dy>|dock <0|1>|snap-info|auto <name> <0|1>|route]",
            )
        }
    }
}

fn command_debug_overflow_move_drag(app: &mut DockApp, args: &[String]) -> Reply {
    let dx = args.get(1).and_then(|raw| raw.parse::<f64>().ok());
    let dy = args.get(2).and_then(|raw| raw.parse::<f64>().ok());
    let (Some(dx), Some(dy)) = (dx, dy) else {
        return Reply::error(
            ErrorKind::Usage,
            "usage: debug overflow move-drag <dx> <dy>",
        );
    };
    app.row.begin_move_drag(false, 0.0);
    app.row.update_move_drag(dx, dy);
    app.row.end_move_drag(0.0);
    app.row.tick(app.row.config().timing.move_snap.max(0.0));
    if let Some(pos) = app.row.move_snap_pos().map(ToString::to_string) {
        app.state.set_position(&pos);
    }
    Reply::text("ok")
}

fn command_debug_overflow_dock(app: &mut DockApp, second: Option<&str>) -> Reply {
    let Some(value) = second else {
        return Reply::error(ErrorKind::Usage, "usage: debug overflow dock <0|1>");
    };
    if value != "0" && value != "1" {
        return Reply::error(ErrorKind::Usage, "usage: debug overflow dock <0|1>");
    }
    let visible = value == "1";
    app.row.set_dock_visible(visible, 0.0);
    app.router.set_ghosted(!visible, 0.0);
    Reply::text("ok")
}

fn command_debug_overflow_auto(app: &mut DockApp, second: Option<&str>, args: &[String]) -> Reply {
    let Some(name) = second else {
        return Reply::error(ErrorKind::Usage, "usage: debug overflow auto <name> <0|1>");
    };
    let Some(value) = args.get(2).map(String::as_str) else {
        return Reply::error(ErrorKind::Usage, "usage: debug overflow auto <name> <0|1>");
    };
    if value != "0" && value != "1" {
        return Reply::error(ErrorKind::Usage, "usage: debug overflow auto <name> <0|1>");
    }
    let was_transitioning = app.row.is_overflow_transitioning();
    app.row.set_applet_hidden(name, value == "1");
    app.lock_input_for_visibility_transition(was_transitioning, app.host_now_ms as f64);
    if app.row.is_revealing() {
        app.router.recompute_band(&app.row, &app.typed_config, 0.0);
    } else {
        let _ = app.router.settle_band(&app.row, &app.typed_config, 0.0);
    }
    Reply::text("ok")
}

fn command_debug_overflow_route(app: &mut DockApp, second: Option<&str>, args: &[String]) -> Reply {
    let Some(event) = second else {
        let out = format!(
            "{}\n{}",
            app.router.route_state_debug(&app.row, &app.typed_config),
            app.clock_snapshot()
        );
        return Reply::text(out);
    };
    let x = args.get(2).and_then(|raw| raw.parse::<f64>().ok());
    let y = args.get(3).and_then(|raw| raw.parse::<f64>().ok());
    let (Some(x), Some(y)) = (x, y) else {
        return Reply::error(
            ErrorKind::Usage,
            "usage: debug overflow route <enter|motion|leave|press|release> <x> <y>",
        );
    };
    if route_event_for(app, event, x, y).is_none() {
        return Reply::error(
            ErrorKind::Usage,
            "usage: debug overflow route <enter|motion|leave|press|release> <x> <y>",
        );
    }
    Reply::text(format!("routed {event}({x},{y})"))
}

fn command_debug_region(app: &mut DockApp, args: &[String]) -> Reply {
    if args.first().map(String::as_str) == Some("capture") {
        let x = args.get(1).and_then(|raw| raw.parse::<f64>().ok());
        let y = args.get(2).and_then(|raw| raw.parse::<f64>().ok());
        let (Some(x), Some(y)) = (x, y) else {
            return Reply::error(ErrorKind::Usage, "usage: dock debug region capture <x> <y>");
        };
        let (captured, applet) = app.router.capture_at(&app.row, &app.typed_config, x, y);
        return Reply::text(format!(
            "[surface 0] capture({x},{y}) captured={captured} applet={}",
            applet.as_deref().unwrap_or("none")
        ));
    }
    let geometry = app.row.geometry();
    Reply::text(format!(
        "[surface 0] pos={} {}",
        geometry.position,
        app.router.route_state_debug(&app.row, &app.typed_config)
    ))
}

fn command_debug_focus(app: &mut DockApp, _args: &[String]) -> Reply {
    let identity = &app.env.identity;
    let role_line = |role: crate::host::DockWindowRole, keymode: &str| {
        let namespace = match role {
            crate::host::DockWindowRole::Pill => identity.layer_namespace(LayerNamespace::DockPill),
            crate::host::DockWindowRole::Menu => identity.layer_namespace(LayerNamespace::DockMenu),
            crate::host::DockWindowRole::Corner => {
                identity.layer_namespace(LayerNamespace::DockCorner)
            }
        };
        let window = app
            .windows
            .iter()
            .find(|(_, candidate)| **candidate == role)
            .map(|(id, _)| *id);
        let mapped = window.is_some_and(|id| app.configured_windows.contains(&id));
        let focused = window.is_some_and(|id| app.focused_window == Some(id));
        format!(
            "{namespace} keymode={keymode} focused={focused} isActive={focused} mapped={mapped}"
        )
    };
    let pill_key = if app.row.panel_open_set().is_empty() {
        "NONE"
    } else {
        "ON_DEMAND"
    };
    let menu_key = if app.menus.open.is_some() {
        "ON_DEMAND"
    } else {
        "NONE"
    };
    Reply::text(format!(
        "{}\n{}\n{}",
        role_line(crate::host::DockWindowRole::Pill, pill_key),
        role_line(crate::host::DockWindowRole::Menu, menu_key),
        role_line(crate::host::DockWindowRole::Corner, "NONE"),
    ))
}

fn toggle_menu(app: &mut DockApp, kind: MenuKind, rows: usize, natural: f64) -> Reply {
    let opened = app.menus.toggle_at(
        kind,
        &app.typed_config,
        rows,
        natural,
        app.host_now_ms as f64,
    );
    if opened {
        app.prepare_menu(kind, app.host_now_ms);
        match kind {
            MenuKind::Wifi => Reply::text("opened wifi menu"),
            MenuKind::Bluetooth => Reply::text("opened bluetooth menu"),
            MenuKind::ScreengrabCapture => Reply::text("opened screengrab capture menu"),
            MenuKind::ScreengrabSettings => Reply::text("opened screengrab settings menu"),
        }
    } else {
        Reply::text("closed")
    }
}

fn command_menu_wifi(app: &mut DockApp, _args: &[String]) -> Reply {
    toggle_menu(
        app,
        MenuKind::Wifi,
        1,
        app.typed_config.appearance.menu.width,
    )
}

fn command_menu_bluetooth(app: &mut DockApp, _args: &[String]) -> Reply {
    toggle_menu(
        app,
        MenuKind::Bluetooth,
        1,
        app.typed_config.appearance.menu.width,
    )
}

fn command_menu_close(app: &mut DockApp, _args: &[String]) -> Reply {
    app.close_menu(app.host_now_ms);
    Reply::text("closed")
}

fn command_menu_screengrab_capture(app: &mut DockApp, _args: &[String]) -> Reply {
    if app.menus.open == Some(MenuKind::ScreengrabCapture) {
        app.close_menu(app.host_now_ms);
        return Reply::text("closed");
    }
    if !app.typed_config.screengrab.show_dock {
        return Reply::text("hidden: screengrab.showDock is off");
    }
    toggle_menu(app, MenuKind::ScreengrabCapture, 1, 142.0)
}

fn command_menu_screengrab_settings(app: &mut DockApp, _args: &[String]) -> Reply {
    toggle_menu(app, MenuKind::ScreengrabSettings, 1, 320.0)
}

fn command_screengrab_capture(app: &mut DockApp, args: &[String]) -> Reply {
    let mode = args.first().map(String::as_str);
    let geometry = args.get(1).map(String::as_str);
    let valid_mode = matches!(mode, Some("still" | "video"));
    let valid_geometry = matches!(geometry, Some("fullscreen" | "window" | "select"));
    if !valid_mode || !valid_geometry {
        return Reply::error(
            ErrorKind::Usage,
            "usage: dock screengrab capture <still|video> <fullscreen|window|select>",
        );
    }
    let video = mode == Some("video");
    let now = app.host_now_ms as f64;
    match app.run_capture(geometry.unwrap_or("select"), video, now, true) {
        crate::app::CaptureOutcome::Cancelled => Reply::text("cancelled"),
        crate::app::CaptureOutcome::Pending { file, .. }
        | crate::app::CaptureOutcome::Saved { file, .. } => Reply::text(format!("saved: {file}")),
        crate::app::CaptureOutcome::Failed { file } => {
            Reply::text(format!("error: capture failed: {file}"))
        }
    }
}

fn command_tablet_get(app: &mut DockApp, _args: &[String]) -> Reply {
    let backend_info = match app.backend.call("tablet", "tabletInfo", &[]) {
        AppletEnvelope::Ok(Value::String(text)) => text,
        AppletEnvelope::Ok(value) => value.to_string(),
        AppletEnvelope::Error(error) => format!("tabletInfo error: {}", error.message),
    };
    Reply::text(format!("{backend_info} {}", app.panel_auto_close.info()))
}

fn command_tablet_set(app: &mut DockApp, args: &[String]) -> Reply {
    let value = args.first().map(String::as_str);
    if !matches!(value, Some("on" | "off" | "auto")) {
        return Reply::error(ErrorKind::Usage, "usage: tablet set <on|off|auto>");
    }
    let value = value.unwrap_or("auto");
    match app.backend.call(
        "tablet",
        "setTabletOverride",
        &[Value::String(value.to_string())],
    ) {
        AppletEnvelope::Ok(_) => {
            if value != "auto" {
                app.panel_auto_close.set_tablet(value == "on", 0.0);
            }
            Reply::text(format!("tablet mode: {value}"))
        }
        AppletEnvelope::Error(error) => Reply::error(ErrorKind::Unavailable, error.message),
    }
}

impl DockApp {
    fn clock_snapshot(&self) -> String {
        let active = self
            .clock
            .is_active(self.row.is_move_mode() || self.row.is_revealed());
        format!(
            "clk active={active} move={} rev={} pill={} cur={} fade={:.2} reap={} mode={:?}",
            self.row.is_move_mode(),
            self.row.is_revealed(),
            self.clock.panel_toggled,
            self.clock.cursor_in_overflow,
            self.clock.fade,
            self.clock_timeline.reappear_pending(),
            self.typed_config.appearance.clock.mode
        )
    }
}

/// Keep the clock mode name used by debug snapshots stable.
pub fn clock_mode_name(mode: ClockMode) -> &'static str {
    match mode {
        ClockMode::Analogue => "analogue",
        ClockMode::Digital => "digital",
        ClockMode::Clean => "clean",
    }
}

/// Build a small config summary for host diagnostics.
pub fn config_summary(config: &DockConfig) -> String {
    format!(
        "applets={} iconSize={} pillHeight={} mode={}",
        config.applets.join(","),
        config.layout.icon_size,
        config.layout.pill_height,
        clock_mode_name(config.appearance.clock.mode)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tinshell_paths::{MapEnv, Paths};

    fn app() -> DockApp {
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tinshell-dock-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = MapEnv::new()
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
        let paths = Paths::resolve(&env).unwrap();
        let env = tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("dock", "dock"),
            paths,
        };
        let mut app =
            DockApp::mount_with_backend(env, &[], tinshell_applets::Backend::empty()).unwrap();
        let fake = std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
        app.external = fake.clone();
        app.models.external = Some(fake);
        app
    }

    fn invoke(app: &mut DockApp, argv: &[&str]) -> Reply {
        let registry = app.register_commands();
        let argv: Vec<String> = argv.iter().map(|part| (*part).to_string()).collect();
        registry.invoke(app, &argv)
    }

    #[test]
    fn registry_registers_every_dock_and_applets_route() {
        let mut app = app();
        let registry = app.register_commands();
        assert!(registry.has_route("dock", &["ping"]));
        for path in COMMAND_PATHS {
            assert!(registry.has_route("dock", path), "missing route {path:?}");
        }
        assert!(registry.has_route("applets", &[]));
        assert_eq!(
            registry.invoke(&mut app, &["dock".into(), "ping".into()]),
            Reply::text("pong")
        );
        let config = registry.invoke(
            &mut app,
            &[
                "dock".into(),
                "config".into(),
                "get".into(),
                "applets".into(),
            ],
        );
        match config {
            Reply::Json { value } => assert_eq!(value.as_array().map(Vec::len), Some(12)),
            other => panic!("expected applets array, got {other:?}"),
        }
        let applets = registry.invoke(
            &mut app,
            &["applets".into(), "volume".into(), "volumeState".into()],
        );
        match applets {
            Reply::Json { value } => assert!(value.get("ok").is_some(), "expected applet envelope"),
            other => panic!("expected envelope, got {other:?}"),
        }
    }

    #[test]
    fn config_update_validates_writes_and_syncs_live_config() {
        let mut app = app();
        let reply = invoke(
            &mut app,
            &[
                "dock",
                "config",
                "update",
                r#"{"layout.iconSize":30,"appearance.clock.mode":"clean"}"#,
            ],
        );
        assert_eq!(reply, Reply::text("ok"));
        assert_eq!(app.typed_config.layout.icon_size, 30.0);
        assert_eq!(app.typed_config.appearance.clock.mode, ClockMode::Clean);
        let invalid = invoke(
            &mut app,
            &["dock", "config", "update", r#"{"layout.iconSize":"big"}"#],
        );
        assert!(matches!(
            invalid,
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        let malformed = invoke(&mut app, &["dock", "config", "update", "not-json"]);
        assert!(matches!(
            malformed,
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        let empty = invoke(&mut app, &["dock", "config", "update", "{}"]);
        assert!(matches!(
            empty,
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        let baked = invoke(
            &mut app,
            &["dock", "config", "update", r#"{"layout.pillHeight":150}"#],
        );
        assert_eq!(baked, Reply::text("ok"));
        assert_eq!(app.typed_config.layout.pill_height, 150.0);
    }

    #[test]
    fn debug_focus_reports_real_mapped_keymode_and_focus_state() {
        let mut app = app();
        let pill = WindowId(1);
        let menu = WindowId(2);
        let corner = WindowId(3);
        app.register_window(pill, crate::host::DockWindowRole::Pill);
        app.register_window(menu, crate::host::DockWindowRole::Menu);
        app.register_window(corner, crate::host::DockWindowRole::Corner);
        for window in [pill, menu, corner] {
            app.handle_window_event(
                &WindowEvent::Configure {
                    window,
                    width: 114,
                    height: 140,
                },
                0,
            );
        }
        app.handle_window_event(
            &WindowEvent::Focus {
                window: pill,
                focused: true,
            },
            0,
        );
        let Reply::Text { text } = invoke(&mut app, &["dock", "debug", "focus"]) else {
            panic!("expected focus text");
        };
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(
            lines[0].ends_with("keymode=NONE focused=true isActive=true mapped=true"),
            "{text}"
        );
        assert!(
            lines[1].ends_with("keymode=NONE focused=false isActive=false mapped=true"),
            "{text}"
        );
        assert!(
            lines[2].ends_with("keymode=NONE focused=false isActive=false mapped=true"),
            "{text}"
        );

        app.menus.open = Some(MenuKind::Wifi);
        app.row.set_panel_open("volume", true);
        app.handle_window_event(
            &WindowEvent::Focus {
                window: pill,
                focused: false,
            },
            1,
        );
        app.handle_window_event(
            &WindowEvent::Focus {
                window: menu,
                focused: true,
            },
            1,
        );
        let Reply::Text { text } = invoke(&mut app, &["dock", "debug", "focus"]) else {
            panic!("expected focus text");
        };
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].ends_with("keymode=ON_DEMAND focused=false isActive=false mapped=true"),
            "{text}"
        );
        assert!(
            lines[1].ends_with("keymode=ON_DEMAND focused=true isActive=true mapped=true"),
            "{text}"
        );
    }

    #[test]
    fn debug_geo_lists_all_twelve_placements() {
        let mut app = app();
        let reply = invoke(&mut app, &["dock", "debug", "geo"]);
        let Reply::Text { text } = reply else {
            panic!("expected text");
        };
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 12);
        assert!(lines[0].starts_with("bottom-middle: rot=0 growDir=-1 rowAxis=x align=center"));
        assert!(lines.iter().any(|line| line.starts_with("right-bottom:")));
    }

    #[test]
    fn screen_capture_settles_visibility_and_schedules_backend() {
        let (mut app, calls) = capture_app(Some("0,0 10x10"), true);
        app.config.set_live("screengrab.showDock", json!(false));
        app.sync_config();
        assert_eq!(
            invoke(
                &mut app,
                &["dock", "screengrab", "capture", "still", "fullscreen"]
            ),
            Reply::text("saved: /tmp/tinshell-capture-fixture.png")
        );
        assert!(!app.row.is_dock_visible());
        assert!(app.capture_active);
        assert!(
            !calls
                .lock()
                .unwrap()
                .iter()
                .any(|(member, _)| member == "takeStill")
        );
        app.tick(80);
        assert!(app.row.is_dock_visible());
        assert!(!app.capture_active);
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|(member, _)| member == "takeStill")
        );
    }

    #[test]
    fn menu_commands_toggle_and_capture_respects_show_dock() {
        let mut app = app();
        assert_eq!(
            invoke(&mut app, &["dock", "menu", "wifi"]),
            Reply::text("opened wifi menu")
        );
        assert_eq!(app.menus.open, Some(MenuKind::Wifi));
        assert_eq!(
            invoke(&mut app, &["dock", "menu", "wifi"]),
            Reply::text("closed")
        );
        assert_eq!(app.menus.open, None);
        assert_eq!(
            invoke(&mut app, &["dock", "menu", "bluetooth"]),
            Reply::text("opened bluetooth menu")
        );
        assert_eq!(
            invoke(&mut app, &["dock", "menu", "close"]),
            Reply::text("closed")
        );
        assert_eq!(
            invoke(&mut app, &["dock", "menu", "screengrab-capture"]),
            Reply::text("opened screengrab capture menu")
        );
        assert_eq!(
            invoke(&mut app, &["dock", "menu", "screengrab-settings"]),
            Reply::text("opened screengrab settings menu")
        );
        app.sync_config();
        app.config.set_live("screengrab.showDock", json!(false));
        app.sync_config();
        app.close_menu(0);
        assert_eq!(
            invoke(&mut app, &["dock", "menu", "screengrab-capture"]),
            Reply::text("hidden: screengrab.showDock is off")
        );
    }

    #[test]
    fn overflow_debug_commands_drive_reveal_mode_move_and_dock_visibility() {
        let mut app = app();
        assert_eq!(
            invoke(&mut app, &["dock", "debug", "overflow", "mode", "show"]),
            Reply::text("ok")
        );
        assert_eq!(app.row.mode(), OverflowMode::Show);
        assert_eq!(app.state.overflow_mode(), "show");
        assert_eq!(
            invoke(&mut app, &["dock", "debug", "overflow", "reveal"]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut app, &["dock", "debug", "overflow", "move"]),
            Reply::text("ok")
        );
        assert!(app.row.is_move_mode());
        let moved = invoke(
            &mut app,
            &["dock", "debug", "overflow", "move-drag", "0", "-300"],
        );
        assert_eq!(moved, Reply::text("ok"));
        assert_eq!(
            invoke(&mut app, &["dock", "debug", "overflow", "move-commit"]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut app, &["dock", "debug", "overflow", "dock", "0"]),
            Reply::text("ok")
        );
        assert!(app.row.is_ghosted());
        assert_eq!(
            invoke(&mut app, &["dock", "debug", "overflow", "dock", "1"]),
            Reply::text("ok")
        );
        assert!(!app.row.is_ghosted());
        assert!(matches!(
            invoke(&mut app, &["dock", "debug", "overflow", "bogus"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
    }

    #[test]
    fn region_capture_probe_and_route_debug_use_surface_geometry() {
        let mut app = app();
        assert_eq!(
            invoke(&mut app, &["dock", "debug", "overflow", "mode", "show"]),
            Reply::text("ok")
        );
        let slot = app.row.entry("volume").unwrap().slot - app.router.band_start;
        let x = slot + 17.0;
        let y = if app.row.geometry().grow_dir < 0 {
            app.typed_config.layout.pill_height - 17.0
        } else {
            17.0
        };
        let reply = invoke(
            &mut app,
            &[
                "dock",
                "debug",
                "region",
                "capture",
                &x.to_string(),
                &y.to_string(),
            ],
        );
        let Reply::Text { text } = reply else {
            panic!("expected text");
        };
        assert!(text.contains("captured=true"), "{text}");
        assert!(text.contains("applet=volume"));
        assert!(matches!(
            invoke(&mut app, &["dock", "debug", "region", "capture", "bad"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        let routed = invoke(
            &mut app,
            &[
                "dock",
                "debug",
                "overflow",
                "route",
                "enter",
                &x.to_string(),
                &y.to_string(),
            ],
        );
        assert_eq!(routed, Reply::text(format!("routed enter({x},{y})")));
    }

    #[test]
    fn tablet_set_validates_and_reports_backend_gap() {
        let mut app = app();
        assert!(matches!(
            invoke(&mut app, &["dock", "tablet", "set", "maybe"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        let reply = invoke(&mut app, &["dock", "tablet", "set", "on"]);
        match reply {
            Reply::Text { text } => assert_eq!(text, "tablet mode: on"),
            Reply::Error { error, .. } => assert_eq!(error, ErrorKind::Unavailable),
            other => panic!("unexpected tablet set reply: {other:?}"),
        }
        let get = invoke(&mut app, &["dock", "tablet", "get"]);
        let Reply::Text { text } = get else {
            panic!("expected text");
        };
        assert!(text.contains("panelOpen=0"));
        assert!(text.contains("tabletCloseMs=3000"));
        assert!(text.contains("touchCloseMs=5000"));
    }

    type CaptureCalls = std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>;

    struct CaptureDomain {
        name: &'static str,
        geometry: Option<&'static str>,
        still_ok: bool,
        calls: CaptureCalls,
    }

    impl tinshell_applets::domains::Domain for CaptureDomain {
        fn name(&self) -> &'static str {
            self.name
        }

        fn members(&self) -> &'static [&'static str] {
            if self.name == "screengrab" {
                &[
                    "resolveGeometry",
                    "takeStill",
                    "startRecording",
                    "stopRecording",
                ]
            } else {
                &["renderCapturePath"]
            }
        }

        fn call(
            &mut self,
            member: &str,
            args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            self.calls.lock().unwrap().push((
                member.to_string(),
                serde_json::to_string(args).unwrap_or_default(),
            ));
            match (self.name, member) {
                ("screengrab", "resolveGeometry") => {
                    let mode = args.first().and_then(Value::as_str).unwrap_or("");
                    Ok(match self.geometry {
                        Some(geo) if mode == "fullscreen" || mode == "window" => {
                            Value::String(geo.to_string())
                        }
                        _ => Value::Null,
                    })
                }
                ("screengrab", "takeStill") => Ok(Value::Bool(self.still_ok)),
                ("screengrab", "startRecording") => Ok(Value::Null),
                ("screengrab-naming", "renderCapturePath") => Ok(Value::String(
                    "/tmp/tinshell-capture-fixture.png".to_string(),
                )),
                _ => Ok(Value::Null),
            }
        }
    }

    fn capture_app(geometry: Option<&'static str>, still_ok: bool) -> (DockApp, CaptureCalls) {
        let mut app = app();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut backend = tinshell_applets::Backend::empty();
        for name in ["screengrab", "screengrab-naming"] {
            backend.register_domain(Box::new(CaptureDomain {
                name,
                geometry,
                still_ok,
                calls: calls.clone(),
            }));
        }
        app.backend = backend;
        app.notify_command = std::path::PathBuf::from("/bin/true");
        (app, calls)
    }

    #[test]
    fn screengrab_capture_runs_stills_video_and_cancel_from_fake_backend() {
        let mut app = app();
        assert!(matches!(
            invoke(&mut app, &["dock", "screengrab", "capture", "still"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));

        let (mut app, calls) = capture_app(None, true);
        assert_eq!(
            invoke(
                &mut app,
                &["dock", "screengrab", "capture", "still", "select"]
            ),
            Reply::text("cancelled")
        );
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .all(|(member, _)| member == "resolveGeometry")
        );

        let (mut app, calls) = capture_app(Some("0,0 10x10"), true);
        assert_eq!(
            invoke(
                &mut app,
                &["dock", "screengrab", "capture", "still", "window"]
            ),
            Reply::text("saved: /tmp/tinshell-capture-fixture.png")
        );
        assert_eq!(app.typed_config.screengrab.capture_mode, "window");
        app.tick(1000);
        let recorded = calls.lock().unwrap().clone();
        assert!(recorded.iter().any(|(member, _)| member == "takeStill"));
        assert!(
            recorded
                .iter()
                .any(|(member, _)| member == "renderCapturePath")
        );

        let (mut app, calls) = capture_app(Some("0,0 10x10"), true);
        assert_eq!(
            invoke(
                &mut app,
                &["dock", "screengrab", "capture", "video", "fullscreen"]
            ),
            Reply::text("saved: /tmp/tinshell-capture-fixture.png")
        );
        app.tick(80);
        assert!(app.models.screengrab.recording);
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|(member, _)| member == "startRecording")
        );

        let (mut app, _) = capture_app(Some("0,0 10x10"), false);
        assert_eq!(
            invoke(
                &mut app,
                &["dock", "screengrab", "capture", "still", "fullscreen"]
            ),
            Reply::text("saved: /tmp/tinshell-capture-fixture.png")
        );
        app.tick(1000);
        assert!(!app.capture_active);
    }

    #[test]
    fn screengrab_capture_expands_home_under_app_env() {
        let (mut app, _calls) = capture_app(Some("0,0 10x10"), true);
        let expected = app.env.paths.home.join("Pictures/ScreenCaptures");
        assert!(!expected.exists(), "capture fixture home must start clean");
        assert_eq!(
            invoke(
                &mut app,
                &["dock", "screengrab", "capture", "still", "fullscreen"]
            ),
            Reply::text("saved: /tmp/tinshell-capture-fixture.png")
        );
        assert!(
            expected.is_dir(),
            "capture directory must expand under the app env home: {}",
            expected.display()
        );
    }

    #[test]
    fn clock_debug_reports_reappear_and_reappear_stamps_the_dial_time() {
        let mut app = app();
        app.apply_overflow_mode(crate::state::OverflowMode::Hide);
        app.clock.cursor_in_overflow = true;
        app.tick_with_clock(0, Some(crate::clock::DialTime::fixed(8, 0, 0)));
        app.tick_with_clock(300, Some(crate::clock::DialTime::fixed(8, 0, 0)));
        assert_eq!(app.clock.fade, 0.0);
        app.clock.cursor_in_overflow = false;
        app.tick_with_clock(400, Some(crate::clock::DialTime::fixed(8, 0, 0)));
        let snapshot = app.clock_snapshot();
        assert!(snapshot.contains("reap=true"), "{snapshot}");
        app.clock_deadline_ms = Some(9_000);
        let reappear_at = 400 + app.typed_config.appearance.clock.reappear_ms as u64;
        app.tick_with_clock(reappear_at, Some(crate::clock::DialTime::fixed(9, 30, 45)));
        assert_eq!(app.clock.time.second, 45);
        assert!(app.clock.fade < 1.0);
        assert!(app.clock_snapshot().contains("reap=false"));
        app.tick_with_clock(
            reappear_at + 300,
            Some(crate::clock::DialTime::fixed(9, 30, 45)),
        );
        assert_eq!(app.clock.fade, 1.0);
    }

    #[test]
    fn quit_starts_shutdown_animation_and_replies_quitting() {
        let mut app = app();
        assert_eq!(invoke(&mut app, &["dock", "quit"]), Reply::text("quitting"));
        assert!(app.shutdown_phase.is_some());
        assert!(!app.quit_requested);
        assert!(app.row.blocks_interaction());
    }

    #[test]
    fn debug_snapshots_have_stable_prefixes() {
        let mut app = app();
        assert_eq!(
            invoke(&mut app, &["dock", "debug", "windows"]),
            Reply::text(
                "1 rows; performance,battery,media,volume,brightness,screengrab,wifi,bluetooth,workspaces,keyboard,lockSession,power,overflow"
            )
        );
        let Reply::Text { text } = invoke(&mut app, &["dock", "debug", "state"]) else {
            panic!("expected state dump");
        };
        assert!(text.contains("\"version\": 1"));
        let Reply::Text { text: focus } = invoke(&mut app, &["dock", "debug", "focus"]) else {
            panic!("expected focus dump");
        };
        assert!(focus.contains("dock-pill keymode=NONE"));
    }
}
