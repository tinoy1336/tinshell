use super::*;

fn decode_rgba(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
    let surface = tinshell_ui::image::decode_still(bytes).unwrap();
    let width = surface.width();
    let height = surface.height();
    let stride = surface.stride();
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    surface
        .with_data(|data| {
            for y in 0..height {
                let row = (y * stride) as usize;
                rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
            }
        })
        .unwrap();
    (width, height, rgba)
}

fn surface_rgba(surface: &cairo::ImageSurface) -> (i32, i32, Vec<u8>) {
    let mut png = Vec::new();
    surface.write_to_png(&mut png).unwrap();
    decode_rgba(&png)
}

fn row_diff_count(left: &[u8], right: &[u8]) -> usize {
    left.chunks_exact(4)
        .zip(right.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count()
}

fn long_wifi_view() -> WifiMenuView {
    WifiMenuView {
        enabled: true,
        networks: (0..10)
            .map(|index| WifiNet {
                ssid: format!("Net{index}"),
                signal: 50,
                security: "wpa".into(),
                in_use: false,
            })
            .collect(),
        scanned: true,
        ..WifiMenuView::default()
    }
}

#[test]
fn screengrab_settings_every_option_glows_on_hover() {
    let config = DockConfig::default();
    let plain = screengrab_settings_model(&config, None, None);
    let clickable: Vec<usize> = plain
        .bindings
        .iter()
        .enumerate()
        .filter(|(_, binding)| binding.body.is_some() || binding.trailing.is_some())
        .map(|(index, _)| index)
        .collect();
    assert!(clickable.len() >= 10, "settings menu exposes option rows");
    for &index in &clickable {
        let model = screengrab_settings_model(&config, Some(index), None);
        assert!(model.rows[index].hovered, "row {index} tracks hover");
        for (other, row) in model.rows.iter().enumerate() {
            assert_eq!(row.hovered, other == index, "row {other} hover flag");
        }
        let scroll = index as f64 * ROW_HEIGHT;
        let base = render_menu_surface_rotated(&config, &plain.rows, scroll, 2.0, 0.0).unwrap();
        let base_pixels = surface_rgba(&base).2;
        let active = matches!(model.rows[index].kind, RowKind::Menu { active: true, .. });
        let hovered = render_menu_surface_rotated(&config, &model.rows, scroll, 2.0, 0.0).unwrap();
        let hovered_pixels = surface_rgba(&hovered).2;
        if active {
            assert_eq!(
                row_diff_count(&base_pixels, &hovered_pixels),
                0,
                "active row {index} keeps its active paint on hover"
            );
        } else {
            assert!(
                row_diff_count(&base_pixels, &hovered_pixels) > 0,
                "row {index} hover changes painted pixels"
            );
        }
    }
}

#[test]
fn screengrab_settings_status_labels_brighten_on_hover() {
    let mut config = DockConfig::default();
    config.appearance.menu.row_highlight.alpha = 0.0;
    let plain = screengrab_settings_model(&config, None, None);
    let save_folder = plain
        .rows
        .iter()
        .position(|row| matches!(row.kind, RowKind::Entry { .. }))
        .expect("save folder entry row");
    let option_after_save_folder = save_folder + 1;
    assert!(
        matches!(
            plain.rows[option_after_save_folder].kind,
            RowKind::Menu { .. }
        ),
        "clickable option row follows the save folder entry"
    );
    let panel = shell_menu_panel(&config, &plain.rows).unwrap();
    let mut labelled = Vec::new();
    for (index, (row, binding)) in plain.rows.iter().zip(&plain.bindings).enumerate() {
        if (binding.body.is_some() || binding.trailing.is_some())
            && matches!(
                row.kind,
                RowKind::Menu {
                    status: Status::Label(_),
                    ..
                }
            )
        {
            labelled.push(index);
        }
    }
    assert!(labelled.contains(&option_after_save_folder));
    assert!(
        labelled.len() >= 8,
        "settings menu exposes labelled options"
    );
    for &index in &labelled {
        let model = screengrab_settings_model(&config, Some(index), None);
        assert!(model.rows[index].hovered, "row {index} tracks hover");
        let scroll = index as f64 * ROW_HEIGHT;
        let base = render_menu_surface_rotated(&config, &plain.rows, scroll, 2.0, 0.0).unwrap();
        let (width, _, base_pixels) = surface_rgba(&base);
        let hovered = render_menu_surface_rotated(&config, &model.rows, scroll, 2.0, 0.0).unwrap();
        let (_, _, hovered_pixels) = surface_rgba(&hovered);
        let x0 = ((panel.x + panel.width / 2.0) * 2.0).round().max(0.0) as usize;
        let x1 = ((panel.right() - MENU_PAD) * 2.0).round().max(0.0) as usize;
        let y0 = ((panel.y + MENU_PAD) * 2.0).round().max(0.0) as usize;
        let y1 = ((panel.y + MENU_PAD + ROW_HEIGHT) * 2.0).round().max(0.0) as usize;
        let mut differing = 0;
        for y in y0..y1.min(592) {
            for x in x0..x1.min(1120) {
                let offset = (y * width as usize + x) * 4;
                if base_pixels[offset..offset + 4] != hovered_pixels[offset..offset + 4] {
                    differing += 1;
                }
            }
        }
        let active = matches!(model.rows[index].kind, RowKind::Menu { active: true, .. });
        if active {
            assert_eq!(
                differing, 0,
                "active row {index} keeps its active value paint on hover"
            );
        } else {
            assert!(
                differing > 0,
                "row {index} right-hand status value brightens on hover"
            );
        }
    }
}

fn long_bluetooth_view() -> BluetoothMenuView {
    BluetoothMenuView {
        enabled: true,
        devices: (0..10)
            .map(|index| BtDevice {
                path: format!("/dev/device{index}"),
                name: format!("Device{index}"),
                icon: "audio-headset".into(),
                connected: false,
                paired: true,
                trusted: true,
            })
            .collect(),
        ..BluetoothMenuView::default()
    }
}

#[test]
fn overflowing_dock_menus_paint_shared_scrollbar_thumb_and_keep_scrolling() {
    let config = DockConfig::default();
    let cases = [
        (
            "wifi",
            wifi_menu_model(&config, &long_wifi_view(), None).rows,
        ),
        (
            "bluetooth",
            bluetooth_menu_model(&config, &long_bluetooth_view(), None).rows,
        ),
        (
            "screengrab-settings",
            screengrab_settings_model(&config, None, None).rows,
        ),
    ];
    for (name, rows) in cases {
        assert!(
            rows.len() > config.appearance.menu.max_rows,
            "{name} overflows"
        );
        let panel = shell_menu_panel(&config, &rows).unwrap();
        let clip_top = panel.y + MENU_PAD;
        let gutter_x = panel.x + panel.width - 8.0 - 1.0;
        let top = render_menu_surface_rotated(&config, &rows, 0.0, 2.0, 0.0).unwrap();
        let scrolled = render_menu_surface_rotated(&config, &rows, 40.0, 2.0, 0.0).unwrap();
        let (width, height, top_pixels) = surface_rgba(&top);
        let (_, _, scrolled_pixels) = surface_rgba(&scrolled);
        assert_eq!(
            (width, height),
            ((SHELL_WIDTH * 2.0) as i32, (SHELL_HEIGHT * 2.0) as i32),
            "{name} size"
        );
        assert!(
            row_diff_count(&top_pixels, &scrolled_pixels) > 0,
            "{name} scrolls"
        );
        let sample = |pixels: &[u8], logical_x: f64, logical_y: f64| -> [u8; 4] {
            let x = (logical_x * 2.0).round() as usize;
            let y = (logical_y * 2.0).round() as usize;
            let index = (y * width as usize + x) * 4;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let thumb_location = sample(&top_pixels, gutter_x, clip_top + 70.0);
        let below_thumb = sample(&top_pixels, gutter_x, clip_top + 235.0);
        assert_ne!(
            thumb_location, below_thumb,
            "{name} painted a scrollbar thumb in the gutter"
        );
        let scrolled_thumb_top = sample(&scrolled_pixels, gutter_x, clip_top + 10.0);
        assert_ne!(
            scrolled_thumb_top, thumb_location,
            "{name} scrollbar thumb moves with scroll"
        );
    }
}

#[test]
fn dock_menu_scrollbar_hides_when_fitting_and_thumb_tracks_scroll() {
    let config = DockConfig::default();
    let fitting = wifi_menu_model(
        &config,
        &WifiMenuView {
            enabled: true,
            networks: vec![WifiNet {
                ssid: "Home".into(),
                signal: 70,
                security: "wpa".into(),
                in_use: true,
            }],
            scanned: true,
            ..WifiMenuView::default()
        },
        None,
    )
    .rows;
    let fitting_panel = shell_menu_panel(&config, &fitting).unwrap();
    let fitting_state = menu_scroll_state(&fitting, fitting_panel, 0.0);
    let spec = tinshell_ui::scroll::ScrollbarSpec::dock_menu();
    assert_eq!(
        spec.visibility,
        tinshell_ui::scroll::ScrollbarVisibility::OverflowOnly
    );
    assert!(!spec.retractible);
    assert!(!spec.interactive);
    let scrollbar = Scrollbar::new(spec);
    assert!(scrollbar.next_deadline_ms(0.0, 60.0).is_none());
    assert!(
        scrollbar.layout(fitting_panel, &fitting_state).is_none(),
        "scrollbar hidden when menu content fits"
    );
    assert!(!menu_scrollbar_overflows(&fitting, fitting_panel));
    let fitting_frame = render_menu_surface_rotated(&config, &fitting, 0.0, 2.0, 0.0).unwrap();
    let (width, _, pixels) = surface_rgba(&fitting_frame);
    let gutter_x = ((fitting_panel.x + fitting_panel.width - 8.0 - 1.0) * 2.0).round() as usize;
    let clip_top = ((fitting_panel.y + MENU_PAD) * 2.0).round() as usize;
    let sample = |pixels: &[u8], x: usize, y: usize| -> [u8; 4] {
        let index = (y * width as usize + x) * 4;
        [
            pixels[index],
            pixels[index + 1],
            pixels[index + 2],
            pixels[index + 3],
        ]
    };
    let top = sample(&pixels, gutter_x, clip_top + 10);
    let bottom = sample(&pixels, gutter_x, clip_top + 40);
    assert_eq!(top, bottom, "fitting menu paints no scrollbar thumb");

    let rows = long_wifi_view();
    let rows = wifi_menu_model(&config, &rows, None).rows;
    let panel = shell_menu_panel(&config, &rows).unwrap();
    assert!(menu_scrollbar_overflows(&rows, panel));
    let top_state = menu_scroll_state(&rows, panel, 0.0);
    let mid_state = menu_scroll_state(&rows, panel, top_state.max_offset() / 2.0);
    let max_state = menu_scroll_state(&rows, panel, top_state.max_offset());
    let top_layout = scrollbar
        .layout(panel, &top_state)
        .expect("overflow scrollbar visible");
    let mid_layout = scrollbar.layout(panel, &mid_state).unwrap();
    let max_layout = scrollbar.layout(panel, &max_state).unwrap();
    assert_eq!(top_layout.thumb.y, panel.y + MENU_PAD);
    assert!(mid_layout.thumb.y > top_layout.thumb.y);
    assert!(max_layout.thumb.y > mid_layout.thumb.y);
    assert!((max_layout.thumb.bottom() - (panel.bottom() - MENU_PAD)).abs() <= 0.001);
    assert_eq!(top_layout.thumb.height, mid_layout.thumb.height);
    assert_eq!(top_layout.thumb.height, max_layout.thumb.height);
    assert!(top_layout.thumb.x >= panel.x + MENU_PAD);
    assert!(top_layout.thumb.right() <= panel.right() - 8.0 + 0.001);
}

#[test]
fn toggle_rows_use_normal_row_style_and_keep_values_and_actions() {
    let config = DockConfig::default();
    let model = screengrab_settings_model(&config, None, None);
    for (label, key) in [
        ("Hardware encode (VAAPI)", "hwEncode"),
        ("Notify on capture", "notify"),
        ("Show dock", "showDock"),
    ] {
        let index = model
            .rows
            .iter()
            .position(|row| matches!(&row.kind, RowKind::Menu { text, .. } if text == label))
            .unwrap_or_else(|| panic!("missing toggle row {label}"));
        match &model.rows[index].kind {
            RowKind::Menu { status, active, .. } => {
                assert!(!active, "{label} paints as an ordinary row at rest");
                assert!(
                    matches!(status, Status::Label(value) if value == "On"),
                    "{label} keeps its toggle readout"
                );
            }
            _ => panic!("{label} is a menu row"),
        }
        assert!(matches!(
            model.bindings[index].body,
            Some(MenuAction::SgToggle { key: ref actual }) if actual == key
        ));
        let scroll = index as f64 * ROW_HEIGHT;
        let resting = surface_rgba(
            &render_menu_surface_rotated(&config, &model.rows, scroll, 2.0, 0.0).unwrap(),
        )
        .2;
        let mut active_rows = model.rows.clone();
        if let RowKind::Menu { active, .. } = &mut active_rows[index].kind {
            *active = true;
        }
        let active = surface_rgba(
            &render_menu_surface_rotated(&config, &active_rows, scroll, 2.0, 0.0).unwrap(),
        )
        .2;
        assert_ne!(
            row_diff_count(&resting, &active),
            0,
            "{label} resting row does not paint as active"
        );
    }
}

#[test]
fn inline_entry_labels_paint_at_menu_font_size() {
    let config = DockConfig::default();
    let entry_row = |label_is_emoji: bool| Row {
        kind: RowKind::Entry {
            label: "Save folder".into(),
            label_is_emoji,
            value: "~/Pictures/ScreenCaptures".into(),
            placeholder: Some("~/Pictures/ScreenCaptures".into()),
            hovered: false,
            focused: false,
            cursor: None,
            selection: None,
        },
        hovered: false,
    };
    let emoji = vec![entry_row(true)];
    let text = vec![entry_row(false)];
    let emoji_image = render_menu_surface_rotated(&config, &emoji, 0.0, 2.0, 0.0).unwrap();
    let text_image = render_menu_surface_rotated(&config, &text, 0.0, 2.0, 0.0).unwrap();
    assert_eq!(
        surface_rgba(&emoji_image).2,
        surface_rgba(&text_image).2,
        "entry label size does not depend on label_is_emoji"
    );
    let (_, cr) = Canvas::new_surface(8, 8).unwrap();
    let canvas = Canvas::new(&cr);
    let menu = &config.appearance.menu;
    let expected = ROW_L
        + measure_text(&canvas, &config, "Save folder", menu.font_size)
        + 12.0
        + measure_text(
            &canvas,
            &config,
            "~/Pictures/ScreenCaptures",
            menu.font_size,
        )
        + ROW_R;
    assert_eq!(natural_row_width(&canvas, &config, &emoji[0]), expected);
}

#[test]
fn right_hand_settings_values_share_one_right_edge() {
    let config = DockConfig::default();
    let (_, cr) = Canvas::new_surface(8, 8).unwrap();
    let canvas = Canvas::new(&cr);
    let value_size = config.appearance.menu.font_size;
    let right_edge = 320.0 - ROW_R;
    for value in ["PNG", "H.264 (.mp4)", "60", "Medium", "Off", "On"] {
        let x = right_aligned_label_x(&canvas, &config, right_edge, value, value_size);
        let width = text_advance_width(&canvas, &config, value, value_size);
        assert!((x + width - right_edge).abs() < 1e-6, "{value} right edge");
    }
    let entry_values = ["~/Pictures/ScreenCaptures", "capture-%Y%m%d-%H%M%S"];
    for value in entry_values {
        let x = right_aligned_label_x(&canvas, &config, right_edge, value, value_size);
        let width = text_advance_width(&canvas, &config, value, value_size);
        assert!(
            (x + width - right_edge).abs() < 1e-6,
            "{value} entry right edge"
        );
    }
}

#[test]
fn spinner_row_paints_at_zero_angle_and_only_skips_tiny_rotation() {
    let config = DockConfig::default();
    let spinner = vec![Row {
        kind: RowKind::Spinner,
        hovered: false,
    }];
    let blank = vec![Row {
        kind: RowKind::Info {
            text: String::new(),
            role: Role::Text,
        },
        hovered: false,
    }];
    let render = |rows: &[Row], angle: f64| {
        render_menu_surface_rotated(&config, rows, 0.0, 2.0, angle).unwrap()
    };
    let zero = surface_rgba(&render(&spinner, 0.0));
    let empty = surface_rgba(&render(&blank, 0.0));
    assert!(
        row_diff_count(&zero.2, &empty.2) > 0,
        "spinner glyph paints at angle 0"
    );
    let tiny = surface_rgba(&render(&spinner, 0.004));
    assert_eq!(tiny.2, zero.2, "small angles skip rotation");
    let tilted = surface_rgba(&render(&spinner, 0.05));
    assert_ne!(tilted.2, zero.2);
}

#[test]
fn password_entry_uses_tokens_and_draws_focused_empty_caret() {
    let base_config = DockConfig::default();
    let view = WifiMenuView {
        enabled: true,
        networks: vec![WifiNet {
            ssid: "OfficeNet".into(),
            signal: 55,
            security: "wpa".into(),
            in_use: false,
        }],
        password_for: Some("OfficeNet".into()),
        password_focused: true,
        scanned: true,
        ..WifiMenuView::default()
    };
    let render = |config: &DockConfig, focused: bool| {
        let mut view = view.clone();
        view.password_focused = focused;
        let model = wifi_menu_model(config, &view, None);
        let surface = render_menu_surface_rotated(config, &model.rows, 0.0, 2.0, 0.0).unwrap();
        surface_rgba(&surface)
    };
    let focused = render(&base_config, true);
    let unfocused = render(&base_config, false);
    assert!(
        row_diff_count(&focused.2, &unfocused.2) > 0,
        "empty focused entry draws a caret"
    );
    let mut custom = base_config.clone();
    custom.appearance.menu.text = ConfigColour {
        rgb: [0.2, 0.8, 0.3],
        alpha: 1.0,
    };
    let custom_render = render(&custom, false);
    assert!(
        row_diff_count(&custom_render.2, &unfocused.2) > 0,
        "entry text colour follows appearance.menu.text"
    );
    let mut invisible_text = base_config.clone();
    invisible_text.appearance.menu.text.alpha = 0.0;
    let caret_only = render(&invisible_text, true);
    let blank_entry = render(&invisible_text, false);
    assert!(
        row_diff_count(&caret_only.2, &blank_entry.2) > 0,
        "caret keeps its own colour when text is transparent"
    );
}

#[test]
fn inline_entry_focused_caret_paints_and_selection_suppresses_it() {
    let config = DockConfig::default();
    let render = |focused: bool, cursor: Option<usize>, selection: Option<(usize, usize)>| {
        let rows = vec![Row {
            kind: RowKind::Entry {
                label: "Save folder".into(),
                label_is_emoji: false,
                value: "abc".into(),
                placeholder: None,
                hovered: false,
                focused,
                cursor,
                selection,
            },
            hovered: false,
        }];
        let surface = render_menu_surface_rotated(&config, &rows, 0.0, 2.0, 0.0).unwrap();
        surface_rgba(&surface).2
    };
    let unfocused = render(false, None, None);
    let focused = render(true, Some(1), None);
    assert!(
        row_diff_count(&focused, &unfocused) > 0,
        "focused inline entry draws its caret"
    );
    let selected_start = render(true, Some(0), Some((0, 2)));
    let selected_end = render(true, Some(2), Some((0, 2)));
    assert_eq!(
        selected_start, selected_end,
        "selection hides the caret so cursor position does not change pixels"
    );
}

#[test]
fn menu_render_scales_alpha_with_opacity_and_suppresses_zero() {
    let config = DockConfig::default();
    let model = screengrab_settings_model(&config, None, None);
    let panel = shell_menu_panel(&config, &model.rows).unwrap();
    let scrollbar = Scrollbar::new(tinshell_ui::scroll::ScrollbarSpec::dock_menu());
    let render = |opacity: f64| {
        let surface = render_menu_surface_in(
            &config,
            &MenuSurface {
                rows: &model.rows,
                panel,
                scroll: 0.0,
                scale: 1.0,
                spinner_angle: 0.0,
                scrollbar: &scrollbar,
                opacity,
            },
        )
        .unwrap();
        surface_rgba(&surface)
            .2
            .chunks_exact(4)
            .map(|pixel| u64::from(pixel[3]))
            .sum::<u64>()
    };
    let full = render(1.0);
    let half = render(0.5);
    let zero = render(0.0);
    assert!(full > 0);
    assert_eq!(zero, 0);
    assert!(half > 0 && half < full);
    let difference = (half * 2).abs_diff(full);
    assert!(
        difference <= full / 50 + 1_024,
        "half opacity alpha sum {half} should track half of {full}"
    );
}

#[test]
fn capture_overlay_vertical_hits_and_render_dimensions() {
    let config = DockConfig::default();
    assert_eq!(
        capture_overlay_button_at_in(20.0, 4.0, 40.0, 142.0),
        Some(0)
    );
    assert_eq!(
        capture_overlay_button_at_in(20.0, 26.0, 40.0, 142.0),
        Some(0)
    );
    assert_eq!(capture_overlay_button_at_in(20.0, 37.0, 40.0, 142.0), None);
    assert_eq!(
        capture_overlay_button_at_in(20.0, 40.0, 40.0, 142.0),
        Some(1)
    );
    assert_eq!(
        capture_overlay_button_at_in(20.0, 138.0, 40.0, 142.0),
        Some(3)
    );
    let surface = render_capture_overlay_surface(&config, 40.0, 142.0, 2.0, 1.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (80, 284));
}

#[test]
fn capture_overlay_button_hits_skip_gaps_and_outside_points() {
    assert_eq!(capture_overlay_button_at(4.0, 4.0), Some(0));
    assert_eq!(capture_overlay_button_at(20.0, 20.0), Some(0));
    assert_eq!(capture_overlay_button_at(37.0, 20.0), None);
    assert_eq!(capture_overlay_button_at(40.0, 20.0), Some(1));
    assert_eq!(capture_overlay_button_at(108.0, 20.0), Some(3));
    assert_eq!(capture_overlay_button_at(20.0, 39.0), None);
}

fn click_canvas() -> (cairo::ImageSurface, cairo::Context) {
    let (surface, cr) = Canvas::new_surface(8, 8).unwrap();
    (surface, cr)
}

#[test]
fn inline_entry_click_mapping_handles_boundaries_trailing_edge_and_scroll() {
    let config = DockConfig::default();
    let (_surface, cr) = click_canvas();
    let canvas = Canvas::new(&cr);
    let row_rect = Rect::new(0.0, 0.0, 420.0, ROW_HEIGHT);
    let label = "Save folder";
    let value = "abcdef";
    let field = inline_entry_field_rect(&canvas, &config, row_rect, label);
    assert!(field.width > 20.0);
    for index in [0usize, 1, 3, 5, 6] {
        let x = inline_entry_char_x(&canvas, &config, row_rect, label, value, None, index);
        assert_eq!(
            inline_entry_index_at_x(&canvas, &config, row_rect, label, value, None, x),
            index,
            "inline boundary {index} at x={x}"
        );
    }
    assert_eq!(
        inline_entry_index_at_x(
            &canvas,
            &config,
            row_rect,
            label,
            value,
            None,
            field.x - 4.0
        ),
        0
    );
    assert_eq!(
        inline_entry_index_at_x(
            &canvas,
            &config,
            row_rect,
            label,
            value,
            None,
            field.x + field.width + 8.0
        ),
        6
    );

    let long = "a".repeat(160);
    let end = inline_entry_char_x(&canvas, &config, row_rect, label, &long, Some(160), 160);
    assert!(end > field.x && end <= field.x + field.width + 1.0);
    assert_eq!(
        inline_entry_index_at_x(&canvas, &config, row_rect, label, &long, Some(160), end),
        160
    );
    let middle = inline_entry_index_at_x(
        &canvas,
        &config,
        row_rect,
        label,
        &long,
        Some(160),
        field.x + field.width / 2.0,
    );
    assert!(
        middle > 0 && middle < 160,
        "scrolled middle maps to {middle}"
    );
}

#[test]
fn password_entry_click_mapping_tracks_mask_and_scroll_boundaries() {
    let config = DockConfig::default();
    let (_surface, cr) = click_canvas();
    let canvas = Canvas::new(&cr);
    let row_rect = Rect::new(0.0, 0.0, 420.0, ROW_HEIGHT);
    let value = "secret";
    let field = password_entry_field_rect(row_rect, &config);
    for visible in [false, true] {
        for index in [0usize, 1, 3, 6] {
            let x =
                password_entry_char_x(&canvas, &config, row_rect, value, visible, Some(6), index);
            assert_eq!(
                password_entry_index_at_x(&canvas, &config, row_rect, value, visible, Some(6), x),
                index,
                "password visible={visible} boundary {index} at x={x}"
            );
        }
        assert_eq!(
            password_entry_index_at_x(
                &canvas,
                &config,
                row_rect,
                value,
                visible,
                Some(6),
                field.x - 4.0
            ),
            0
        );
        assert_eq!(
            password_entry_index_at_x(
                &canvas,
                &config,
                row_rect,
                value,
                visible,
                Some(6),
                field.x + field.width + 8.0
            ),
            6
        );
    }
    assert_eq!(
        password_entry_index_at_x(
            &canvas,
            &config,
            row_rect,
            "",
            false,
            Some(0),
            field.x + field.width / 2.0
        ),
        0
    );

    let long = "z".repeat(160);
    let end = password_entry_char_x(&canvas, &config, row_rect, &long, false, Some(160), 160);
    assert!(end > field.x && end <= field.x + field.width + 1.0);
    assert_eq!(
        password_entry_index_at_x(&canvas, &config, row_rect, &long, false, Some(160), end),
        160
    );
    let middle = password_entry_index_at_x(
        &canvas,
        &config,
        row_rect,
        &long,
        false,
        Some(160),
        field.x + field.width / 2.0,
    );
    assert!(
        middle > 0 && middle < 160,
        "scrolled password maps to {middle}"
    );
}
