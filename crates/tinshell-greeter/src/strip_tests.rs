use std::os::unix::net::UnixListener;
use std::thread;

use serde_json::json;

use super::*;
use crate::test_support::ShortTempDir;

fn scratch_dir() -> ShortTempDir {
    ShortTempDir::new("strip")
}

#[test]
fn local_and_session_domains_are_split() {
    for domain in LOCAL_DOMAINS {
        assert!(StripHost::is_local_domain(domain), "{domain}");
        assert!(!StripHost::is_session_domain(domain), "{domain}");
    }
    for domain in SESSION_SOCKET_DOMAINS {
        assert!(StripHost::is_session_domain(domain), "{domain}");
        assert!(!StripHost::is_local_domain(domain), "{domain}");
    }
    assert!(StripHost::is_local_domain("battery"));
    assert!(StripHost::is_local_domain("volume"));
    assert!(StripHost::is_local_domain("power-supply-events"));
    assert!(StripHost::is_session_domain("mpris"));
    assert!(StripHost::is_session_domain("media-window"));
}

#[test]
fn power_actions_map_to_logind_methods() {
    assert_eq!(logind_method("sleep"), Some("Suspend"));
    assert_eq!(logind_method("hibernate"), Some("Hibernate"));
    assert_eq!(logind_method("reboot"), Some("Reboot"));
    assert_eq!(logind_method("shutdown"), Some("PowerOff"));
    assert_eq!(logind_method("lock"), None);
    assert_eq!(logind_method("logout"), None);
    assert!(!volume_available(false));
    assert!(volume_available(true));
    let host = StripHost::new(8.0);
    assert_eq!(host.margin_bottom, 8.0);
    assert!(host.applets.is_empty());
}

#[test]
fn power_action_builds_busctl_call_and_handles_unknown_actions() {
    let call = logind_call("reboot").unwrap();
    assert_eq!(call.method, "Reboot");
    assert_eq!(
        call.argv,
        vec![
            "--system",
            "call",
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "Reboot",
            "b",
            "true",
        ]
    );
    let mut seen = None;
    let ok = execute_power_action_with("shutdown", &mut |call| {
        seen = Some(call.method.clone());
        true
    });
    assert!(ok);
    assert_eq!(seen.as_deref(), Some("PowerOff"));
    let mut called = false;
    assert!(!execute_power_action_with("lock", &mut |_| {
        called = true;
        true
    }));
    assert!(!called);
}

#[test]
fn local_sample_sources_gate_unavailable_hardware() {
    let dir = scratch_dir();
    let capacity = dir.join("capacity");
    assert!(!battery_capacity_readable(&capacity));
    std::fs::write(&capacity, "72\n").unwrap();
    assert!(battery_capacity_readable(&capacity));
    std::fs::write(&capacity, "").unwrap();
    assert!(!battery_capacity_readable(&capacity));
    let backlight = dir.join("backlight");
    assert!(!brightness_level_readable(&backlight));
    std::fs::create_dir_all(backlight.join("intel_backlight")).unwrap();
    std::fs::write(backlight.join("intel_backlight/brightness"), "50\n").unwrap();
    assert!(brightness_level_readable(&backlight));
    let stat = dir.join("stat");
    let meminfo = dir.join("meminfo");
    assert!(!performance_counters_readable(&stat, &meminfo));
    std::fs::write(&stat, "cpu  1 2 3\n").unwrap();
    std::fs::write(&meminfo, "MemTotal: 1 kB\n").unwrap();
    assert!(performance_counters_readable(&stat, &meminfo));
}

#[test]
fn local_backend_binds_required_domains_and_refuses_home_files() {
    let mut backend = local_backend(false);
    for name in [
        "battery",
        "brightness",
        "cpu",
        "system",
        "power-profile",
        "tlp",
        "power-supply-events",
        "volume",
        "fs",
    ] {
        assert!(backend.has_domain(name), "missing {name}");
    }
    let envelope = backend.call("fs", "readUserFileAsync", &[json!("/etc/passwd")]);
    match envelope {
        AppletEnvelope::Ok(value) => {
            assert_eq!(value, json!({"ok": false, "contents": ""}));
        }
        other => panic!("expected refusal, got {other:?}"),
    }
    let envelope = backend.call(
        "fs",
        "writeUserFileAsync",
        &[json!("/tmp/x"), json!("data")],
    );
    match envelope {
        AppletEnvelope::Ok(value) => assert_eq!(value, json!(false)),
        other => panic!("expected refusal, got {other:?}"),
    }
    let envelope = backend.call("volume", "sinkReady", &[json!({"id": 1, "channels": [1]})]);
    match envelope {
        AppletEnvelope::Ok(value) => assert_eq!(value, json!(false)),
        other => panic!("expected no-sink answer, got {other:?}"),
    }
}

#[test]
fn volume_reports_no_sink_before_login_and_lock_flag_keeps_the_domain() {
    let mut login = local_backend(false);
    let envelope = login.call("volume", "volumeState", &[]);
    match envelope {
        AppletEnvelope::Ok(value) => {
            assert_eq!(value["available"], json!(false));
            assert_eq!(value["volume"], json!(0));
        }
        other => panic!("expected no-sink reading, got {other:?}"),
    }
    let envelope = login.call("volume", "setVolume", &[json!(50)]);
    assert!(matches!(envelope, AppletEnvelope::Ok(Value::Null)));
    let lock = local_backend(true);
    assert!(lock.has_domain("volume"));
}

#[test]
fn strip_cells_gate_on_samples_follow_media_and_keep_power() {
    let applets: Vec<String> = [
        "battery",
        "performance",
        "media",
        "volume",
        "brightness",
        "power",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let mut state = StripState::new(&applets);
    assert_eq!(state.visible_names(), vec!["power".to_string()]);
    state.set_sample_ready("battery", true);
    state.set_sample_ready("brightness", true);
    state.set_sample_ready("performance", true);
    assert_eq!(
        state.visible_names(),
        vec![
            "battery".to_string(),
            "performance".to_string(),
            "brightness".to_string(),
            "power".to_string()
        ]
    );
    assert!(!state.visible_names().contains(&"volume".to_string()));
    state.set_transport(true);
    state.set_sample(
        "media",
        StripIconSample {
            available: true,
            percent: None,
            muted: false,
            glyph: Some("play".into()),
        },
    );
    let visible = state.visible_names();
    assert!(visible.contains(&"media".to_string()));
    assert!(visible.contains(&"volume".to_string()));
    state.set_row_hidden("power", true);
    assert!(state.visible_names().contains(&"power".to_string()));
    state.set_transport(false);
    let visible = state.visible_names();
    assert!(!visible.contains(&"media".to_string()));
    assert!(!visible.contains(&"volume".to_string()));
    assert!(visible.contains(&"power".to_string()));
    let cells = state.render_cells();
    assert_eq!(cells.len(), applets.len());
    assert!(
        cells
            .iter()
            .any(|cell| cell.name == "media" && !cell.visible)
    );
}

#[test]
fn session_socket_client_exchanges_hello_request_and_reply() {
    let dir = scratch_dir();
    let socket = dir.join("applets.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let hello =
            read_frame::<_, ClientFrame>(&mut stream, tinshell_ipc::MAX_FRAME_BYTES).unwrap();
        match hello {
            ClientFrame::Hello { id, proto } => {
                assert_eq!(proto, APPLETS_SOCKET_PROTO);
                write_frame(
                    &mut stream,
                    &ServerFrame::Hello {
                        id,
                        proto: APPLETS_SOCKET_PROTO,
                        pid: 1,
                        user: "greeter".into(),
                        build: None,
                    },
                    tinshell_ipc::MAX_FRAME_BYTES,
                )
                .unwrap();
            }
            other => panic!("expected hello, got {other:?}"),
        }
        let request =
            read_frame::<_, ClientFrame>(&mut stream, tinshell_ipc::MAX_FRAME_BYTES).unwrap();
        match request {
            ClientFrame::Request {
                id, domain, member, ..
            } => {
                assert_eq!(domain, "mpris");
                assert_eq!(member, "mprisState");
                write_frame(
                    &mut stream,
                    &ServerFrame::Reply {
                        id,
                        envelope: AppletEnvelope::ok(json!({"event": [{
                            "noPlayer": false,
                            "playing": true,
                            "player": "mpv",
                            "title": "Track",
                            "artist": "Artist",
                            "positionUs": 0,
                            "lengthUs": 1000,
                            "sampledAtUs": 1
                        }]})),
                    },
                    tinshell_ipc::MAX_FRAME_BYTES,
                )
                .unwrap();
            }
            other => panic!("expected request, got {other:?}"),
        }
    });
    let mut client = SessionSocketClient::new(&socket).with_timeout(Duration::from_secs(3));
    let envelope = probe_session_media(&mut client).unwrap();
    let value = match envelope {
        AppletEnvelope::Ok(value) => value,
        other => panic!("expected ok envelope, got {other:?}"),
    };
    let parsed = MediaStripState::from_envelope(&value, 0).unwrap();
    assert_eq!(parsed.player, "mpv");
    assert!(parsed.playing);
    server.join().unwrap();
}

#[test]
fn session_socket_client_reports_missing_socket() {
    let dir = scratch_dir();
    let mut client = SessionSocketClient::new(dir.join("missing.sock"));
    assert!(matches!(
        probe_session_media(&mut client),
        Err(StripSocketError::Io(_))
    ));
}

#[test]
fn media_state_parses_event_envelope_and_camel_case_keys() {
    let playing = MediaStripState::from_envelope(
        &json!({"event": [{
            "noPlayer": false,
            "playing": true,
            "player": "spotify",
            "title": "Song",
            "artist": "Band",
            "positionUs": 25_000_000,
            "lengthUs": 100_000_000,
            "sampledAtUs": 7
        }]}),
        1_000,
    )
    .unwrap();
    assert!(!playing.no_player);
    assert!(playing.playing);
    assert_eq!(playing.player, "spotify");
    assert_eq!(playing.title, "Song");
    assert_eq!(playing.artist, "Band");
    assert_eq!(playing.progress_at(1_000), 0.25);
    assert!((playing.progress_at(1_100) - 0.251).abs() < 1e-9);

    let none = MediaStripState::from_envelope(
        &json!({"event": [{"noPlayer": true, "playing": false}]}),
        1_000,
    )
    .unwrap();
    assert!(none.no_player);
    assert!(!none.playing);
    assert!(MediaStripState::from_envelope(&json!({"event": []}), 1_000).is_none());
}

#[test]
fn strip_advances_eased_values_readout_tick_and_appear_fade() {
    let config = DockConfig::default();
    let applets: Vec<String> = ["battery", "performance", "media", "volume", "power"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut state = StripState::new(&applets);
    state.set_config(config.clone());
    state.set_now_ms(1_000);

    state.set_battery_state(50.0, "Discharging", None);
    let battery_value = |state: &StripState| {
        state
            .render_cells()
            .into_iter()
            .find(|cell| cell.name == "battery")
            .and_then(|cell| match cell.visual {
                Some(LiveVisual::Battery(sample)) => Some(sample.value),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(battery_value(&state), 50.0);
    state.set_now_ms(1_100);
    state.set_battery_state(90.0, "Discharging", None);
    state.advance(1_200, &config);
    let mid = battery_value(&state);
    assert!(mid > 50.0 && mid < 90.0, "eased value {mid}");
    assert!(state.next_deadline_ms(1_116, &config).is_some());
    for _ in 0..200 {
        state.advance(state.now_ms() + 16, &config);
    }
    assert!((battery_value(&state) - 90.0).abs() < 1e-9);

    state.set_performance_temp(Some(40.0));
    state.set_now_ms(2_000);
    state.set_performance_temp(Some(70.0));
    state.advance(2_050, &config);
    let temp = state
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "performance")
        .and_then(|cell| match cell.visual {
            Some(LiveVisual::Step(step)) => match step.icon {
                StepIcon::Performance { temp, .. } => temp,
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    assert!(temp > 40.0 && temp < 70.0, "ticked temp {temp}");

    state.set_volume_state(true, 35.0, false, "speaker");
    state.set_now_ms(3_000);
    state.set_volume_state(true, 80.0, false, "speaker");
    state.advance(3_050, &config);
    let volume = state
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "volume")
        .and_then(|cell| cell.live)
        .unwrap();
    assert!(volume.value > 35.0 && volume.value < 80.0);

    let fresh_applets = vec!["battery".to_string(), "power".to_string()];
    let mut fresh = StripState::new(&fresh_applets);
    fresh.set_config(config.clone());
    fresh.set_now_ms(4_000);
    fresh.set_battery_state(60.0, "Charging", None);
    let appear = fresh
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "battery")
        .map(|cell| cell.appear)
        .unwrap();
    assert!(appear < 1.0);
    fresh.advance(4_100, &config);
    let mid_appear = fresh
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "battery")
        .map(|cell| cell.appear)
        .unwrap();
    assert!(mid_appear > appear && mid_appear < 1.0);
    fresh.advance(4_500, &config);
    let settled = fresh
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "battery")
        .map(|cell| cell.appear)
        .unwrap();
    assert_eq!(settled, 1.0);
}

fn brightness_power_state(config: &DockConfig) -> StripState {
    let applets: Vec<String> = ["brightness", "power"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut state = StripState::new(&applets);
    state.set_config(config.clone());
    state.set_now_ms(1_000);
    state.set_brightness_state(70.0);
    state
}

fn disc_centre(
    state: &StripState,
    config: &DockConfig,
    name: &str,
    width: f64,
    height: f64,
    margin: f64,
) -> Point {
    let visible = state.visible_names();
    let index = visible
        .iter()
        .position(|candidate| candidate == name)
        .unwrap();
    let slot = index as f64 * (config.layout.icon_size + config.layout.spacing);
    let (origin_x, origin_y) = state.strip_origin(width, height, margin);
    Point::new(
        origin_x + slot + config.layout.icon_size / 2.0,
        origin_y
            + (config.layout.pill_height - config.layout.icon_size)
            + config.layout.icon_size / 2.0,
    )
}

#[test]
fn strip_panel_open_grows_linearly_and_closes_with_cubic_ease_in() {
    let config = DockConfig::default();
    let mut state = brightness_power_state(&config);
    let width = 1_440.0;
    let height = 900.0;
    let margin = 8.0;
    let point = disc_centre(&state, &config, "brightness", width, height, margin);
    assert!(state.pointer_press(point, width, height, margin, false));
    assert_eq!(state.panel_name(), Some("brightness"));
    assert_eq!(state.panel.growth, 0.0);
    assert!(state.panel.is_animating());

    let pill_anim = config.timing.pill_anim;
    let open_start = 1_000u64;
    let open_end = open_start + pill_anim as u64;
    let mut now = open_start;
    let mut open_frames = 0usize;
    let mut first_open_growth = None;
    while state.panel.is_animating() {
        now = state
            .next_deadline_ms(now, &config)
            .expect("open frame deadline");
        assert!(now <= open_end, "open frame passed end at {now}");
        assert!(state.advance(now, &config));
        open_frames += 1;
        let expected = ((now - open_start) as f64 / pill_anim).clamp(0.0, 1.0);
        assert!(
            (state.panel.growth - expected).abs() < 1e-9,
            "open frame t={now}: growth {} expected {expected}",
            state.panel.growth
        );
        if first_open_growth.is_none() {
            first_open_growth = Some(state.panel.growth);
        }
        let cell = state
            .render_cells()
            .into_iter()
            .find(|cell| cell.name == "brightness")
            .unwrap();
        assert!(cell.panel_open);
        assert!((cell.growth - expected).abs() < 1e-9);
    }
    assert_eq!(now, open_end);
    assert!(open_frames >= 17, "open frames {open_frames}");
    let first = first_open_growth.unwrap();
    assert!(
        first > 0.05 && first < 0.06,
        "opening grows linearly from the start: {first}"
    );
    assert_eq!(state.panel.growth, 1.0);
    assert_eq!(state.next_deadline_ms(now, &config), None);

    state.pointer_leave();
    assert!(state.panel.closing);
    let close_start = now;
    let close_end = close_start + pill_anim as u64;
    let mut close_frames = 0usize;
    let mut first_close_growth = None;
    while state.panel_name().is_some() {
        now = state
            .next_deadline_ms(now, &config)
            .expect("close frame deadline");
        assert!(now <= close_end, "close frame overran at {now}");
        state.advance(now, &config);
        close_frames += 1;
        if state.panel_name().is_some() {
            let t = ((now - close_start) as f64 / pill_anim).clamp(0.0, 1.0);
            let expected = 1.0 - t * t * t;
            assert!(
                (state.panel.growth - expected).abs() < 1e-9,
                "close frame t={now}: growth {} expected {expected}",
                state.panel.growth
            );
            if first_close_growth.is_none() {
                first_close_growth = Some(state.panel.growth);
            }
        } else {
            assert_eq!(state.panel.growth, 0.0);
            assert!(state.closing_panels.is_empty());
        }
    }
    assert_eq!(now, close_end);
    assert!(close_frames >= 17, "close frames {close_frames}");
    assert!(first_close_growth.unwrap() > 0.999);
    let cell = state
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "brightness")
        .unwrap();
    assert!(!cell.panel_open);
    assert_eq!(cell.growth, 0.0);
    assert_eq!(state.next_deadline_ms(now, &config), None);
}

#[test]
fn strip_panel_reopen_from_mid_close_finishes_remaining_open_duration() {
    let config = DockConfig::default();
    let mut state = brightness_power_state(&config);
    let width = 1_440.0;
    let height = 900.0;
    let margin = 8.0;
    let point = disc_centre(&state, &config, "brightness", width, height, margin);
    state.open_panel("brightness");
    state.advance(1_300, &config);
    assert_eq!(state.panel.growth, 1.0);
    state.pointer_leave();
    state.advance(1_450, &config);
    assert!(state.panel.closing);
    assert!((state.panel.growth - 0.875).abs() < 1e-9);

    assert!(state.pointer_move(point, width, height, margin));
    assert_eq!(state.panel_name(), Some("brightness"));
    assert!(!state.panel.closing);
    assert!((state.panel.growth - 0.875).abs() < 1e-9);
    let reopen_start = 1_450.0;
    let reopen_dur = config.timing.pill_anim * (1.0 - 0.875);
    let deadline = state
        .next_deadline_ms(1_450, &config)
        .expect("reopen frame deadline");
    assert!(deadline > 1_450);
    assert!(deadline as f64 <= reopen_start + reopen_dur + 1.0);
    state.advance(deadline, &config);
    let expected = 0.875 + ((deadline as f64 - reopen_start) / reopen_dur) * 0.125;
    assert!(
        (state.panel.growth - expected).abs() < 1e-6,
        "reopen growth {} expected {expected}",
        state.panel.growth
    );
    state.advance(1_500, &config);
    assert_eq!(state.panel.growth, 1.0);
    assert!(!state.panel.is_animating());
}

#[test]
fn strip_panel_switch_animates_old_close_and_new_open_together() {
    let config = DockConfig::default();
    let mut state = brightness_power_state(&config);
    let width = 1_440.0;
    let height = 900.0;
    let margin = 8.0;
    state.open_panel("brightness");
    state.advance(1_300, &config);
    assert_eq!(state.panel.growth, 1.0);
    let power = disc_centre(&state, &config, "power", width, height, margin);
    assert!(state.pointer_press(power, width, height, margin, false));
    assert_eq!(state.panel_name(), Some("power"));
    assert_eq!(state.panel.growth, 0.0);
    assert_eq!(state.panel_growth("brightness"), Some(1.0));
    assert!(state.closing_panels.contains_key("brightness"));

    state.advance(1_450, &config);
    assert!((state.panel.growth - 0.5).abs() < 1e-9);
    assert!((state.panel_growth("brightness").unwrap() - 0.875).abs() < 1e-9);
    let cells = state.render_cells();
    let old = cells.iter().find(|cell| cell.name == "brightness").unwrap();
    assert!(old.panel_open);
    assert!((old.growth - 0.875).abs() < 1e-9);
    let new = cells.iter().find(|cell| cell.name == "power").unwrap();
    assert!(new.panel_open);
    assert!((new.growth - 0.5).abs() < 1e-9);

    state.advance(1_600, &config);
    assert_eq!(state.panel_name(), Some("power"));
    assert_eq!(state.panel.growth, 1.0);
    assert!(state.closing_panels.is_empty());
    let cells = state.render_cells();
    let old = cells.iter().find(|cell| cell.name == "brightness").unwrap();
    assert!(!old.panel_open);
    assert_eq!(old.growth, 0.0);
    let new = cells.iter().find(|cell| cell.name == "power").unwrap();
    assert!(new.panel_open);
    assert_eq!(new.growth, 1.0);
}

#[test]
fn strip_panel_growth_drives_continuous_ring_and_step_option_samples() {
    let config = DockConfig::default();
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let mut state = brightness_power_state(&config);
    state.open_panel("brightness");
    state.advance(1_100, &config);
    let growth = state.panel.growth;
    assert!((growth - 100.0 / 300.0).abs() < 1e-9);
    let cell = state
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "brightness")
        .unwrap();
    assert!(cell.panel_open);
    let live = cell.live.expect("brightness live sample");
    assert!(live.growth > 0.0 && live.growth < 1.0);
    assert!((live.growth - growth).abs() < 1e-9);
    let oh = growth_oh(&config, growth);
    let expected_ring = ring_fill_for(&config, &geometry, oh, live.value);
    assert!((live.ring_fill - expected_ring).abs() < 1e-9);
    assert!(live.ring_fill > 0.0 && live.ring_fill < 1.0);

    let mut steps = brightness_power_state(&config);
    steps.open_panel("power");
    steps.advance(1_100, &config);
    let growth = steps.panel.growth;
    let cell = steps
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "power")
        .unwrap();
    assert!(cell.panel_open);
    let Some(LiveVisual::Step(sample)) = cell.visual else {
        panic!("power panel did not render a step sample");
    };
    assert!((sample.growth - growth).abs() < 1e-9);
    assert!((sample.ring_fill - (1.0 - growth)).abs() < 1e-9);
    assert!(sample.growth > 0.0 && sample.growth < 1.0);
    assert_eq!(sample.glyph_reveal, StepGlyphReveal::Curved);
    assert_eq!(sample.steps.len(), 4);

    let applets: Vec<String> = ["battery", "power"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut battery = StripState::new(&applets);
    battery.set_config(config.clone());
    battery.set_now_ms(1_000);
    battery.set_battery_state(60.0, "Discharging", None);
    battery.open_panel("battery");
    battery.advance(1_100, &config);
    let growth = battery.panel.growth;
    let cell = battery
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "battery")
        .unwrap();
    assert!(cell.panel_open);
    let Some(LiveVisual::Battery(sample)) = cell.visual else {
        panic!("battery panel did not render a battery sample");
    };
    assert!((sample.growth - growth).abs() < 1e-9);
    let oh = growth_oh(&config, growth);
    let expected_ring = ring_fill_for(&config, &geometry, oh, sample.value);
    assert!((sample.ring_fill - expected_ring).abs() < 1e-9);
}

#[test]
fn power_action_keeps_open_option_then_returns_to_default_slot() {
    let config = DockConfig::default();
    let mut state = brightness_power_state(&config);
    let width = 1_440.0;
    let height = 900.0;
    let margin = 8.0;
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let (_, origin_y) = state.strip_origin(width, height, margin);
    let power = disc_centre(&state, &config, "power", width, height, margin);
    assert!(state.pointer_press(power, width, height, margin, false));
    let shutdown_y = origin_y + value_to_icon_centre_local(&config, &geometry, 3.0, 0.0, 3.0);
    let shutdown = Point::new(power.x, shutdown_y);
    assert!(state.pointer_press(shutdown, width, height, margin, false));
    let release = state.pointer_release(shutdown, width, height, margin);
    assert_eq!(release.action, Some(StripAction::Power("shutdown".into())));
    state.advance(1_000 + config.timing.step_snap as u64, &config);
    assert_eq!(state.selected_step("power"), Some(3));

    state.pointer_leave();
    state.advance(
        1_000 + config.timing.step_snap as u64 + config.timing.pill_anim as u64 + 1,
        &config,
    );
    assert_eq!(state.selected_step("power"), Some(0));
    let cell = state
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "power")
        .unwrap();
    let Some(LiveVisual::Step(sample)) = cell.visual else {
        panic!("power panel did not render a step sample");
    };
    assert_eq!(sample.display, 0.0);
}

#[test]
fn strip_pointer_opens_power_and_brightness_panels_and_returns_actions() {
    let config = DockConfig::default();
    let applets: Vec<String> = [
        "battery",
        "performance",
        "media",
        "volume",
        "brightness",
        "power",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let mut state = StripState::new(&applets);
    state.set_config(config.clone());
    state.set_now_ms(1_000);
    state.set_battery_state(60.0, "Discharging", None);
    state.set_sample_ready("performance", true);
    state.set_performance_ram(40.0);
    state.set_brightness_state(70.0);
    state.set_media_state(MediaStripState {
        no_player: false,
        playing: true,
        player: "mpv".into(),
        length_us: 1_000_000,
        ..MediaStripState::default()
    });
    state.set_volume_state(true, 40.0, false, "speaker");
    assert_eq!(
        state.visible_names(),
        vec![
            "battery".to_string(),
            "performance".to_string(),
            "media".to_string(),
            "volume".to_string(),
            "brightness".to_string(),
            "power".to_string(),
        ]
    );
    let width = 1440.0;
    let height = 900.0;
    let margin = 8.0;
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let icon_size = config.layout.icon_size;
    let spacing = config.layout.spacing;
    let (origin_x, origin_y) = state.strip_origin(width, height, margin);
    let visible = state.visible_names();
    let slot_of = |name: &str| {
        let index = visible
            .iter()
            .position(|candidate| candidate == name)
            .unwrap();
        index as f64 * (icon_size + spacing)
    };
    let disc_point = |name: &str| {
        Point::new(
            origin_x + slot_of(name) + icon_size / 2.0,
            origin_y + (config.layout.pill_height - icon_size) + icon_size / 2.0,
        )
    };
    let power = disc_point("power");
    assert_eq!(
        state.hit_applet(power, width, height, margin),
        Some("power".to_string())
    );
    assert!(state.pointer_press(power, width, height, margin, false));
    assert_eq!(state.panel_name(), Some("power"));
    let release = state.pointer_release(power, width, height, margin);
    assert!(release.handled);
    assert!(release.action.is_none());

    let shutdown_y = origin_y + value_to_icon_centre_local(&config, &geometry, 3.0, 0.0, 3.0);
    let shutdown = Point::new(power.x, shutdown_y);
    assert!(state.pointer_press(shutdown, width, height, margin, false));
    let release = state.pointer_release(shutdown, width, height, margin);
    assert_eq!(release.action, Some(StripAction::Power("shutdown".into())));
    state.advance(1_000 + config.timing.step_snap as u64, &config);
    assert_eq!(state.selected_step("power"), Some(3));
    state.pointer_leave();
    state.advance(
        1_000 + config.timing.step_snap as u64 + config.timing.pill_anim as u64 + 1,
        &config,
    );
    assert_eq!(state.selected_step("power"), Some(0));

    let brightness = disc_point("brightness");
    assert!(state.pointer_press(brightness, width, height, margin, false));
    assert_eq!(state.panel_name(), Some("brightness"));
    let release = state.pointer_release(brightness, width, height, margin);
    assert!(release.action.is_none());
    let target_y = origin_y + value_to_icon_centre_local(&config, &geometry, 60.0, 0.0, 100.0);
    let target = Point::new(brightness.x, target_y);
    assert!(state.pointer_press(target, width, height, margin, false));
    let release = state.pointer_release(target, width, height, margin);
    match release.action {
        Some(StripAction::Brightness(value)) => assert!((value - 60.0).abs() <= 1.0),
        other => panic!("expected brightness action, got {other:?}"),
    }
    assert!(
        state
            .render_cells()
            .iter()
            .any(|cell| cell.name == "brightness" && cell.panel_open)
    );
}

fn value_to_icon_centre_local(
    config: &DockConfig,
    geometry: &tinshell_dock::layout::DockGeometry,
    value: f64,
    min: f64,
    max: f64,
) -> f64 {
    tinshell_dock::panels::value_to_icon_centre_y(config, geometry, value, min, max)
}

fn battery_sample(state: &StripState) -> BatterySample {
    state
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "battery")
        .and_then(|cell| match cell.visual {
            Some(LiveVisual::Battery(sample)) => Some(sample),
            _ => None,
        })
        .expect("battery sample")
}

#[test]
fn battery_panel_readout_tracks_threshold_not_battery_capacity() {
    let config = DockConfig::default();
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let applets: Vec<String> = ["battery", "power"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut state = StripState::new(&applets);
    state.set_config(config.clone());
    state.set_now_ms(1_000);
    state.set_battery_state(46.0, "Discharging", None);
    state.set_battery_cap(Some(100.0));
    state.open_panel("battery");
    state.advance(1_300, &config);
    let open = battery_sample(&state);
    assert_eq!(open.value, 100.0);
    assert_eq!(open.text_value, 100.0);
    assert_eq!(open.percentage, 46.0);
    assert_eq!(open.cap, Some(100.0));

    let width = 1_440.0;
    let height = 900.0;
    let margin = 8.0;
    let battery = disc_centre(&state, &config, "battery", width, height, margin);
    let target_y = state.strip_origin(width, height, margin).1
        + value_to_icon_centre_local(&config, &geometry, 35.0, 0.0, 100.0);
    let target = Point::new(battery.x, target_y);
    assert!(state.pointer_press(target, width, height, margin, false));
    let release = state.pointer_release(target, width, height, margin);
    assert_eq!(release.action, Some(StripAction::Battery(35.0)));
    state.advance(1_600, &config);
    let dragged = battery_sample(&state);
    assert_eq!(dragged.value, 35.0);
    assert_eq!(dragged.text_value, 35.0);
}

#[test]
fn battery_threshold_change_glides_while_panel_open() {
    let config = DockConfig::default();
    let applets: Vec<String> = ["battery", "power"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut state = StripState::new(&applets);
    state.set_config(config.clone());
    state.set_now_ms(1_000);
    state.set_battery_state(46.0, "Discharging", None);
    state.set_battery_cap(Some(100.0));
    state.open_panel("battery");
    state.advance(1_300, &config);
    assert_eq!(battery_sample(&state).value, 100.0);

    state.set_battery_cap(Some(50.0));
    assert_eq!(battery_sample(&state).value, 100.0);
    state.advance(1_400, &config);
    let mid = battery_sample(&state).value;
    assert!(mid < 100.0 && mid > 50.0, "gliding value {mid}");
    state.advance(1_500, &config);
    let settled = battery_sample(&state);
    assert_eq!(settled.value, 50.0);
    assert_eq!(settled.text_value, 50.0);
    assert_eq!(settled.cap, Some(50.0));
}

#[test]
fn unverified_battery_threshold_keeps_default_without_cap_band() {
    let config = DockConfig::default();
    let applets: Vec<String> = ["battery", "power"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut state = StripState::new(&applets);
    state.set_config(config.clone());
    state.set_now_ms(1_000);
    state.set_battery_state(46.0, "Discharging", None);
    state.open_panel("battery");
    state.advance(1_300, &config);
    let sample = battery_sample(&state);
    assert_eq!(sample.value, 100.0);
    assert_eq!(sample.text_value, 100.0);
    assert_eq!(sample.percentage, 46.0);
    assert_eq!(sample.cap, None);
}

#[test]
fn closed_power_cell_renders_uptime_step_instead_of_logout_fallback() {
    let config = DockConfig::default();
    let applets: Vec<String> = ["battery", "power"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut state = StripState::new(&applets);
    state.set_config(config.clone());
    state.set_now_ms(1_000);
    state.set_uptime(Some("1h".to_string()));
    let cell = state
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "power")
        .expect("power cell");
    assert!(!cell.panel_open);
    let Some(LiveVisual::Step(sample)) = cell.visual else {
        panic!("closed power cell must render a step sample");
    };
    assert_eq!(sample.key, "power");
    assert_eq!(
        sample.icon,
        StepIcon::Power {
            uptime: Some("1h".to_string()),
        }
    );
    assert_eq!(sample.growth, 0.0);
    assert_eq!(sample.ring_fill, 1.0);
}
