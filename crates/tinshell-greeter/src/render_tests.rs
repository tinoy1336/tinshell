use super::*;
use crate::sessions::{SessionEntry, SessionType};
use crate::theme::GreeterPalette;
use tinshell_dock::DockConfig;

fn settings() -> GreeterSettings {
    GreeterSettings::default()
}

fn sessions() -> Vec<SessionEntry> {
    vec![
        SessionEntry::new(
            "hyprland.desktop",
            "Hyprland",
            vec!["Hyprland".into()],
            "Hyprland",
            SessionType::Wayland,
        ),
        SessionEntry::new(
            "sway.desktop",
            "Sway",
            vec!["sway".into()],
            "sway",
            SessionType::Wayland,
        ),
    ]
}

fn card_state(lock: bool) -> LoginCardState {
    LoginCardState::new(lock, "", "alice", sessions(), Some(0))
}

fn scene<'a>(
    state: &'a LoginCardState,
    settings: &'a GreeterSettings,
    palette: &'a GreeterPalette,
) -> ScreenScene<'a> {
    ScreenScene {
        card: CardScene {
            state,
            settings,
            palette,
            clock_time: "12:00".into(),
            clock_date: "Sat, Aug 8".into(),
            focus: CardFocus::Password,
            hovered: None,
            password_visible: false,
            unlocking: 0.0,
            caret_opacity: 1.0,
        },
        width: 1440.0,
        height: 900.0,
        wallpaper_path: None,
        wallpaper_fit: crate::wallpaper::WallpaperFit::Crop,
        fallback_wallpaper_path: None,
        strip: None,
    }
}

fn raw_pixel(surface: &ImageSurface, x: i32, y: i32) -> [u8; 4] {
    let mut out = [0u8; 4];
    let stride = surface.stride();
    let _ = surface.with_data(|data| {
        let offset = (y * stride + x * 4) as usize;
        let raw = u32::from_ne_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]);
        out = [
            ((raw >> 16) & 0xff) as u8,
            ((raw >> 8) & 0xff) as u8,
            (raw & 0xff) as u8,
            ((raw >> 24) & 0xff) as u8,
        ];
    });
    out
}

fn halo_ring_diff(
    rest: &ImageSurface,
    hover: &ImageSurface,
    rect: Rect,
    lo: f64,
    hi: f64,
) -> (f64, [f64; 3]) {
    let cx = rect.x + rect.width / 2.0;
    let cy = rect.y + rect.height / 2.0;
    let radius = rect.width / 2.0;
    let mut total = 0.0;
    let mut channels = [0.0; 3];
    let mut count = 0usize;
    for y in rect.y.round() as i32..(rect.y + rect.height).round() as i32 {
        for x in rect.x.round() as i32..(rect.x + rect.width).round() as i32 {
            let dx = f64::from(x) + 0.5 - cx;
            let dy = f64::from(y) + 0.5 - cy;
            let distance = (dx * dx + dy * dy).sqrt() / radius;
            if !(lo..hi).contains(&distance) {
                continue;
            }
            let left = raw_pixel(rest, x, y);
            let right = raw_pixel(hover, x, y);
            for (index, channel) in channels.iter_mut().enumerate() {
                let delta = f64::from(right[index]) - f64::from(left[index]);
                *channel += delta;
                total += delta.abs();
            }
            total += (f64::from(right[3]) - f64::from(left[3])).abs();
            count += 1;
        }
    }
    if count == 0 {
        (0.0, [0.0; 3])
    } else {
        let n = count as f64;
        (
            total / n,
            [channels[0] / n, channels[1] / n, channels[2] / n],
        )
    }
}

fn max_channel(surface: &ImageSurface, rect: Rect) -> u8 {
    let mut max = 0u8;
    for y in rect.y.round() as i32..(rect.y + rect.height).round() as i32 {
        for x in rect.x.round() as i32..(rect.x + rect.width).round() as i32 {
            let pixel = raw_pixel(surface, x, y);
            max = max.max(pixel[0]).max(pixel[1]).max(pixel[2]);
        }
    }
    max
}

fn test_env() -> (tinshell_app::AppEnv, tinshell_test_support::ShortTempDir) {
    let dir = tinshell_test_support::ShortTempDir::new("grender");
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
        )
        .with(
            "TINSHELL_APPLETS_SOCKET",
            dir.join("applets.sock").to_string_lossy(),
        );
    let paths = tinshell_paths::Paths::resolve(&map).unwrap();
    (
        tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("greeter", "greeter"),
            paths,
        },
        dir,
    )
}

fn strip_host() -> (crate::strip::StripHost, tinshell_test_support::ShortTempDir) {
    use serde_json::{Value, json};
    use tinshell_applets::domains::Domain;
    use tinshell_ipc::applets::AppletError;

    struct Fixed(
        &'static str,
        &'static [&'static str],
        fn(&str, &[Value]) -> Value,
    );
    impl Domain for Fixed {
        fn name(&self) -> &'static str {
            self.0
        }
        fn members(&self) -> &'static [&'static str] {
            self.1
        }
        fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
            Ok((self.2)(member, args))
        }
    }
    let (env, dir) = test_env();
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
    let mut strip = crate::strip::StripHost::new(
        &env,
        crate::mode::RunMode::Login,
        DockConfig::default(),
        &applets,
        8.0,
        (1440.0, 900.0),
    );
    let backend = &mut strip.engine.backend;
    backend.register_domain(Box::new(Fixed(
        "battery",
        &[
            "batteryState",
            "chargeThresholdStore.reload",
            "chargeThresholdStore.get",
            "chargeThresholdStore.set",
        ],
        |member, _| match member {
            "batteryState" => json!({"percentage": 72, "status": "Discharging", "wattage": 4.5}),
            "chargeThresholdStore.get" => json!(80),
            _ => Value::Null,
        },
    )));
    backend.register_domain(Box::new(Fixed(
        "fs",
        &[
            "readFileAsync",
            "writeFileAsync",
            "readUserFileAsync",
            "writeUserFileAsync",
        ],
        |_, _| Value::Null,
    )));
    backend.register_domain(Box::new(Fixed(
        "brightness",
        &["brightnessState", "setScreenBrightness"],
        |member, _| match member {
            "brightnessState" => json!({"screen": 64}),
            _ => Value::Null,
        },
    )));
    backend.register_domain(Box::new(Fixed(
        "cpu",
        &["cpuUtilization", "ramUtilization", "cpuTemperature"],
        |member, _| match member {
            "cpuUtilization" => json!(28),
            "ramUtilization" => json!(41),
            "cpuTemperature" => json!(58),
            _ => Value::Null,
        },
    )));
    backend.register_domain(Box::new(Fixed(
        "system",
        &["systemTick", "systemUptime", "gpuColour", "gpuTelemetry"],
        |member, _| match member {
            "systemTick" => json!({"gpuStatus": "active"}),
            "systemUptime" => json!(7200),
            "gpuTelemetry" => {
                json!({"status": "active", "usagePct": 35.0, "vramPct": 25.0})
            }
            _ => json!("red"),
        },
    )));
    backend.register_domain(Box::new(Fixed(
        "volume",
        &["volumeState", "sinkReady", "setVolume", "setMuted"],
        |member, _| match member {
            "volumeState" => {
                json!({"available": true, "volume": 55, "muted": false, "kind": "speaker"})
            }
            _ => Value::Null,
        },
    )));
    backend.register_domain(Box::new(Fixed(
        "mpris",
        &["mprisState", "playPause", "next", "previous"],
        |member, _| match member {
            "mprisState" => json!({"event": [{
                "noPlayer": false, "playing": true, "player": "mpv",
                "title": "Track", "artist": "Artist",
                "positionUs": 30_000_000, "lengthUs": 120_000_000, "sampledAtUs": 1
            }]}),
            _ => Value::Null,
        },
    )));
    backend.register_domain(Box::new(Fixed(
        "power",
        &[
            "executePowerAction",
            "isInhibitActive",
            "restoreInhibitState",
        ],
        |_, _| Value::Null,
    )));
    backend.register_domain(Box::new(Fixed(
        "power-profile",
        &[
            "profileStore.path",
            "profileStore.get",
            "profileStore.ready",
            "profileStore.set",
            "profileStore.reload",
            "profileStore.dump",
            "readProfile",
            "writeProfile",
            "onProfileChanged",
        ],
        |member, _| match member {
            "readProfile" => json!("balanced"),
            _ => Value::Null,
        },
    )));
    strip.engine.set_config(DockConfig::default(), 0);
    strip.tick(1_000);
    (strip, dir)
}

#[test]
fn card_layout_centres_fields_and_reserves_two_status_lines() {
    let state = card_state(false);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let scene = scene(&state, &settings, &palette);
    let layout = layout_for_screen(&scene.card, 1440.0, 900.0);
    assert_eq!(layout.card.width, 440.0);
    assert_eq!(layout.card.x, 500.0);
    let user = layout.user_field.unwrap();
    assert_eq!(user.width, 320.0);
    assert_eq!(layout.password_field.width, 320.0);
    assert_eq!(user.x, layout.password_field.x);
    assert!(user.y < layout.password_field.y);
    assert!(layout.status.height > STATUS_SIZE);
    assert_eq!(layout.session_buttons.len(), 2);
    let first = layout.session_buttons[0];
    let second = layout.session_buttons[1];
    assert!(first.x + first.width <= second.x);
    assert!(
        layout.submit.x + layout.submit.width
            <= layout.password_field.x + layout.password_field.width
    );
    let map = hit_map(&layout, &state);
    let user_point = widget_centre(&layout, WidgetId(ID_USER)).unwrap();
    assert_eq!(map.hit(user_point), Some(WidgetId(ID_USER)));
}

#[test]
fn login_render_is_deterministic_and_dimensions_follow_target() {
    let state = card_state(false);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let scene = scene(&state, &settings, &palette);
    let first = render_screen_png(&scene, 1.0).unwrap();
    let second = render_screen_png(&scene, 1.0).unwrap();
    assert_eq!(first, second);
    let (_, (width, height)) = differing_pixels(&first, &second).expect("rendered PNG decodes");
    assert_eq!((width, height), (1440, 900));
    let preview = render_screen_png(&scene, 0.5).unwrap();
    let decoded = tinshell_ui::image::decode_still(&preview).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (720, 450));
}

#[test]
fn error_state_draws_red_mask_and_typing_clears_it() {
    let mut state = card_state(false);
    state.password.set_text("secret");
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let clean_scene = scene(&state, &settings, &palette);
    let clean = render_screen_png(&clean_scene, 1.0).unwrap();
    state.auth_failed("Wrong username or password. Try again.", None);
    let error_scene = scene(&state, &settings, &palette);
    let error = render_screen_png(&error_scene, 1.0).unwrap();
    assert_ne!(clean, error);
    let red_pixels = count_pixels(&error, |r, g, b, a| {
        a > 200 && r > 150 && g < 120 && b < 120
    })
    .unwrap();
    assert!(red_pixels > 0);
    let clean_red = count_pixels(&clean, |r, g, b, a| {
        a > 200 && r > 150 && g < 120 && b < 120
    })
    .unwrap();
    assert_eq!(clean_red, 0);
}

#[test]
fn session_row_picker_changes_with_selection_and_empty_state() {
    let mut state = card_state(false);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let selected_first = render_screen_png(&scene(&state, &settings, &palette), 1.0).unwrap();
    state.selected_session = Some(1);
    let selected_second = render_screen_png(&scene(&state, &settings, &palette), 1.0).unwrap();
    assert_ne!(selected_first, selected_second);
    let mut empty = LoginCardState::new(false, "", "", Vec::new(), None);
    let layout = layout_for_screen(&scene(&empty, &settings, &palette).card, 1440.0, 900.0);
    assert!(layout.sessions_empty.is_some());
    assert!(layout.session_buttons.is_empty());
    empty.set_status("No session selected", StatusKind::Error);
    let empty_render = render_screen_png(&scene(&empty, &settings, &palette), 1.0).unwrap();
    assert!(
        count_pixels(&empty_render, |r, g, b, a| {
            a > 200 && r > 150 && g < 120 && b < 120
        })
        .unwrap()
            > 0
    );
}

#[test]
fn lock_screen_draws_opaque_backdrop_and_hides_user_input() {
    let state = card_state(true);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let lock_scene = scene(&state, &settings, &palette);
    let lock_png = render_screen_png(&lock_scene, 1.0).unwrap();
    let layout = layout_for_screen(&lock_scene.card, 1440.0, 900.0);
    assert!(layout.user_field.is_some());
    assert!(layout.session_buttons.is_empty());
    let corner = count_pixels(&lock_png, |r, g, b, a| a == 255 && (r, g, b) != (0, 0, 0)).unwrap();
    assert!(corner > 1440 * 900 / 2);
    let login_state = card_state(false);
    let login_scene = scene(&login_state, &settings, &palette);
    let login_png = render_screen_png(&login_scene, 1.0).unwrap();
    let login_opaque = count_pixels(&login_png, |_, _, _, a| a == 255).unwrap();
    assert!(login_opaque > 1440 * 900 / 2);
}

#[test]
fn lock_wallpaper_paints_cover_and_dims_it_when_readable() {
    let state = card_state(true);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let base = render_screen_png(&scene(&state, &settings, &palette), 1.0).unwrap();
    let path = std::env::temp_dir().join(format!(
        "tinshell-greeter-wallpaper-render-{}.png",
        std::process::id()
    ));
    let fixture = HeadlessSurface::render_png(RenderTarget::new(16.0, 9.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 16.0, 9.0),
            Paint::new(0.2, 0.5, 0.8, 1.0),
        );
    })
    .unwrap();
    std::fs::write(&path, fixture).unwrap();
    let mut with_wallpaper = scene(&state, &settings, &palette);
    with_wallpaper.wallpaper_path = Some(&path);
    let walled = render_screen_png(&with_wallpaper, 1.0).unwrap();
    assert_ne!(base, walled);
    let blue = count_pixels(&walled, |r, g, b, a| a == 255 && b > r && b > g).unwrap();
    assert!(blue > 1440 * 900 / 2);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn preview_window_size_scales_the_same_card() {
    let state = card_state(false);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let mut preview = scene(&state, &settings, &palette);
    preview.width = 620.0;
    preview.height = 420.0;
    let png = render_screen_png(&preview, 1.0).unwrap();
    let (_, (width, height)) = differing_pixels(&png, &png).unwrap();
    assert_eq!((width, height), (620, 420));
}

#[test]
fn strip_renders_deterministic_cells_and_values_change_pixels() {
    let (mut strip, _dir) = strip_host();
    let default_png = render_strip_png(&strip.engine, 2.0).unwrap();
    let again = render_strip_png(&strip.engine, 2.0).unwrap();
    assert_eq!(default_png, again);
    let (_, (width, height)) = differing_pixels(&default_png, &again).unwrap();
    assert_eq!(height, 280);
    assert!(width > 0);
    // A panel open changes the shared scene pixels while keeping layout.
    let config = DockConfig::default();
    let (ox, oy) = strip.engine.origin();
    let icon = config.layout.icon_size;
    let entry = strip.engine.row.entry("brightness").unwrap().clone();
    let slot = entry.slot - strip.engine.router.band_start;
    let px = ox + slot + icon / 2.0;
    let py = oy + config.layout.pill_height - icon + icon / 2.0;
    assert!(strip.pointer_press(px, py, false, 1_000));
    for _ in 0..25 {
        strip.tick(strip.now_ms() + 16);
    }
    let open_png = render_strip_png(&strip.engine, 2.0).unwrap();
    assert_ne!(default_png, open_png);
    // Hiding volume shrinks the shared row and changes the render.
    strip.engine.row.set_applet_hidden("volume", true);
    strip.engine.sync_visibility();
    strip.engine.refresh_live_samples(strip.now_ms());
    let hidden_png = render_strip_png(&strip.engine, 2.0).unwrap();
    assert_ne!(open_png, hidden_png);
    let (_, (hidden_width, _)) = differing_pixels(&hidden_png, &hidden_png).unwrap();
    assert!(hidden_width <= width);
}

#[test]
fn greeter_strip_crossfades_backend_volume_and_brightness_readouts_at_1x_and_2x() {
    for scale in [1.0, 2.0] {
        let (mut strip, _dir) = strip_host();
        let baseline = render_strip_png(&strip.engine, scale).unwrap();
        let volume_update = tinshell_applets::BackendUpdate::new(
            "volume",
            "volumeState",
            serde_json::json!({"available": true, "volume": 25, "muted": false, "kind": "speaker"}),
        );
        assert!(strip.engine.apply_backend_update(&volume_update, 2_000));
        strip.engine.refresh_live_samples(2_000);
        strip.tick(2_090);
        let sample = strip
            .engine
            .samples
            .get("volume")
            .unwrap()
            .live
            .as_ref()
            .unwrap();
        assert!(sample.readout_face_alpha > 0.0 && sample.readout_face_alpha < 1.0);
        let mid = render_strip_png(&strip.engine, scale).unwrap();
        assert_ne!(mid, baseline, "greeter volume mid crossfade at {scale}x");
        strip.tick(2_180);
        let sample = strip
            .engine
            .samples
            .get("volume")
            .unwrap()
            .live
            .as_ref()
            .unwrap();
        assert_eq!(sample.readout_face_alpha, 1.0);
        assert_eq!(sample.glyph_face_alpha, 0.0);
        let readout = render_strip_png(&strip.engine, scale).unwrap();
        assert_ne!(readout, baseline, "greeter volume readout at {scale}x");
        assert_ne!(
            readout, mid,
            "greeter volume readout differs from mid at {scale}x"
        );
        strip.tick(4_000);
        strip.tick(4_180);
        let sample = strip
            .engine
            .samples
            .get("volume")
            .unwrap()
            .live
            .as_ref()
            .unwrap();
        assert_eq!(sample.glyph_face_alpha, 1.0);
        assert_eq!(sample.readout_face_alpha, 0.0);
        assert!(
            strip
                .engine
                .live
                .applet("volume")
                .unwrap()
                .readout_until_ms
                .is_none()
        );
        let returned = render_strip_png(&strip.engine, scale).unwrap();
        assert_ne!(
            returned, readout,
            "greeter volume glyph returns at {scale}x"
        );

        let brightness_update = tinshell_applets::BackendUpdate::new(
            "brightness",
            "brightnessState",
            serde_json::json!({"screen": 30}),
        );
        assert!(strip.engine.apply_backend_update(&brightness_update, 5_000));
        strip.engine.refresh_live_samples(5_000);
        let before_brightness = render_strip_png(&strip.engine, scale).unwrap();
        strip.tick(5_090);
        let sample = strip
            .engine
            .samples
            .get("brightness")
            .unwrap()
            .live
            .as_ref()
            .unwrap();
        assert!(
            sample.readout_face_alpha > 0.0 && sample.readout_face_alpha < 1.0,
            "greeter brightness mid crossfade at {scale}x"
        );
        let mid = render_strip_png(&strip.engine, scale).unwrap();
        assert_ne!(
            mid, before_brightness,
            "greeter brightness pixels change at {scale}x"
        );
        strip.tick(5_180);
        let sample = strip
            .engine
            .samples
            .get("brightness")
            .unwrap()
            .live
            .as_ref()
            .unwrap();
        assert_eq!(sample.readout_face_alpha, 1.0);
        let readout = render_strip_png(&strip.engine, scale).unwrap();
        assert_ne!(readout, mid, "greeter brightness readout at {scale}x");
        strip.tick(7_000);
        strip.tick(7_180);
        let sample = strip
            .engine
            .samples
            .get("brightness")
            .unwrap()
            .live
            .as_ref()
            .unwrap();
        assert_eq!(sample.glyph_face_alpha, 1.0);
        assert_eq!(sample.readout_face_alpha, 0.0);
        assert!(
            strip
                .engine
                .live
                .applet("brightness")
                .unwrap()
                .readout_until_ms
                .is_none()
        );
        let returned = render_strip_png(&strip.engine, scale).unwrap();
        assert_ne!(
            returned, readout,
            "greeter brightness glyph returns at {scale}x"
        );
    }
}

#[test]
fn shared_engine_media_ring_sweeps_on_skip_and_scrubs_and_settles_in_greeter() {
    use serde_json::json;
    use tinshell_applets::BackendUpdate;
    use tinshell_dock::render::LiveVisual;

    let media_progress = |strip: &crate::strip::StripHost| -> f64 {
        let sample = strip
            .engine
            .samples
            .get("media")
            .and_then(|sample| sample.visual.as_ref())
            .expect("media sample");
        match sample {
            LiveVisual::Step(sample) => match &sample.icon {
                tinshell_dock::live::StepIcon::Media { progress, .. } => *progress,
                _ => panic!("expected media step icon"),
            },
            _ => panic!("expected media step visual"),
        }
    };
    let update = |position_us: i64, playing: bool| {
        BackendUpdate::new(
            "mpris",
            "mprisState",
            json!({"event": [{
                "playing": playing,
                "noPlayer": false,
                "player": "mpv",
                "title": "Track",
                "artist": "Artist",
                "positionUs": position_us,
                "lengthUs": 120_000_000,
                "sampledAtUs": 1
            }]}),
        )
    };

    let (mut strip, _dir) = strip_host();
    strip.tick(1_000);
    assert!((media_progress(&strip) - 0.25).abs() < 1e-9);
    let before = render_strip_png(&strip.engine, 1.0).unwrap();

    // Forward skip: ring sweeps from 25% to 75% on frame deadlines.
    assert!(
        strip
            .engine
            .apply_backend_update(&update(90_000_000, true), 1_000)
    );
    assert!((media_progress(&strip) - 0.25).abs() < 1e-9);
    let motion = strip
        .engine
        .models
        .media
        .seek_motion
        .expect("forward skip motion");
    assert_eq!(
        motion.direction,
        tinshell_dock::applet_live::MediaSeekDirection::Forward
    );
    assert!(strip.engine.next_deadline_ms().is_some());
    strip.tick(1_120);
    let forward_mid = media_progress(&strip);
    assert!(forward_mid > 0.25 && forward_mid < 0.75);
    let mid = render_strip_png(&strip.engine, 1.0).unwrap();
    assert_ne!(mid, before, "greeter strip repaints seek sweep frames");
    strip.tick(1_240);
    assert!(strip.engine.models.media.seek_motion.is_none());
    assert!(
        strip
            .engine
            .models
            .media
            .seek_deadline_ms(1_240.0, strip.engine.config.timing.framerate)
            .is_none()
    );
    assert!((media_progress(&strip) - 0.75).abs() < 1e-9);

    // Backward skip: ring sweeps down from 75% to 25%.
    assert!(
        strip
            .engine
            .apply_backend_update(&update(30_000_000, true), 1_240)
    );
    let motion = strip
        .engine
        .models
        .media
        .seek_motion
        .expect("backward skip motion");
    assert_eq!(
        motion.direction,
        tinshell_dock::applet_live::MediaSeekDirection::Backward
    );
    strip.tick(1_360);
    let backward_mid = media_progress(&strip);
    assert!(backward_mid > 0.25 && backward_mid < 0.75);
    strip.tick(1_480);
    assert!(strip.engine.models.media.seek_motion.is_none());
    assert!((media_progress(&strip) - 0.25).abs() < 1e-9);

    // A scrub retargets the running sweep from its animated value and direction.
    assert!(
        strip
            .engine
            .apply_backend_update(&update(100_000_000, true), 1_480)
    );
    strip.tick(1_600);
    let sweep_value = media_progress(&strip);
    assert!(sweep_value > 0.25 && sweep_value < 0.833);
    assert!(
        strip
            .engine
            .apply_backend_update(&update(40_000_000, true), 1_600)
    );
    let scrub = strip.engine.models.media.seek_motion.expect("scrub motion");
    assert_eq!(
        scrub.direction,
        tinshell_dock::applet_live::MediaSeekDirection::Backward
    );
    assert!((scrub.from - sweep_value).abs() < 1e-9);
    assert!(scrub.to < scrub.from);
    strip.tick(1_720);
    let scrub_mid = media_progress(&strip);
    assert!(scrub_mid > 0.33 && scrub_mid < scrub.from);
    strip.tick(1_840);
    assert!(strip.engine.models.media.seek_motion.is_none());

    // Pausing clears the steady progress cadence and leaves no animation deadline.
    assert!(
        strip
            .engine
            .apply_backend_update(&update(40_000_000, false), 1_840)
    );
    strip.tick(1_840);
    assert!(strip.engine.models.media.seek_motion.is_none());
    assert!(strip.engine.models.media.progress_next_ms.is_none());
    assert!(
        strip
            .engine
            .models
            .media
            .seek_deadline_ms(1_840.0, strip.engine.config.timing.framerate)
            .is_none()
    );
}

#[test]
fn greeter_strip_uses_the_shared_dock_scene_painter() {
    let (mut strip, _dir) = strip_host();
    strip.tick(1_150);
    let clock = ClockState::resting(DialTime::fixed(0, 0, 0));
    let scene = strip.engine.dock_scene(&clock);
    let direct = HeadlessSurface::render_png(
        RenderTarget::new(scene.width, scene.height, 2.0),
        |canvas| draw_scene(canvas, &scene),
    )
    .unwrap();
    let rendered = render_strip_png(&strip.engine, 2.0).unwrap();
    assert_eq!(direct, rendered);
}

#[test]
fn greeter_strip_performance_inner_rings_match_outer_thickness() {
    let (mut strip, _dir) = strip_host();
    strip.tick(1_150);
    strip.tick(1_600);
    for step in 1..=180u64 {
        strip.tick(1_600 + step * 16);
    }
    let png = render_strip_png(&strip.engine, 2.0).unwrap();
    let image = tinshell_ui::image::decode_still(&png).unwrap();
    let clock = ClockState::resting(DialTime::fixed(0, 0, 0));
    let scene = strip.engine.dock_scene(&clock);
    let config = scene.config;
    let size = config.layout.icon_size;
    let thickness = config.appearance.ring_thickness;
    let radius = (size - thickness) / 2.0;
    let entry = scene
        .entries
        .iter()
        .find(|entry| entry.name == "performance" && !entry.hidden)
        .expect("performance entry");
    let centre_x = entry.slot.round() + size / 2.0;
    let centre_y = (config.layout.pill_height - size).round() + size / 2.0;
    let inner_inner_edge = radius - 1.5 * thickness;
    let inner_band = (inner_inner_edge + 0.05)..=(inner_inner_edge + 0.5);
    let outer_band = (radius - thickness / 2.0)..=(radius + thickness / 2.0);
    let mut inner = 0usize;
    let mut outer = 0usize;
    for y in 0..image.height() {
        for x in 0..image.width() {
            let lx = (x as f64 + 0.5) / 2.0;
            let ly = (y as f64 + 0.5) / 2.0;
            let distance = ((lx - centre_x).powi(2) + (ly - centre_y).powi(2)).sqrt();
            let pixel = raw_pixel(&image, x, y);
            let high = pixel[0].max(pixel[1]).max(pixel[2]);
            let low = pixel[0].min(pixel[1]).min(pixel[2]);
            if pixel[3] > 20 && high - low > 25 {
                if inner_band.contains(&distance) {
                    inner += 1;
                }
                if outer_band.contains(&distance) {
                    outer += 1;
                }
            }
        }
    }
    assert!(outer > 40, "outer CPU/RAM rings missing: {outer}px");
    assert!(
        inner > 10,
        "inner ring must match outer thickness and reach its inner edge: {inner}px"
    );
}

#[test]
fn shared_engine_exposes_dock_parity_samples_for_greeter_applets() {
    use tinshell_dock::render::LiveVisual;
    let (mut strip, _dir) = strip_host();
    strip.tick(1_150);
    let battery = strip
        .engine
        .samples
        .get("battery")
        .and_then(|sample| sample.visual.as_ref())
        .expect("battery sample");
    match battery {
        LiveVisual::Battery(sample) => {
            assert_eq!(sample.percentage, 72.0);
            assert_eq!(sample.cap, Some(80.0));
            assert!(sample.wattage.is_some());
        }
        _ => panic!("expected battery visual"),
    }
    let performance = strip
        .engine
        .samples
        .get("performance")
        .and_then(|sample| sample.visual.as_ref())
        .expect("performance sample");
    match performance {
        LiveVisual::Step(sample) => {
            assert_eq!(
                sample.icon,
                tinshell_dock::live::StepIcon::Performance {
                    cpu: 28.0,
                    ram: 41.0,
                    gpu_usage: None,
                    vram_usage: None,
                    gpu_spinner: Some(tinshell_applets::ring_spinner::ChaseSpinnerFrame {
                        value: 50.0,
                        base_angle: tinshell_applets::ring_spinner::CHASE_BASE_ANGLE,
                        phase: tinshell_applets::ring_spinner::ChasePhase::Filling,
                    }),
                    temp: Some(58.0),
                    gpu_colour: "red".to_string(),
                }
            );
            assert_eq!(
                sample.glyph_reveal,
                tinshell_dock::render::StepGlyphReveal::Curved
            );
        }
        _ => panic!("expected performance step visual"),
    }
    strip.tick(1_600);
    let resolved = strip
        .engine
        .samples
        .get("performance")
        .and_then(|sample| sample.visual.as_ref())
        .expect("resolved performance sample");
    match resolved {
        LiveVisual::Step(sample) => match &sample.icon {
            tinshell_dock::live::StepIcon::Performance {
                gpu_usage,
                vram_usage,
                gpu_spinner,
                ..
            } => {
                assert!(gpu_spinner.is_none(), "spinner hides once the cycle ends");
                assert_eq!(*gpu_usage, Some(0.0), "dGPU ring grows from zero");
                assert_eq!(*vram_usage, Some(0.0), "VRAM ring grows from zero");
            }
            _ => panic!("expected performance step visual"),
        },
        _ => panic!("expected performance step visual"),
    }
    strip.tick(1_800);
    match strip
        .engine
        .samples
        .get("performance")
        .and_then(|sample| sample.visual.as_ref())
        .expect("growing performance sample")
    {
        LiveVisual::Step(sample) => match &sample.icon {
            tinshell_dock::live::StepIcon::Performance {
                gpu_usage,
                vram_usage,
                ..
            } => {
                assert!(gpu_usage.is_some_and(|value| value > 0.0));
                assert!(vram_usage.is_some_and(|value| value > 0.0));
            }
            _ => panic!("expected performance step visual"),
        },
        _ => panic!("expected performance step visual"),
    }
    let media = strip
        .engine
        .samples
        .get("media")
        .and_then(|sample| sample.visual.as_ref())
        .expect("media sample");
    assert!(matches!(media, LiveVisual::Step(sample) if sample.skip_step0));
    let volume = strip.engine.samples.get("volume").expect("volume sample");
    assert_eq!(volume.percent, Some(55.0));
}

#[test]
fn unlocking_progress_dims_the_card_and_preview_lock_is_opaque() {
    let state = card_state(true);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let mut preview = scene(&state, &settings, &palette);
    preview.width = 620.0;
    preview.height = 420.0;
    let png = render_screen_png(&preview, 1.0).unwrap();
    let opaque = count_pixels(&png, |_, _, _, a| a == 255).unwrap();
    assert!(opaque > 620 * 420 / 2);
    let clean = render_screen_png(&preview, 1.0).unwrap();
    preview.card.unlocking = 0.5;
    let fading = render_screen_png(&preview, 1.0).unwrap();
    assert_ne!(clean, fading);
}

#[test]
fn hovered_eye_halo_falls_off_radially_and_glyph_turns_white() {
    let state = card_state(false);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let rest = render_screen_surface(&scene(&state, &settings, &palette), 1.0).unwrap();
    let mut hover_scene = scene(&state, &settings, &palette);
    hover_scene.card.hovered = Some(WidgetId(ID_EYE));
    let hover = render_screen_surface(&hover_scene, 1.0).unwrap();
    let layout = layout_for_screen(&hover_scene.card, 1440.0, 900.0);
    let eye = layout.eye;
    let (inner_magnitude, inner_channels) = halo_ring_diff(&rest, &hover, eye, 0.7, 0.85);
    let edge = halo_ring_diff(&rest, &hover, eye, 0.93, 1.0);
    assert!(
        inner_magnitude > 0.5,
        "inner halo should be visible: {inner_magnitude}"
    );
    let inner_spread = inner_channels
        .iter()
        .cloned()
        .fold(f64::NEG_INFINITY, f64::max)
        - inner_channels.iter().cloned().fold(f64::INFINITY, f64::min);
    assert!(
        inner_spread < 2.0 && inner_channels[0] > 0.0,
        "eye halo should be white, channel deltas {inner_channels:?}"
    );
    assert!(
        inner_magnitude > edge.0 * 2.5,
        "halo should fade toward the edge: inner={inner_magnitude} edge={edge:?}"
    );
    assert!(max_channel(&rest, eye) < 200);
    assert!(
        max_channel(&hover, eye) >= 245,
        "hovered eye glyph should render white"
    );
}

#[test]
fn hovered_submit_halo_uses_off_white_field_accent() {
    let state = card_state(false);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let rest = render_screen_surface(&scene(&state, &settings, &palette), 1.0).unwrap();
    let mut hover_scene = scene(&state, &settings, &palette);
    hover_scene.card.hovered = Some(WidgetId(ID_SUBMIT));
    let hover = render_screen_surface(&hover_scene, 1.0).unwrap();
    let layout = layout_for_screen(&hover_scene.card, 1440.0, 900.0);
    let (magnitude, channels) = halo_ring_diff(&rest, &hover, layout.submit, 0.65, 0.95);
    assert!(
        magnitude > 0.2,
        "submit halo should be visible: {magnitude}"
    );
    let spread = channels.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
        - channels.iter().cloned().fold(f64::INFINITY, f64::min);
    assert!(
        spread < 2.0,
        "submit glow should be off-white, channel deltas {channels:?}"
    );
    assert!(channels[0] > 0.0 && channels[1] > 0.0 && channels[2] > 0.0);
}

#[test]
fn full_login_with_strip_paints_bottom_centre_icons() {
    let state = card_state(false);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let (strip, _dir) = strip_host();
    let mut login = scene(&state, &settings, &palette);
    login.strip = Some(StripRenderScene {
        engine: &strip.engine,
    });
    let png = render_screen_png(&login, 1.0).unwrap();
    let (_, (width, height)) = differing_pixels(&png, &png).unwrap();
    assert_eq!((width, height), (1440, 900));
    let bottom = count_pixels(&png, |_, _, _, a| a > 0).unwrap();
    assert!(bottom > 1000);
    let without_png = render_screen_png(&scene(&state, &settings, &palette), 1.0).unwrap();
    assert_ne!(png, without_png);
}

fn render_login_focus(state: &LoginCardState, focus: CardFocus) -> ImageSurface {
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let scene = ScreenScene {
        card: CardScene {
            state,
            settings: &settings,
            palette: &palette,
            clock_time: "12:00".into(),
            clock_date: "Sat, Aug 8".into(),
            focus,
            hovered: None,
            password_visible: false,
            unlocking: 0.0,
            caret_opacity: 1.0,
        },
        width: 1440.0,
        height: 900.0,
        wallpaper_path: None,
        wallpaper_fit: crate::wallpaper::WallpaperFit::Crop,
        fallback_wallpaper_path: None,
        strip: None,
    };
    render_screen_surface(&scene, 1.0).unwrap()
}

fn differing_columns(left: &ImageSurface, right: &ImageSurface, rect: Rect) -> Vec<i32> {
    let mut columns = Vec::new();
    for y in rect.y.ceil() as i32..rect.bottom().floor() as i32 {
        for x in rect.x.ceil() as i32..rect.right().floor() as i32 {
            if raw_pixel(left, x, y) != raw_pixel(right, x, y) {
                columns.push(x);
            }
        }
    }
    columns
}

#[test]
fn focused_fields_paint_visible_caret_selection_and_hide_unfocused() {
    let mut state = card_state(false);
    state.user.set_text("alice");
    state.user.set_cursor(0);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let focused_scene = scene(&state, &settings, &palette);
    let layout = layout_for_screen(&focused_scene.card, 1440.0, 900.0);
    let fields = [
        (
            layout.user_field.unwrap(),
            CardFocus::User,
            CardFocus::Password,
        ),
        (layout.password_field, CardFocus::Password, CardFocus::User),
    ];
    for (field, focus, other) in fields {
        let focused = render_login_focus(&state, focus);
        let unfocused = render_login_focus(&state, other);
        let inner = entry_inner_rect(field);
        let columns = differing_columns(&focused, &unfocused, inner);
        assert!(!columns.is_empty(), "focused {focus:?} field paints caret");
        let min = *columns.iter().min().unwrap();
        assert!(
            (min as f64 - inner.x).abs() <= 3.0,
            "empty/start caret at {min}, field starts {}",
            inner.x
        );
    }
    state.password.set_text("secret");
    state.password.set_cursor(3);
    let focused = render_login_focus(&state, CardFocus::Password);
    let unfocused = render_login_focus(&state, CardFocus::User);
    let inner = entry_inner_rect(layout.password_field);
    let expected = field_caret_x(&state.password, layout.password_field, 3);
    let columns = differing_columns(&focused, &unfocused, inner);
    assert!(!columns.is_empty());
    let min = *columns.iter().min().unwrap() as f64;
    assert!(
        (min - expected).abs() <= 3.0,
        "masked caret at {min}, expected {expected}"
    );
    state.password.set_selection(0, 3);
    let selected = render_login_focus(&state, CardFocus::Password);
    let columns = differing_columns(&selected, &focused, inner);
    assert!(!columns.is_empty(), "selection highlight paints");
}

fn rect_center(rect: Rect) -> Point {
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

#[test]
fn greeter_fields_report_text_cursor_and_controls_default() {
    let settings = settings();
    let state = card_state(false);
    let palette = GreeterPalette::mirrored_defaults();
    let render_scene = scene(&state, &settings, &palette);
    let layout = layout_for_screen(&render_scene.card, 1440.0, 900.0);
    let hits = hit_map(&layout, &state);
    assert_eq!(
        hits.cursor_at(rect_center(layout.user_field.unwrap())),
        tinshell_ui::CursorRole::Text
    );
    assert_eq!(
        hits.cursor_at(rect_center(layout.password_field)),
        tinshell_ui::CursorRole::Text
    );
    assert_eq!(
        hits.cursor_at(rect_center(layout.eye)),
        tinshell_ui::CursorRole::Default
    );
    assert_eq!(
        hits.cursor_at(rect_center(layout.submit)),
        tinshell_ui::CursorRole::Default
    );
    assert_eq!(
        hits.cursor_at(Point::new(2.0, 2.0)),
        tinshell_ui::CursorRole::Default
    );
    let lock = card_state(true);
    let lock_layout = layout_for_screen(&scene(&lock, &settings, &palette).card, 1440.0, 900.0);
    let lock_hits = hit_map(&lock_layout, &lock);
    assert_eq!(
        lock_hits.cursor_at(rect_center(lock_layout.password_field)),
        tinshell_ui::CursorRole::Text
    );
    assert_eq!(
        lock_hits.cursor_at(rect_center(lock_layout.submit)),
        tinshell_ui::CursorRole::Default
    );
}

#[test]
fn focused_caret_opacity_changes_pixels_when_pulse_is_off() {
    let mut state = card_state(false);
    state.user.set_text("alice");
    state.focus = CardFocus::User;
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let mut on = scene(&state, &settings, &palette);
    on.card.focus = CardFocus::User;
    on.card.caret_opacity = 1.0;
    let on_png = render_screen_png(&on, 1.0).unwrap();
    on.card.caret_opacity = 0.0;
    let off_png = render_screen_png(&on, 1.0).unwrap();
    assert_ne!(on_png, off_png);
}

fn wallpaper_fixture(name: &str, colour: (f64, f64, f64)) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-greeter-render-wallpaper-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("wallpaper.png");
    let png = HeadlessSurface::render_png(RenderTarget::new(32.0, 18.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 32.0, 18.0),
            Paint::new(colour.0, colour.1, colour.2, 1.0),
        );
    })
    .unwrap();
    std::fs::write(&path, png).unwrap();
    path
}

#[test]
fn corrupt_user_wallpaper_falls_back_to_default_wallpaper() {
    let state = card_state(false);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let default = wallpaper_fixture("default", (0.2, 0.4, 0.6));
    let corrupt_dir = std::env::temp_dir().join(format!(
        "tinshell-greeter-render-wallpaper-{}-corrupt",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&corrupt_dir);
    std::fs::create_dir_all(&corrupt_dir).unwrap();
    let corrupt = corrupt_dir.join("bad.png");
    std::fs::write(&corrupt, b"not an image").unwrap();

    let mut primary_scene = scene(&state, &settings, &palette);
    primary_scene.width = 320.0;
    primary_scene.height = 180.0;
    primary_scene.wallpaper_path = Some(&corrupt);
    primary_scene.fallback_wallpaper_path = Some(&default);
    let with_fallback = render_screen_surface(&primary_scene, 1.0).unwrap();

    let mut default_scene = scene(&state, &settings, &palette);
    default_scene.width = 320.0;
    default_scene.height = 180.0;
    default_scene.wallpaper_path = Some(&default);
    default_scene.fallback_wallpaper_path = Some(&default);
    let expected = render_screen_surface(&default_scene, 1.0).unwrap();

    let width = with_fallback.width();
    let height = with_fallback.height();
    for y in (0..height).step_by(7) {
        for x in (0..width).step_by(7) {
            assert_eq!(raw_pixel(&with_fallback, x, y), raw_pixel(&expected, x, y));
        }
    }
    let _ = std::fs::remove_dir_all(default.parent().unwrap());
    let _ = std::fs::remove_dir_all(corrupt_dir);
}

#[test]
fn cached_screen_background_keeps_wallpaper_frame_pixels_identical() {
    let state = card_state(true);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let default = wallpaper_fixture("cached", (0.8, 0.3, 0.1));
    let mut first = scene(&state, &settings, &palette);
    first.width = 320.0;
    first.height = 180.0;
    first.wallpaper_path = Some(&default);
    first.fallback_wallpaper_path = Some(&default);
    let a = render_screen_png(&first, 2.0).unwrap();
    let b = render_screen_png(&first, 2.0).unwrap();
    assert_eq!(a, b);
    let _ = std::fs::remove_dir_all(default.parent().unwrap());
}

#[test]
fn bench_tmp_render_lock_frame() {
    let path = std::path::PathBuf::from("/tmp/tinshell-verify-luz/big.png");
    if !path.is_file() {
        return;
    }
    let state = card_state(true);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let mut scene = scene(&state, &settings, &palette);
    scene.wallpaper_path = Some(&path);
    scene.fallback_wallpaper_path = Some(&path);
    let start = std::time::Instant::now();
    let _first = render_screen_surface(&scene, 2.0).unwrap();
    let first = start.elapsed();
    let start = std::time::Instant::now();
    for _ in 0..10 {
        let _frame = render_screen_surface(&scene, 2.0).unwrap();
    }
    let frames = start.elapsed();
    eprintln!("BENCH first={first:?} avg_frame={:?}", frames / 10);
}
