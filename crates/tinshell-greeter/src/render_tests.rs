use super::*;
use crate::sessions::{SessionEntry, SessionType};
use crate::theme::GreeterPalette;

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
        },
        width: 1440.0,
        height: 900.0,
        lock_background: state.lock_mode,
        wallpaper_path: None,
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

fn strip_scene() -> StripRenderScene {
    let config = DockConfig::default();
    let cells = [
        "battery",
        "performance",
        "media",
        "volume",
        "brightness",
        "power",
    ]
    .into_iter()
    .map(|name| StripRenderCell {
        name: name.to_string(),
        sample: StripIconSample::default(),
        visible: true,
        visual: None,
        live: None,
        appear: 1.0,
        panel_open: false,
        growth: 0.0,
    })
    .collect();
    StripRenderScene {
        config,
        cells,
        margin_bottom: 8.0,
    }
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
    let login_transparent = count_pixels(&login_png, |_, _, _, a| a == 0).unwrap();
    assert!(login_transparent > 0);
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
    let mut strip = strip_scene();
    let default_png = render_strip_png(&strip, 2.0).unwrap();
    let again = render_strip_png(&strip, 2.0).unwrap();
    assert_eq!(default_png, again);
    let (_, (width, height)) = differing_pixels(&default_png, &again).unwrap();
    assert_eq!(height, 280);
    assert_eq!(width, (strip.row_width() * 2.0) as i32);
    for cell in &mut strip.cells {
        if cell.name == "volume" {
            cell.sample.percent = Some(40.0);
            cell.sample.available = true;
        }
        if cell.name == "battery" {
            cell.sample.percent = Some(70.0);
            cell.sample.available = true;
        }
    }
    let valued_png = render_strip_png(&strip, 2.0).unwrap();
    assert_ne!(default_png, valued_png);
    for cell in &mut strip.cells {
        if cell.name == "volume" {
            cell.visible = false;
        }
    }
    let hidden_png = render_strip_png(&strip, 2.0).unwrap();
    assert_ne!(valued_png, hidden_png);
    assert!(strip.row_width() < 480.0);
}

#[test]
fn unlocking_progress_dims_the_card_and_preview_lock_stays_transparent() {
    let state = card_state(true);
    let settings = settings();
    let palette = GreeterPalette::mirrored_defaults();
    let mut preview = scene(&state, &settings, &palette);
    preview.width = 620.0;
    preview.height = 420.0;
    preview.lock_background = false;
    let png = render_screen_png(&preview, 1.0).unwrap();
    let transparent = count_pixels(&png, |_, _, _, a| a == 0).unwrap();
    assert!(transparent > 0);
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
    let mut login = scene(&state, &settings, &palette);
    login.strip = Some(strip_scene());
    let png = render_screen_png(&login, 1.0).unwrap();
    let (_, (width, height)) = differing_pixels(&png, &png).unwrap();
    assert_eq!((width, height), (1440, 900));
    let bottom = count_pixels(&png, |_, _, _, a| a > 0).unwrap();
    assert!(bottom > 1000);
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
        },
        width: 1440.0,
        height: 900.0,
        lock_background: state.lock_mode,
        wallpaper_path: None,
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
