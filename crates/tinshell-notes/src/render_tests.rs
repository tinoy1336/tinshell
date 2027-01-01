use super::*;

fn style() -> NotesStyle {
    NotesStyle::default()
}

fn input(text: &str) -> NoteRenderInput {
    NoteRenderInput {
        text: text.to_string(),
        cursor: 0,
        selection: None,
        focused: true,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset: 0.0,
        scroll_indicator_visible: false,
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path: None,
    }
}

fn render_frame<'a>(text: &'a str, scroll: f64, revision: u64) -> RenderFrame<'a> {
    RenderFrame {
        text,
        cursor: 0,
        selection: None,
        focused: true,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset: scroll,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path: None,
        revision: Some(revision),
        edit: None,
        editor: None,
    }
}

#[test]
fn editor_body_keeps_ligatures_enabled() {
    let style = style();
    let model = build_model("office", &style, 234.0, None, None, 0, None).0;
    let line = &model.lines[0];
    let base = line_text_style(&style, &line.spec);
    assert!(base.ligatures);
    measure_canvas(|canvas| {
        let layout = build_line_layout(
            canvas,
            line.display.as_ref().expect("text line display"),
            &style,
            &line.spec,
        );
        let has_font_features = layout.attributes().is_some_and(|attrs| {
            attrs
                .attributes()
                .iter()
                .any(|attr| attr.type_() == tinshell_ui::pango::AttrType::FontFeatures)
        });
        assert!(!has_font_features);
    });
}

#[test]
fn square_corners_fill_the_card_corner_and_rounded_keeps_it_clear() {
    let style = style();
    let frame = input("");
    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let rounded = HeadlessSurface::render(target, |canvas| {
        render_note(canvas, &style, &frame, 250.0, 250.0);
    })
    .unwrap();
    let square = HeadlessSurface::render(target, |canvas| {
        render_note_with_corners(canvas, &style, &frame, 250.0, 250.0, true);
    })
    .unwrap();
    let corner_alpha = |surface: &ImageSurface| {
        let mut alpha = 0;
        let _ = surface.with_data(|data| alpha = data[3]);
        alpha
    };
    assert_eq!(corner_alpha(&rounded), 0);
    assert!(corner_alpha(&square) >= 120);
}

#[test]
fn escaped_backslash_reveals_for_caret_and_hides_away() {
    let style = style();
    let text = r"a \* b";
    let hidden = build_model(text, &style, 234.0, None, None, 0, None).0;
    assert_eq!(hidden.lines[0].display.as_ref().unwrap().text, "a * b");
    for cursor in [2, 3, 4] {
        let shown = build_model(text, &style, 234.0, None, None, cursor, None).0;
        assert_eq!(
            shown.lines[0].display.as_ref().unwrap().text,
            text,
            "cursor {cursor} reveals the raw escape"
        );
    }
    for cursor in 0..=text.chars().count() {
        let model = build_model(text, &style, 234.0, None, None, cursor, None).0;
        assert_eq!(model.lines[0].display.as_ref().unwrap().raw_char_len, 6);
    }
    let escaped = r"\* x";
    let viewport = notes_viewport(&style, 250.0, 250.0);
    let mut hits = std::collections::BTreeSet::new();
    for offset in 0..120 {
        if let Some(NoteHit::Caret(index)) = hit_test_point_in(
            &style,
            escaped,
            None,
            HitTestQuery {
                width: 250.0,

                height: 250.0,

                scroll_offset: 0.0,

                x: viewport.x + f64::from(offset),

                y: viewport.y + 15.0,
            },
        ) {
            hits.insert(index);
        }
    }
    assert!(
        hits.contains(&0) && hits.contains(&1) && hits.contains(&2),
        "raw backslash and escaped char stay hit-testable: {hits:?}"
    );
}

#[test]
fn notes_loading_placeholder_uses_shared_call_site_size() {
    let style = style();
    let (_, viewport) = viewport_rects(250.0, 250.0, style.padding);
    let size = tinshell_ui::loading::call_site_size(viewport);
    assert_eq!(size, 33.0);
    assert!(size > 18.0);
    let dots = tinshell_ui::loading::layout(&style.font_family, size, viewport, 0);
    let old = tinshell_ui::loading::layout(&style.font_family, 18.0, viewport, 0);
    assert!(dots.bounds.height > old.bounds.height);
}

#[test]
fn note_geometry_uses_shared_caret_pulse() {
    let style = style();
    let mut frame = input("alpha beta");
    frame.now_ms = 1050;
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert!((geometry.caret_opacity - 0.5).abs() < 1e-6);
    frame.now_ms = 1200;
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert_eq!(geometry.caret_opacity, 0.0);
    assert!(geometry.caret.is_none());
    frame.now_ms = 10_001;
    assert_eq!(
        note_geometry(&style, &frame, 250.0, 250.0).caret_opacity,
        1.0
    );
}

#[test]
fn selection_hides_caret_and_menu_geometry_draws_over_content() {
    let style = style();
    let mut frame = input("alpha beta");
    frame.selection = Some((0, 5));
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert!(geometry.caret.is_none());
    assert_eq!(geometry.caret_opacity, 0.0);
    frame.selection = None;
    frame.now_ms = tinshell_ui::POPUP_FADE_MS;
    frame.context_menu = Some(NoteContextMenu::new(
        tinshell_draw::Point::new(40.0, 30.0),
        tinshell_ui::TextEditCapabilities::from_text(true, true, true, true),
        0,
    ));
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert!(geometry.menu.is_some());
    let bytes = render_note_png(&style, &frame, RenderTarget::new(250.0, 250.0, 1.0)).unwrap();
    let plain = render_note_png(
        &style,
        &input("alpha beta"),
        RenderTarget::new(250.0, 250.0, 1.0),
    )
    .unwrap();
    assert_ne!(bytes, plain);
}

#[test]
fn context_menu_fades_and_glows_hovered_row_through_shared_surface() {
    let style = style();
    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let plain = render_note_png(&style, &input("alpha beta"), target).unwrap();
    let capabilities = tinshell_ui::TextEditCapabilities::from_text(false, true, true, true);
    let mut frame = input("alpha beta");
    frame.now_ms = 0;
    frame.context_menu = Some(NoteContextMenu::new(
        tinshell_draw::Point::new(80.0, 60.0),
        capabilities,
        0,
    ));
    assert_eq!(
        render_note_png(&style, &frame, target).unwrap(),
        plain,
        "zero opacity skips painting"
    );
    frame.now_ms = tinshell_ui::POPUP_FADE_MS / 2;
    let faded = render_note_png(&style, &frame, target).unwrap();
    assert_ne!(faded, plain);
    let menu = frame
        .context_menu
        .as_ref()
        .unwrap()
        .layout(Rect::new(0.0, 0.0, 250.0, 250.0), &style);
    assert!(menu.command_enabled(tinshell_ui::TextEditCommand::Paste));
    assert!(!menu.command_enabled(tinshell_ui::TextEditCommand::Cut));
    let row = menu.item_rect(tinshell_ui::TextEditCommand::Paste).unwrap();
    assert_eq!(
        menu.command_at(tinshell_draw::Point::new(
            row.x + 4.0,
            row.y + row.height / 2.0
        )),
        Some(tinshell_ui::TextEditCommand::Paste)
    );
    let mut hovered = frame.context_menu.clone().unwrap();
    hovered.hovered = Some(tinshell_ui::TextEditCommand::Paste);
    frame.context_menu = Some(hovered);
    let glow = render_note_png(&style, &frame, target).unwrap();
    assert_ne!(faded, glow, "hovered row paints the shared glow");
}

#[test]
fn card_background_and_viewport_follow_live_window_dimensions() {
    let style = style();
    let frame = input("resized note");
    for (width, height) in [
        (250.0, 250.0),
        (640.0, 480.0),
        (900.0, 300.0),
        (300.0, 700.0),
    ] {
        let geometry = note_geometry(&style, &frame, width, height);
        assert_eq!(geometry.card, Rect::new(0.0, 0.0, width, height));
        assert_eq!(geometry.viewport.width, width - 2.0 * style.padding);
        assert_eq!(geometry.viewport.height, height - 2.0 * style.padding);
        let mut surface =
            render_note_surface(&style, &frame, RenderTarget::new(width, height, 1.0)).unwrap();
        assert_eq!(
            (f64::from(surface.width()), f64::from(surface.height())),
            (width, height)
        );
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let alpha = |x: usize, y: usize| data[y * stride + x * 4 + 3];
        let edge_x = width as usize - 2;
        let edge_y = height as usize - 2;
        let mid_x = (width / 2.0) as usize;
        let mid_y = (height / 2.0) as usize;
        assert!(alpha(edge_x, mid_y) >= 120, "{width}x{height} right edge");
        assert!(alpha(mid_x, edge_y) >= 120, "{width}x{height} bottom edge");
        assert_eq!(alpha(0, 0), 0, "{width}x{height} rounded corner");
    }
}

#[test]
fn default_geometry_uses_padding_panel_radius_and_blur_tokens() {
    let style = style();
    let geometry = note_geometry(&style, &input("hello"), 250.0, 250.0);
    assert_eq!(geometry.card, Rect::new(0.0, 0.0, 250.0, 250.0));
    assert_eq!(geometry.pad, Rect::new(8.0, 8.0, 234.0, 234.0));
    assert_eq!(geometry.viewport, Rect::new(8.0, 8.0, 234.0, 234.0));
    assert_eq!(geometry.scrollbar_track.x, 245.0);
    assert_eq!(geometry.scrollbar_track.width, 2.0);
    assert_eq!(geometry.scrollbar_track.y, 8.0);
    assert_eq!(geometry.scrollbar_track.height, 234.0);
    assert_eq!(geometry.viewport.x, style.padding);
    assert_eq!(
        geometry.card.right() - geometry.viewport.right(),
        style.padding
    );
    assert!(geometry.scrollbar_track.x >= geometry.viewport.right());
    assert!(geometry.scrollbar_track.right() <= geometry.card.right());
    let frost = geometry.frost.unwrap();
    assert_eq!(frost.radius, 20.0);
    assert_eq!(frost.colour, style.card);
    assert!(geometry.line_count >= 1);
    assert!(geometry.line_height > 0.0);
    assert_eq!(geometry.caret.unwrap().x, 8.0);
    assert_eq!(geometry.pad_opacity, 1.0);
}

#[test]
fn wrapped_text_grows_content_height_and_scroll_geometry_clamps() {
    let style = style();
    let mut short = input("short");
    let plain = note_geometry(&style, &short, 250.0, 250.0);
    short.text = "line\n".repeat(30);
    let tall = note_geometry(&style, &short, 250.0, 250.0);
    assert!(tall.content_height > plain.content_height);
    assert!(tall.content_height > tall.viewport.height);
    assert!(tall.max_scroll > 0.0);
    short.scroll_offset = 40.0;
    let scrolled = note_geometry(&style, &short, 250.0, 250.0);
    assert_eq!(scrolled.scroll, 40.0);
    assert!(scrolled.caret.unwrap().y < tall.caret.unwrap().y);
    short.scroll_offset = 100_000.0;
    let clamped = note_geometry(&style, &short, 250.0, 250.0);
    assert_eq!(clamped.scroll, tall.max_scroll);
    let long_word = "a".repeat(300);
    let mut narrow = input(&long_word);
    narrow.text = long_word.repeat(3);
    let wrapped = note_geometry(&style, &narrow, 250.0, 250.0);
    assert!(wrapped.line_count > 1);
}

#[test]
fn selection_and_caret_rects_follow_text_positions() {
    let style = style();
    let mut frame = input("alpha beta\nsecond line");
    frame.selection = Some((0, 5));
    frame.cursor = 6;
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert_eq!(geometry.selection.len(), 1);
    let selection = geometry.selection[0];
    assert!(selection.x >= 8.0);
    assert!(selection.width > 0.0);
    assert!(selection.height > 0.0);
    assert!(geometry.caret.is_none());
    frame.selection = None;
    let caret = note_geometry(&style, &frame, 250.0, 250.0).caret.unwrap();
    assert!(caret.x > selection.x);
    assert_eq!(caret.width, CARET_WIDTH);
    frame.selection = Some((2, 16));
    let multiline = note_geometry(&style, &frame, 250.0, 250.0);
    assert_eq!(multiline.selection.len(), 2);
    assert!(multiline.caret.is_none());
    frame.focused = false;
    let unfocused = note_geometry(&style, &frame, 250.0, 250.0);
    assert!(unfocused.caret.is_none());
}

#[test]
fn selection_rects_fill_the_symmetric_viewport_width() {
    let style = style();
    let text = "word ".repeat(120);
    let mut frame = input(&text);
    frame.selection = Some((0, text.chars().count()));
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert_eq!(geometry.viewport.x, style.padding);
    assert_eq!(
        geometry.card.right() - geometry.viewport.right(),
        style.padding
    );
    assert_eq!(
        geometry.card.bottom() - geometry.viewport.bottom(),
        style.padding
    );
    let first = geometry
        .selection
        .iter()
        .find(|rect| (rect.y - geometry.viewport.y).abs() < 0.01)
        .expect("first visual line selection");
    assert_eq!(first.x, geometry.viewport.x);
    assert_eq!(first.width, geometry.viewport.width);
}

#[test]
fn note_content_padding_is_even_and_clips_rounded_inner_viewport() {
    let style = style();
    let text = "word ".repeat(120);
    let mut selected = input(&text);
    selected.focused = false;
    selected.selection = Some((0, text.chars().count()));
    let mut plain = selected.clone();
    plain.selection = None;
    let geometry = note_geometry(&style, &selected, 250.0, 250.0);
    let viewport = geometry.viewport;
    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let selected_surface = render_note_surface(&style, &selected, target).unwrap();
    let plain_surface = render_note_surface(&style, &plain, target).unwrap();
    let pixel = |surface: &ImageSurface, x: usize, y: usize| {
        let stride = surface.stride() as usize;
        let mut bytes = [0u8; 4];
        surface
            .with_data(|data| {
                let offset = y * stride + x * 4;
                bytes.copy_from_slice(&data[offset..offset + 4]);
            })
            .unwrap();
        bytes
    };
    let left = viewport.x as usize;
    let right = (viewport.right() - 1.0).ceil() as usize;
    let top = viewport.y as usize;
    let bottom = (viewport.bottom() - 1.0).ceil() as usize;
    let mid_x = (viewport.x + viewport.width / 2.0).floor() as usize;
    let mid_y = (viewport.y + viewport.height / 2.0).floor() as usize;
    for (x, y) in [(left, mid_y), (right, mid_y), (mid_x, top), (mid_x, bottom)] {
        assert_ne!(
            pixel(&selected_surface, x, y),
            pixel(&plain_surface, x, y),
            "content missing at {x},{y}"
        );
    }
    for (x, y) in [
        (left - 1, mid_y),
        (right + 1, mid_y),
        (mid_x, top - 1),
        (mid_x, bottom + 1),
    ] {
        assert_eq!(
            pixel(&selected_surface, x, y),
            pixel(&plain_surface, x, y),
            "padding mismatch at {x},{y}"
        );
    }
    let radius = content_clip_radius(&style);
    assert!(radius > 0.0);
    let inside_offset = (radius / 2.0).floor() as usize;
    for (corner_x, corner_y, ax, ay) in [
        (left, top, left + inside_offset, top + inside_offset),
        (right, top, right - inside_offset, top + inside_offset),
        (left, bottom, left + inside_offset, bottom - inside_offset),
        (right, bottom, right - inside_offset, bottom - inside_offset),
    ] {
        assert_eq!(
            pixel(&selected_surface, corner_x, corner_y),
            pixel(&plain_surface, corner_x, corner_y),
            "square corner leaked at {corner_x},{corner_y}"
        );
        assert_ne!(
            pixel(&selected_surface, ax, ay),
            pixel(&plain_surface, ax, ay),
            "inner corner should stay filled at {ax},{ay}"
        );
    }
}

#[test]
fn restoring_gate_hides_background_text_and_caret() {
    let style = style();
    let mut frame = input("hello");
    frame.restoring = true;
    frame.pad_opacity = 0.0;
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert!(geometry.frost.is_none());
    assert_eq!(geometry.pad_opacity, 0.0);
    assert!(geometry.caret.is_none());
    assert!(geometry.selection.is_empty());
    assert_eq!(geometry.viewport.x, style.padding);
    assert_eq!(
        geometry.card.right() - geometry.viewport.right(),
        style.padding
    );
    assert!(geometry.scrollbar_track.x >= geometry.viewport.right());
    assert!(geometry.scrollbar_track.right() <= geometry.card.right());
}

#[test]
fn notes_padding_is_symmetric_and_scrollbar_occupies_right_gutter_only() {
    for padding in [2.0, 8.0, 16.0] {
        let mut style = style();
        style.padding = padding;
        let long = "line\n".repeat(40);
        let mut frame = input(&long);
        frame.selection = Some((0, 4));
        let plain = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(plain.viewport.x, padding);
        assert_eq!(plain.card.right() - plain.viewport.right(), padding);
        assert_eq!(plain.pad.x, padding);
        assert_eq!(plain.card.right() - plain.pad.right(), padding);
        assert_eq!(plain.scrollbar_track.width, SCROLLBAR_WIDTH);
        assert!(plain.scrollbar_track.x >= plain.viewport.right());
        assert!(plain.scrollbar_track.right() <= plain.card.right());
        assert_eq!(plain.scrollbar_track.y, padding);
        assert_eq!(
            plain.card.bottom() - plain.scrollbar_track.bottom(),
            padding
        );
        assert!(!plain.scrollbar_visible);

        frame.scroll_indicator_visible = true;
        let shown = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(shown.scrollbar_visible);
        assert_eq!(shown.viewport, plain.viewport);
        assert_eq!(shown.pad, plain.pad);
        assert_eq!(shown.selection, plain.selection);
        assert_eq!(shown.caret, plain.caret);
        assert_eq!(shown.content_height, plain.content_height);
        assert_eq!(shown.line_count, plain.line_count);
        assert!(shown.scrollbar_track.x >= shown.viewport.right());
        assert!(shown.scrollbar_track.right() <= shown.card.right());

        let mut restoring = frame.clone();
        restoring.restoring = true;
        let hidden = note_geometry(&style, &restoring, 250.0, 250.0);
        assert_eq!(hidden.viewport.x, padding);
        assert_eq!(hidden.card.right() - hidden.viewport.right(), padding);
        assert!(hidden.scrollbar_track.x >= hidden.viewport.right());
        assert!(hidden.scrollbar_track.right() <= hidden.card.right());
        assert!(!hidden.scrollbar_visible);
    }
}

#[test]
fn render_png_is_deterministic_and_restoring_paints_card_without_content() {
    let style = style();
    let target = RenderTarget::new(250.0, 250.0, 2.0);
    let frame = input("hello");
    let first = render_note_png(&style, &frame, target).unwrap();
    let second = render_note_png(&style, &frame, target).unwrap();
    assert_eq!(first, second);
    assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));

    let surface = HeadlessSurface::render(target, |canvas| {
        render_note(canvas, &style, &frame, 250.0, 250.0);
    })
    .unwrap();
    // Centre of the card carries the translucent card fill.
    let stride = surface.stride();
    let mut centre = (0, 0, 0, 0);
    let mut corner_alpha = 255;
    surface
        .with_data(|data| {
            let offset = (250 * stride + 250 * 4) as usize;
            centre = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
            corner_alpha = data[3];
        })
        .unwrap();
    assert!(centre.3 > 0);
    assert!((i32::from(centre.3) - 128).abs() <= 2);
    // Rounded corner remains transparent.
    assert_eq!(corner_alpha, 0);
    // Text ink differs from the plain card inside the viewport.
    let mut has_text = false;
    surface
        .with_data(|data| {
            for y in 16..100 {
                for x in 16..200 {
                    let offset = (y * stride + x * 4) as usize;
                    if data[offset + 3] > 140 {
                        has_text = true;
                    }
                }
            }
        })
        .unwrap();
    assert!(has_text);

    let mut restoring = frame.clone();
    restoring.restoring = true;
    restoring.pad_opacity = 0.0;
    let restoring_surface = HeadlessSurface::render(target, |canvas| {
        render_note(canvas, &style, &restoring, 250.0, 250.0);
    })
    .unwrap();
    let mut restoring_centre = (0u8, 0u8, 0u8, 0u8);
    let mut restoring_max_alpha = 0u8;
    let restoring_stride = restoring_surface.stride();
    restoring_surface
        .with_data(|data| {
            let offset = (250 * restoring_stride + 250 * 4) as usize;
            restoring_centre = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
            for y in 0..250 {
                for x in 0..250 {
                    let alpha = data[(y * restoring_stride + x * 4) as usize + 3];
                    restoring_max_alpha = restoring_max_alpha.max(alpha);
                }
            }
        })
        .unwrap();
    assert_eq!(restoring_centre, centre);
    assert!(restoring_centre.3 >= 126);
    assert!(
        restoring_max_alpha <= 132,
        "restoring frame painted content above card fill"
    );
}

#[test]
fn restoring_frame_paints_themed_dark_card_before_huge_content() {
    let mut style = style();
    style.card = Paint::from_rgb8(28, 46, 64, 0.5);
    style.panel_radius = 12.0;
    let mut frame = input(&"line\n".repeat(2000));
    frame.restoring = true;
    frame.pad_opacity = 0.0;
    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let plain = render_note_surface(&style, &input(""), target).unwrap();
    let restoring = render_note_surface(&style, &frame, target).unwrap();
    let pixel = |surface: &ImageSurface, x: usize, y: usize| {
        let stride = surface.stride() as usize;
        let mut bytes = [0u8; 4];
        surface
            .with_data(|data| {
                let offset = y * stride + x * 4;
                bytes.copy_from_slice(&data[offset..offset + 4]);
            })
            .unwrap();
        bytes
    };
    let expected = pixel(&plain, 125, 125);
    let got = pixel(&restoring, 125, 125);
    assert_eq!(got, expected);
    assert!(got[3] >= 126);
    assert!(got[0] < 80 && got[1] < 80 && got[2] < 80);
    for (x, y) in [(0, 0), (249, 0), (0, 249), (249, 249)] {
        assert_eq!(pixel(&restoring, x, y)[3], 0, "rounded corner {x},{y}");
    }
    let mut max_alpha = 0u8;
    let stride = restoring.stride() as usize;
    restoring
        .with_data(|data| {
            for y in 0..250 {
                for x in 0..250 {
                    max_alpha = max_alpha.max(data[y * stride + x * 4 + 3]);
                }
            }
        })
        .unwrap();
    assert!(
        max_alpha <= 132,
        "content painted before reveal: {max_alpha}"
    );

    frame.restoring = false;
    frame.pad_opacity = 1.0;
    let loaded = render_note_surface(&style, &frame, target).unwrap();
    let mut loaded_max_alpha = 0u8;
    loaded
        .with_data(|data| {
            for y in 0..250 {
                for x in 0..250 {
                    loaded_max_alpha = loaded_max_alpha.max(data[y * stride + x * 4 + 3]);
                }
            }
        })
        .unwrap();
    assert!(loaded_max_alpha > 140, "loaded content missing");
}

#[test]
fn empty_note_has_caret_line_height_and_card_tokens_land_in_pixels() {
    let mut style = style();
    style.card = Paint::from_rgb8(255, 0, 0, 0.25);
    let frame = input("");
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert_eq!(geometry.content_height, geometry.line_height);
    let caret = geometry.caret.unwrap();
    assert_eq!(caret.x, 8.0);
    assert_eq!(caret.y, 8.0);
    assert!(caret.height > 0.0);
    assert_eq!(geometry.line_count, 1);

    let target = RenderTarget::new(250.0, 250.0, 2.0);
    let surface = HeadlessSurface::render(target, |canvas| {
        render_note(canvas, &style, &frame, 250.0, 250.0);
    })
    .unwrap();
    let stride = surface.stride();
    let mut centre = (0, 0, 0, 0);
    surface
        .with_data(|data| {
            let offset = (250 * stride + 250 * 4) as usize;
            centre = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
        })
        .unwrap();
    assert!((i32::from(centre.3) - 64).abs() <= 2);
    assert!((i32::from(centre.0) - 64).abs() <= 2);
    assert!(centre.1 <= 1 && centre.2 <= 1);
}

#[test]
fn scrolled_selection_and_revealed_states_render_distinct_deterministic_pngs() {
    let style = style();
    let target = RenderTarget::new(250.0, 250.0, 2.0);
    let mut top = input(&"line\n".repeat(40));
    let top_bytes = render_note_png(&style, &top, target).unwrap();
    top.scroll_offset = 40.0;
    let scrolled_bytes = render_note_png(&style, &top, target).unwrap();
    assert_ne!(top_bytes, scrolled_bytes);
    assert_eq!(
        scrolled_bytes,
        render_note_png(&style, &top, target).unwrap()
    );
    top.scroll_offset = 0.0;
    top.selection = Some((0, 12));
    let selected_bytes = render_note_png(&style, &top, target).unwrap();
    assert_ne!(top_bytes, selected_bytes);
    let mut gated = top.clone();
    gated.restoring = true;
    gated.pad_opacity = 0.0;
    let gated_bytes = render_note_png(&style, &gated, target).unwrap();
    let mut revealed = gated.clone();
    revealed.restoring = false;
    revealed.pad_opacity = 1.0;
    let revealed_bytes = render_note_png(&style, &revealed, target).unwrap();
    assert_ne!(gated_bytes, revealed_bytes);
}

#[test]
fn overlay_scrollbar_is_hidden_at_rest_and_shows_thin_strip() {
    let style = style();
    let long = "line\n".repeat(80);
    let mut frame = input(&long);
    let rest = note_geometry(&style, &frame, 250.0, 250.0);
    assert!(rest.max_scroll > 0.0);
    assert!(!rest.scrollbar_visible);
    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let plain = render_note_surface(&style, &frame, target).unwrap();

    frame.scroll_indicator_visible = true;
    let shown = note_geometry(&style, &frame, 250.0, 250.0);
    assert!(shown.scrollbar_visible);
    let scrolled = render_note_surface(&style, &frame, target).unwrap();

    let viewport = notes_scrollbar_viewport(&style, 250.0, 250.0);
    let spec = ScrollbarSpec::notes();
    assert_eq!(spec.thin_width, SCROLLBAR_WIDTH);
    assert_eq!(spec.metrics(0.0), spec.metrics(1.0));
    let mut shared = Scrollbar::new(spec);
    shared.note_activity(0.0);
    let state = ScrollState {
        offset: shown.scroll,
        content: shown.content_height,
        viewport: shown.viewport.height,
    };
    let layout = shared.layout(viewport, &state).unwrap();
    assert_eq!(shown.scrollbar_track, layout.track);
    assert_eq!(shown.scrollbar_visible, shared.is_visible(viewport, &state));
    let thumb = layout.thumb;
    assert_eq!(thumb.x, 245.0);
    assert_eq!(thumb.width, 2.0);
    assert!(thumb.height >= 12.0);
    assert_eq!(shown.viewport, rest.viewport);
    assert_eq!(shown.viewport.x, style.padding);
    assert_eq!(shown.card.right() - shown.viewport.right(), style.padding);
    assert!(shown.scrollbar_track.x >= shown.viewport.right());
    assert!(shown.scrollbar_track.right() <= shown.card.right());
    assert_eq!(shown.caret, rest.caret);
    assert_eq!(shown.content_height, rest.content_height);

    let mut hovered = shared.clone();
    hovered.set_pointer(true, true, 0.0);
    hovered.tick(160.0);
    let hover_layout = hovered
        .layout(
            viewport,
            &ScrollState {
                offset: shown.scroll,
                content: shown.content_height,
                viewport: shown.viewport.height,
            },
        )
        .unwrap();
    assert_eq!(hover_layout.width, thumb.width);
    assert_eq!(hover_layout.thumb, thumb);

    let pixel = |surface: &ImageSurface, x: usize, y: usize| {
        let stride = surface.stride() as usize;
        let mut bytes = [0u8; 4];
        surface
            .with_data(|data| {
                let offset = y * stride + x * 4;
                bytes.copy_from_slice(&data[offset..offset + 4]);
            })
            .unwrap();
        bytes
    };
    let sample_y = (thumb.y + thumb.height / 2.0).floor() as usize;
    for x in 232..245 {
        assert_eq!(
            pixel(&scrolled, x, sample_y),
            pixel(&plain, x, sample_y),
            "scrollbar painted outside right gutter at x={x}"
        );
    }
    for x in 247..250 {
        assert_eq!(
            pixel(&scrolled, x, sample_y),
            pixel(&plain, x, sample_y),
            "wider cue/track painted at x={x}"
        );
    }
    assert_ne!(
        pixel(&scrolled, 245, sample_y),
        pixel(&plain, 245, sample_y),
        "thin strip thumb missing in right gutter"
    );

    let mut padded = style.clone();
    padded.padding = 16.0;
    let mut padded_frame = input(&long);
    padded_frame.scroll_indicator_visible = true;
    let padded_geometry = note_geometry(&padded, &padded_frame, 250.0, 250.0);
    assert_eq!(
        padded_geometry.scrollbar_track,
        Rect::new(241.0, 16.0, 2.0, 218.0)
    );
    assert_eq!(padded_geometry.viewport.x, 16.0);
    assert_eq!(
        padded_geometry.card.right() - padded_geometry.viewport.right(),
        16.0
    );
    assert!(padded_geometry.scrollbar_track.x >= padded_geometry.viewport.right());
    assert!(padded_geometry.scrollbar_track.right() <= padded_geometry.card.right());
    let plain_again =
        render_note_png(&style, &input(&long), RenderTarget::new(250.0, 250.0, 2.0)).unwrap();
    assert_eq!(
        plain_again,
        render_note_png(&style, &input(&long), RenderTarget::new(250.0, 250.0, 2.0)).unwrap()
    );
}

#[test]
fn click_at_end_of_text_places_caret_after_last_character() {
    let style = style();
    assert_eq!(
        caret_index_for_point(&style, "hello", 250.0, 250.0, 0.0, 200.0, 15.0),
        Some(5)
    );
    assert_eq!(
        caret_index_for_point(&style, "abc\ndef", 250.0, 250.0, 0.0, 200.0, 45.0),
        Some(7)
    );
}

#[test]
fn unfocused_note_draws_no_caret_line() {
    let style = style();
    let mut frame = input("");
    frame.focused = false;
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert!(geometry.caret.is_none());
    assert_eq!(geometry.caret_opacity, 0.0);
    let unfocused = render_note_png(&style, &frame, RenderTarget::new(250.0, 250.0, 1.0)).unwrap();
    frame.focused = true;
    let focused = render_note_png(&style, &frame, RenderTarget::new(250.0, 250.0, 1.0)).unwrap();
    assert_ne!(focused, unfocused);
}

#[test]
fn click_mapping_clamps_scroll_after_content_shrinks() {
    let style = style();
    let text = "alpha\nbeta\ngamma";
    let clamped = clamp_scroll_offset(&style, text, 250.0, 250.0, 9999.0);
    assert_eq!(clamped, 0.0);
    let mut frame = input(text);
    frame.cursor = 6;
    let caret = note_geometry(&style, &frame, 250.0, 250.0).caret.unwrap();
    assert_eq!(
        caret_index_for_point(
            &style,
            text,
            250.0,
            250.0,
            clamped,
            caret.x,
            caret.y + caret.height / 2.0,
        ),
        Some(6)
    );
}

#[test]
fn visual_up_down_moves_across_wrapped_rows_and_keeps_column() {
    let style = style();
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";
    let down = visual_caret_move(&style, text, 0, 250.0, 250.0, false).unwrap();
    assert!(down > 0);
    assert_eq!(
        visual_caret_move(&style, text, down, 250.0, 250.0, true),
        Some(0)
    );
    let start = 10usize.min(text.chars().count());
    let moved = visual_caret_move(&style, text, start, 250.0, 250.0, false).unwrap();
    assert_ne!(moved, start);
    let mut first = input(text);
    first.cursor = start;
    let mut second = input(text);
    second.cursor = moved;
    let first_caret = note_geometry(&style, &first, 250.0, 250.0).caret.unwrap();
    let second_caret = note_geometry(&style, &second, 250.0, 250.0).caret.unwrap();
    assert!(second_caret.y > first_caret.y);
    assert!((first_caret.x - second_caret.x).abs() < 12.0);
}

#[test]
fn visual_up_at_first_line_moves_to_line_start_including_wrapped_rows() {
    let style = style();
    let text = "alpha\nbeta gamma";
    assert_eq!(
        visual_caret_move(&style, text, 2, 250.0, 250.0, true),
        Some(0)
    );
    assert_eq!(
        visual_caret_move(&style, text, 0, 250.0, 250.0, true),
        Some(0)
    );
    let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau omega";
    let second_row = visual_caret_move(&style, long, 0, 250.0, 250.0, false).unwrap();
    assert!(second_row > 0);
    let first_row = visual_caret_move(&style, long, second_row, 250.0, 250.0, true).unwrap();
    assert!(first_row < second_row);
    assert_eq!(
        visual_caret_move(&style, long, first_row, 250.0, 250.0, true),
        Some(0)
    );
}

#[test]
fn hidden_list_marker_caret_at_line_start_renders_left_of_bullet() {
    let style = style();
    let mut start = input("- item");
    start.cursor = 0;
    let start_caret = note_geometry(&style, &start, 250.0, 250.0).caret.unwrap();
    let mut content = input("- item");
    content.cursor = 2;
    let content_caret = note_geometry(&style, &content, 250.0, 250.0).caret.unwrap();
    assert_eq!(start_caret.x, 8.0);
    assert!(start_caret.x < content_caret.x);

    let mut quote = input("> quoted");
    quote.cursor = 0;
    assert_eq!(
        note_geometry(&style, &quote, 250.0, 250.0).caret.unwrap().x,
        8.0
    );
    let mut checkbox = input("- [ ] task");
    checkbox.cursor = 0;
    assert_eq!(
        note_geometry(&style, &checkbox, 250.0, 250.0)
            .caret
            .unwrap()
            .x,
        8.0
    );
}

#[test]
fn vertical_move_reaches_line_start_left_of_hidden_list_marker() {
    let style = style();
    let text = "- item\nplain";
    assert_eq!(
        visual_caret_move(&style, text, 0, 250.0, 250.0, false),
        Some(7)
    );
    assert_eq!(
        visual_caret_move(&style, text, 7, 250.0, 250.0, true),
        Some(0)
    );
}

#[test]
fn visual_down_at_last_line_moves_to_line_end_including_wrapped_rows() {
    let style = style();
    let text = "alpha\nbeta gamma";
    assert_eq!(
        visual_caret_move(&style, text, 7, 250.0, 250.0, false),
        Some(text.chars().count())
    );
    let last_line_start = 6;
    assert_eq!(
        visual_caret_move(&style, text, last_line_start, 250.0, 250.0, false),
        Some(text.chars().count())
    );
    assert_eq!(
        visual_caret_move(&style, text, text.chars().count(), 250.0, 250.0, false),
        Some(text.chars().count())
    );
    let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau omega";
    let last = long.chars().count();
    let on_last_row = (0..last)
        .rev()
        .find(|cursor| visual_caret_move(&style, long, *cursor, 250.0, 250.0, false) == Some(last));
    assert!(on_last_row.is_some());
    assert_eq!(
        visual_caret_move(&style, long, 3, 250.0, 250.0, false)
            .and_then(|down| visual_caret_move(&style, long, down, 250.0, 250.0, true)),
        Some(3)
    );
}

#[test]
fn reveal_caret_scrolls_caret_into_viewport() {
    let style = style();
    let text = (0..80)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let cursor = text.chars().count();
    let scroll = reveal_caret_offset(&style, &text, cursor, 250.0, 250.0, 0.0);
    assert!(scroll > 0.0);
    let mut frame = input(&text);
    frame.cursor = cursor;
    frame.scroll_offset = scroll;
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    let caret = geometry.caret.unwrap();
    assert!(caret.y >= geometry.viewport.y - 0.01);
    assert!(caret.y + caret.height <= geometry.viewport.bottom() + 1.0);
    assert_eq!(
        reveal_caret_offset(&style, &text, cursor, 250.0, 250.0, scroll),
        scroll
    );
}

#[test]
fn typography_tokens_change_line_metrics() {
    let mut base = style();
    let frame = input("typography");
    let normal = note_geometry(&base, &frame, 250.0, 250.0);
    base.font_size = 24.0;
    let large = note_geometry(&base, &frame, 250.0, 250.0);
    assert!(large.line_height > normal.line_height);
    base.font_size = 16.0;
    base.padding = 16.0;
    let padded = note_geometry(&base, &frame, 250.0, 250.0);
    assert_eq!(padded.viewport.x, 16.0);
    assert_eq!(padded.viewport.width, 218.0);
}

fn fixture_png(width: i32, height: i32) -> Vec<u8> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).unwrap();
    {
        let context = cairo::Context::new(&surface).unwrap();
        context.set_source_rgb(1.0, 0.0, 0.0);
        let _ = context.paint();
    }
    surface.flush();
    let mut bytes = Vec::new();
    surface.write_to_png(&mut bytes).unwrap();
    bytes
}

fn image_note_fixture(name: &str, width: i32, height: i32) -> (PathBuf, String, usize, usize) {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-notes-render-image-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let note = dir.join("note.md");
    std::fs::write(&note, "").unwrap();
    let asset = images::save_image_asset(&note, &fixture_png(width, height)).unwrap();
    let markdown = images::image_markdown("pic", &asset.relative_link);
    let text = format!("head\n{markdown}\ntail");
    let start = 5usize;
    let end = start + markdown.chars().count();
    (note, text, start, end)
}

#[test]
fn image_block_layout_paints_fits_width_and_missing_falls_back() {
    let style = style();
    let (note, text, start, end) = image_note_fixture("layout", 100, 50);
    let mut frame = input(&text);
    frame.note_path = Some(note.clone());
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert_eq!(geometry.line_count, 3);
    assert!(geometry.content_height > geometry.line_height * 3.0);
    frame.selection = Some((start, end));
    let selected = note_geometry(&style, &frame, 250.0, 250.0);
    assert_eq!(selected.selection.len(), 1);
    assert!((selected.selection[0].width - 100.0).abs() < 0.01);
    assert!((selected.selection[0].height - 58.0).abs() < 0.01);
    let hit_y = selected.selection[0].y + selected.selection[0].height / 2.0;
    assert_eq!(
        hit_test_point_in(
            &style,
            &text,
            Some(note.as_path()),
            HitTestQuery {
                width: 250.0,

                height: 250.0,

                scroll_offset: 0.0,

                x: 20.0,

                y: hit_y,
            },
        ),
        Some(NoteHit::Image { start, end })
    );

    frame.selection = None;
    frame.cursor = start;
    let before = note_geometry(&style, &frame, 250.0, 250.0).caret.unwrap();
    assert_eq!(before.x, selected.viewport.x);
    frame.cursor = end;
    let after = note_geometry(&style, &frame, 250.0, 250.0).caret.unwrap();
    assert!((after.x - (selected.viewport.x + 100.0)).abs() < 0.01);

    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let first = render_note_png(&style, &frame, target).unwrap();
    let second = render_note_png(&style, &frame, target).unwrap();
    assert_eq!(first, second);
    let mut surface = render_note_surface(&style, &frame, target).unwrap();
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    let sample_x = (selected.viewport.x + 10.0) as usize;
    let sample_y = hit_y as usize;
    let offset = sample_y * stride + sample_x * 4;
    assert!(data[offset + 2] > 200, "image paint missing at sample");

    let missing = "![pic](gone.png)";
    let mut missing_frame = input(missing);
    missing_frame.note_path = Some(note.clone());
    let mut plain_frame = input(missing);
    plain_frame.note_path = None;
    assert_eq!(
        render_note_png(&style, &missing_frame, target).unwrap(),
        render_note_png(&style, &plain_frame, target).unwrap()
    );

    let wide = style.clone();
    let (wide_note, wide_text, wide_start, wide_end) = image_note_fixture("wide", 400, 100);
    let mut wide_frame = input(&wide_text);
    wide_frame.note_path = Some(wide_note.clone());
    wide_frame.selection = Some((wide_start, wide_end));
    let wide_geometry = note_geometry(&wide, &wide_frame, 250.0, 250.0);
    assert!((wide_geometry.selection[0].width - 234.0).abs() < 0.01);
    assert!((wide_geometry.selection[0].height - 66.5).abs() < 0.01);
    let _ = std::fs::remove_dir_all(note.parent().unwrap());
    let _ = std::fs::remove_dir_all(wide_note.parent().unwrap());
}

#[test]
fn image_block_vertical_scroll_reveal_and_visual_navigation() {
    let style = style();
    let (note, text, start, end) = image_note_fixture("scroll", 100, 400);
    let mut frame = input(&text);
    frame.note_path = Some(note.clone());
    let geometry = note_geometry(&style, &frame, 250.0, 250.0);
    assert!(geometry.max_scroll > 0.0);
    let tail_start = end + 1;
    assert_eq!(
        visual_caret_move_in(&style, &text, Some(note.as_path()), 4, 250.0, 250.0, false,),
        Some(start)
    );
    assert_eq!(
        visual_caret_move_in(
            &style,
            &text,
            Some(note.as_path()),
            end,
            250.0,
            250.0,
            false,
        ),
        Some(tail_start)
    );
    let scroll = reveal_caret_offset_in(
        &style,
        &text,
        Some(note.as_path()),
        text.chars().count(),
        250.0,
        250.0,
        0.0,
    );
    assert!(scroll > 0.0);
    assert_eq!(
        clamp_scroll_offset_in(&style, &text, Some(note.as_path()), 250.0, 250.0, 10_000.0,),
        geometry.max_scroll
    );
    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let top = render_note_png(&style, &frame, target).unwrap();
    frame.scroll_offset = scroll;
    let scrolled = render_note_png(&style, &frame, target).unwrap();
    assert_ne!(top, scrolled);
    let _ = std::fs::remove_dir_all(note.parent().unwrap());
}

#[test]
fn huge_binary_like_line_layout_and_scroll_stay_bounded() {
    let style = style();
    let junk: String = "\u{FFFD}".repeat(80_000);
    let clipped = bounded_layout_line(&junk);
    assert!(clipped.ends_with('…'));
    assert!(clipped.len() <= MAX_LAYOUT_LINE_BYTES + '…'.len_utf8());
    assert_eq!(bounded_layout_line("normal line"), "normal line");

    let mut frame = input(&junk);
    frame.cursor = junk.chars().count();
    let geometry = note_geometry(&style, &frame, 600.0, 300.0);
    assert!(
        geometry.line_count <= 100,
        "line_count: {}",
        geometry.line_count
    );
    assert!(geometry.content_height < 4000.0);
    assert!(frame.cursor > 0);
    assert!(geometry.caret.is_some());

    frame.selection = Some((0, junk.chars().count()));
    let selected = note_geometry(&style, &frame, 600.0, 300.0);
    assert!(!selected.selection.is_empty());
    frame.selection = None;
    frame.scroll_offset = 1_000_000.0;
    let clamped = note_geometry(&style, &frame, 600.0, 300.0);
    assert!(clamped.scroll <= clamped.max_scroll);

    let bytes = render_note_png(&style, &frame, RenderTarget::new(600.0, 300.0, 1.0)).unwrap();
    assert!(!bytes.is_empty());

    let dir = std::env::temp_dir().join(format!(
        "tinshell-notes-render-huge-line-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let note = dir.join("note.md");
    std::fs::write(&note, "").unwrap();
    let asset = images::save_image_asset(&note, &fixture_png(4, 4)).unwrap();
    let markdown = images::image_markdown("pic", &asset.relative_link);
    let mut mixed = input(&format!("{markdown}\n{junk}"));
    mixed.note_path = Some(note.clone());
    let mixed_geometry = note_geometry(&style, &mixed, 600.0, 300.0);
    assert!(
        mixed_geometry.line_count <= 102,
        "line_count: {}",
        mixed_geometry.line_count
    );
    let mixed_bytes =
        render_note_png(&style, &mixed, RenderTarget::new(600.0, 300.0, 1.0)).unwrap();
    assert!(!mixed_bytes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn large_note_cache_reuses_layouts_evicts_offscreen_and_reuses_measures() {
    let style = style();
    let text: String = (0..3000)
        .map(|index| format!("line {index} sample body text for wrapping measurement"))
        .collect::<Vec<_>>()
        .join("\n");
    let target = RenderTarget::new(600.0, 400.0, 1.0);
    let frame = render_frame(&text, 0.0, 1);
    let mut cache = NoteLayoutCache::default();
    let _ = HeadlessSurface::render(target, |canvas| {
        render_with_cache(canvas, &mut cache, &frame, &style, 600.0, 400.0);
    })
    .unwrap();
    let (lines, retained, builds_first, misses) = cache.test_stats();
    assert_eq!(lines, 3000);
    assert_eq!(misses, 3000);
    assert!(
        builds_first > 0 && builds_first < 200,
        "builds {builds_first}"
    );
    assert!(retained > 0 && retained < 200, "retained {retained}");

    let _ = HeadlessSurface::render(target, |canvas| {
        render_with_cache(canvas, &mut cache, &frame, &style, 600.0, 400.0);
    })
    .unwrap();
    let (_, retained_repeat, builds_repeat, misses_repeat) = cache.test_stats();
    assert_eq!(builds_repeat, builds_first);
    assert_eq!(retained_repeat, retained);
    assert_eq!(misses_repeat, misses);

    let scrolled = render_frame(&text, 30_000.0, 1);
    let _ = HeadlessSurface::render(target, |canvas| {
        render_with_cache(canvas, &mut cache, &scrolled, &style, 600.0, 400.0);
    })
    .unwrap();
    let (_, retained_scrolled, builds_scrolled, misses_scrolled) = cache.test_stats();
    assert_eq!(misses_scrolled, misses);
    assert!(builds_scrolled > builds_repeat);
    assert!(
        builds_scrolled - builds_repeat < 200,
        "scroll rebuilt too many layouts"
    );
    assert!(retained_scrolled < 200, "retained {retained_scrolled}");

    let old_line = "line 1500 sample body text for wrapping measurement";
    let new_line = "line 1500 SAMPLE body text for wrapping measurement";
    let edited = text.replacen(old_line, new_line, 1);
    let start_char = text.find(old_line).expect("old line offset");
    let mut edited_frame = render_frame(&edited, 30_000.0, 2);
    edited_frame.edit = Some(NoteEdit {
        start_char,
        removed_chars: "sample".chars().count(),
        inserted_chars: "SAMPLE".chars().count(),
    });
    let geometry = geometry_with_cache(&mut cache, &edited_frame, &style, 600.0, 400.0);
    assert!(geometry.content_height > 0.0);
    let (edited_lines, retained_edited, _, edit_misses) = cache.test_stats();
    assert_eq!(edited_lines, 3000);
    assert!(edit_misses <= 2, "edit remeasured {edit_misses} lines");
    assert_eq!(
        cache.test_full_builds(),
        1,
        "incremental edit rebuilt model"
    );
    assert!(retained_edited < 200, "retained {retained_edited}");

    let line0_end = edited.find('\n').expect("first newline");
    let inserted = format!("{}\n{}", &edited[..line0_end], &edited[line0_end..]);
    let mut split_frame = render_frame(&inserted, 0.0, 3);
    split_frame.edit = Some(NoteEdit {
        start_char: line0_end,
        removed_chars: 0,
        inserted_chars: 1,
    });
    let split_geometry = geometry_with_cache(&mut cache, &split_frame, &style, 600.0, 400.0);
    assert!(split_geometry.content_height > geometry.content_height);
    assert_eq!(cache.test_stats().0, 3001);
    assert_eq!(cache.test_full_builds(), 1, "split edit rebuilt model");

    let merged = format!("{}{}", &inserted[..line0_end], &inserted[line0_end + 1..]);
    let mut merge_frame = render_frame(&merged, 0.0, 4);
    merge_frame.edit = Some(NoteEdit {
        start_char: line0_end,
        removed_chars: 1,
        inserted_chars: 0,
    });
    let merge_geometry = geometry_with_cache(&mut cache, &merge_frame, &style, 600.0, 400.0);
    assert!(merge_geometry.content_height > 0.0);
    assert_eq!(cache.test_stats().0, 3000);
    assert_eq!(cache.test_full_builds(), 1, "merge edit rebuilt model");
}

#[test]
fn markdown_projection_hides_and_reveals_without_rebuilding_note() {
    let style = style();
    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let mut cache = NoteLayoutCache::default();
    let hidden = render_frame("**bold** plain", 0.0, 1);
    let _ = HeadlessSurface::render(target, |canvas| {
        render_with_cache(canvas, &mut cache, &hidden, &style, 250.0, 250.0);
    })
    .unwrap();
    assert_eq!(
        cache.model.as_ref().unwrap().lines[0]
            .display
            .as_ref()
            .unwrap()
            .text,
        "bold plain"
    );
    let (_, _, builds_hidden, _) = cache.test_stats();
    let full_hidden = cache.test_full_builds();

    let mut revealed = render_frame("**bold** plain", 0.0, 1);
    revealed.cursor = 4;
    let geometry = geometry_with_cache(&mut cache, &revealed, &style, 250.0, 250.0);
    assert!(geometry.caret.is_some());
    assert_eq!(
        cache.model.as_ref().unwrap().lines[0]
            .display
            .as_ref()
            .unwrap()
            .text,
        "**bold** plain"
    );
    assert_eq!(cache.test_full_builds(), full_hidden, "reveal rebuilt note");
    assert!(
        cache.test_stats().2 > builds_hidden,
        "revealed layout not rebuilt"
    );

    let mut hidden_again = render_frame("**bold** plain", 0.0, 1);
    hidden_again.cursor = 8;
    let hidden_caret = geometry_with_cache(&mut cache, &hidden_again, &style, 250.0, 250.0)
        .caret
        .unwrap();
    assert_eq!(
        cache.model.as_ref().unwrap().lines[0]
            .display
            .as_ref()
            .unwrap()
            .text,
        "bold plain"
    );
    let at_zero = geometry_with_cache(
        &mut cache,
        &render_frame("**bold** plain", 0.0, 1),
        &style,
        250.0,
        250.0,
    )
    .caret
    .unwrap();
    assert!(hidden_caret.x > at_zero.x);

    let (good, _, _) = build_model("**foo**", &style, 234.0, None, None, 7, None);
    let (broken, _, _) = build_model("**foo*", &style, 234.0, None, None, 0, None);
    let good_display = good.lines[0].display.as_ref().unwrap();
    let broken_display = broken.lines[0].display.as_ref().unwrap();
    assert_eq!(good_display.text, "foo");
    assert_eq!(broken_display.text, "*foo");
    let italic_flags: Vec<bool> = broken_display
        .spans
        .iter()
        .map(|span| span.style.italic)
        .collect();
    assert!(italic_flags.contains(&true));
    assert_ne!(good.lines[0].layout_hash, broken.lines[0].layout_hash);
    let (_, hidden_hash) =
        line_projection_key(good_display, &good.lines[0].reveal, &good.lines[0].spec);
    let reveal_inside =
        ParsedLine::parse("**foo**", BlockContext::default()).reveal_for(0, 4, None);
    let (_, revealed_hash) = line_projection_key(good_display, &reveal_inside, &good.lines[0].spec);
    assert_ne!(hidden_hash, revealed_hash);
}

#[test]
fn markdown_blocks_project_and_paint_headings_lists_quotes_fences_and_checkboxes() {
    let style = style();
    let (model, _, _) = build_model(
        "# Heading\n- item\n> quote\n```\ncode\n```\n- [ ] task",
        &style,
        234.0,
        None,
        None,
        0,
        None,
    );
    assert_eq!(model.lines.len(), 7);
    assert!(model.lines[0].height > model.lines[1].height);
    assert_eq!(model.lines[0].display.as_ref().unwrap().text, "Heading");
    assert_eq!(model.lines[1].display.as_ref().unwrap().text, "item");
    assert!(model.lines[1].spec.indent > 0.0);
    assert_eq!(model.lines[1].spec.marker, LineMarker::Bullet);
    assert_eq!(model.lines[2].display.as_ref().unwrap().text, "quote");
    assert_eq!(
        model.lines[2].spec.marker,
        LineMarker::QuoteBar { level: 1 }
    );
    assert_eq!(model.lines[3].display.as_ref().unwrap().text, "");
    assert!(model.lines[3].spec.code);
    assert_eq!(model.lines[4].display.as_ref().unwrap().text, "code");
    assert!(model.lines[4].spec.code);
    assert_eq!(model.lines[6].display.as_ref().unwrap().text, "task");
    assert_eq!(
        model.lines[6].spec.marker,
        LineMarker::Checkbox { checked: false }
    );

    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let unchecked = input("- [ ] task");
    let checked = input("- [x] task");
    let unchecked_png = render_note_png(&style, &unchecked, target).unwrap();
    let checked_png = render_note_png(&style, &checked, target).unwrap();
    assert_ne!(unchecked_png, checked_png);
    let markdown = "# **Hello** *world*\n- item\n> quote\n```\n`code`\n```\n~~gone~~ [link](https://example.com)";
    let rendered = render_note_png(&style, &input(markdown), target).unwrap();
    assert_eq!(
        rendered,
        render_note_png(&style, &input(markdown), target).unwrap()
    );
    assert!(rendered.starts_with(&[0x89, b'P', b'N', b'G']));
}

#[test]
fn wrapped_checkbox_incremental_edits_match_full_rebuild_and_align_first_line() {
    let style = style();
    let width = 180.0;
    let height = 300.0;
    let base = "- [ ] long checklist label that wraps across several visual lines in a narrow viewport\nfollowing line";
    let toggled = base.replace("[ ]", "[x]");
    let mut cache = NoteLayoutCache::default();
    let frame = render_frame(base, 0.0, 1);
    let _ = geometry_with_cache(&mut cache, &frame, &style, width, height);
    let toggle = NoteEdit {
        start_char: 3,
        removed_chars: 1,
        inserted_chars: 1,
    };
    let mut toggle_frame = render_frame(&toggled, 0.0, 2);
    toggle_frame.edit = Some(toggle);
    let _ = geometry_with_cache(&mut cache, &toggle_frame, &style, width, height);
    assert_eq!(cache.test_full_builds(), 1, "checkbox toggle rebuilt");

    let mut fresh = NoteLayoutCache::default();
    let fresh_frame = render_frame(&toggled, 0.0, 1);
    let _ = geometry_with_cache(&mut fresh, &fresh_frame, &style, width, height);
    let incremental = cache.model.as_ref().unwrap();
    let full = fresh.model.as_ref().unwrap();
    assert_eq!(incremental.lines.len(), full.lines.len());
    for (left, right) in incremental.lines.iter().zip(&full.lines) {
        assert_eq!(left.top.to_bits(), right.top.to_bits());
        assert_eq!(left.height.to_bits(), right.height.to_bits());
        assert_eq!(
            left.first_line_height.to_bits(),
            right.first_line_height.to_bits()
        );
        assert_eq!(left.wrapped_lines, right.wrapped_lines);
    }
    let line = &incremental.lines[0];
    assert!(line.wrapped_lines > 1, "task label must wrap");
    let rect = checkbox_rect_for_line(line);
    assert!(rect.y >= line.top);
    assert!(
        rect.bottom() <= line.top + line.first_line_height + 0.01,
        "checkbox stays on first visual line: rect {rect:?} top {} first {} height {}",
        line.top,
        line.first_line_height,
        line.height
    );
    assert!(rect.y < line.top + line.height / 2.0 - 1.0);
    assert!(line.spec.indent >= line.spec.marker_x + CHECKBOX_SIZE);
    let viewport = notes_viewport(&style, width, height);
    let hit = hit_test_point_in(
        &style,
        &toggled,
        None,
        HitTestQuery {
            width,

            height,

            scroll_offset: 0.0,

            x: viewport.x + rect.x + rect.width / 2.0,

            y: viewport.y + rect.y + rect.height / 2.0,
        },
    );
    assert!(matches!(hit, Some(NoteHit::Checkbox { .. })));

    let marker = toggled.find("checklist").unwrap() + "checklist".chars().count();
    let typed = format!("{} extended{}", &toggled[..marker], &toggled[marker..]);
    let insert_chars = " extended".chars().count();
    let mut typed_frame = render_frame(&typed, 0.0, 3);
    typed_frame.edit = Some(NoteEdit {
        start_char: toggled[..marker].chars().count(),
        removed_chars: 0,
        inserted_chars: insert_chars,
    });
    let _ = geometry_with_cache(&mut cache, &typed_frame, &style, width, height);
    assert_eq!(cache.test_full_builds(), 1, "typed edit rebuilt");
    let mut typed_fresh = NoteLayoutCache::default();
    let typed_fresh_frame = render_frame(&typed, 0.0, 1);
    let _ = geometry_with_cache(&mut typed_fresh, &typed_fresh_frame, &style, width, height);
    let incremental = cache.model.as_ref().unwrap();
    let full = typed_fresh.model.as_ref().unwrap();
    assert_eq!(incremental.lines.len(), full.lines.len());
    for (left, right) in incremental.lines.iter().zip(&full.lines) {
        assert_eq!(left.top.to_bits(), right.top.to_bits());
        assert_eq!(left.height.to_bits(), right.height.to_bits());
        assert_eq!(left.wrapped_lines, right.wrapped_lines);
    }
}

#[test]
fn checkbox_toggle_keeps_following_line_top_matching_full_rebuild() {
    let style = style();
    let base = "- [ ] task\nfollower";
    let toggled = "- [x] task\nfollower";
    let mut cache = NoteLayoutCache::default();
    let frame = render_frame(base, 0.0, 1);
    let _ = geometry_with_cache(&mut cache, &frame, &style, 250.0, 250.0);
    let old = cache.model.as_ref().unwrap().lines[0].height;
    assert!(
        old.fract() > 0.05,
        "test needs fractional line height: {old}"
    );
    let mut edit = render_frame(toggled, 0.0, 2);
    edit.edit = Some(NoteEdit {
        start_char: 3,
        removed_chars: 1,
        inserted_chars: 1,
    });
    let _ = geometry_with_cache(&mut cache, &edit, &style, 250.0, 250.0);
    assert_eq!(cache.test_full_builds(), 1);
    let incremental = cache.model.as_ref().unwrap();
    let mut fresh = NoteLayoutCache::default();
    let fresh_frame = render_frame(toggled, 0.0, 1);
    let _ = geometry_with_cache(&mut fresh, &fresh_frame, &style, 250.0, 250.0);
    let full = fresh.model.as_ref().unwrap();
    assert_eq!(
        incremental.lines[1].top.to_bits(),
        full.lines[1].top.to_bits()
    );
}

#[test]
fn checkbox_left_stroke_is_not_clipped_at_viewport_edge() {
    let style = style();
    let mut cache = NoteLayoutCache::default();
    let frame = render_frame("- [ ] task", 0.0, 1);
    let surface = HeadlessSurface::render(RenderTarget::new(250.0, 120.0, 1.0), |canvas| {
        render_with_cache(canvas, &mut cache, &frame, &style, 250.0, 120.0);
    })
    .unwrap();
    let line = &cache.model.as_ref().unwrap().lines[0];
    let rect = checkbox_rect_for_line(line);
    let viewport = notes_viewport(&style, 250.0, 120.0);
    let x = (viewport.x + rect.x).floor() as i32 - 1;
    let y = (viewport.y + rect.y + rect.height / 2.0).floor() as i32;
    let mut alpha = 0u8;
    let stride = surface.stride() as usize;
    surface.flush();
    surface
        .with_data(|data| {
            alpha = data[y.max(0) as usize * stride + x.max(0) as usize * 4 + 3];
        })
        .unwrap();
    assert!(
        alpha > 0,
        "left checkbox stroke clipped at x={x}, alpha={alpha}"
    );
}

#[test]
fn markdown_checkbox_and_link_hit_regions_map_back_to_raw_indices() {
    let style = style();
    let text = "- [ ] task";
    let (model, _, _) = build_model(text, &style, 234.0, None, None, 8, None);
    let line = &model.lines[0];
    let rect = checkbox_rect_for_line(line);
    let viewport = notes_viewport(&style, 250.0, 250.0);
    let hit = hit_test_point_in(
        &style,
        text,
        None,
        HitTestQuery {
            width: 250.0,

            height: 250.0,

            scroll_offset: 0.0,

            x: viewport.x + rect.x + rect.width / 2.0,

            y: viewport.y + rect.y + rect.height / 2.0,
        },
    );
    assert_eq!(
        hit,
        Some(NoteHit::Checkbox {
            toggle_char: 3,
            checked: false,
            caret: 0
        })
    );
    let link_text = "see [docs](https://example.com) now";
    let mut found = None;
    for x in 8..240 {
        if let Some(NoteHit::Link { destination, caret }) = hit_test_point_in(
            &style,
            link_text,
            None,
            HitTestQuery {
                width: 250.0,
                height: 250.0,
                scroll_offset: 0.0,
                x: x as f64,
                y: 15.0,
            },
        ) {
            found = Some((destination, caret));
            break;
        }
    }
    let (destination, caret) = found.expect("link hit region");
    assert_eq!(destination, "https://example.com");
    assert!((4..=27).contains(&caret));
    let _ = build_model(link_text, &style, 234.0, None, None, 0, None);
}

#[test]
fn fenced_code_suppresses_image_blocks_and_reveals_fence_markers() {
    let style = style();
    let (note, full_text, _, _) = image_note_fixture("fenced", 40, 20);
    let markdown = full_text
        .lines()
        .nth(1)
        .expect("image markdown line")
        .to_string();
    let fenced = format!("```\n{markdown}\n```");
    let (model, _, _) = build_model(&fenced, &style, 234.0, Some(note.as_path()), None, 0, None);
    assert!(model.lines[1].image.is_none());
    assert_eq!(model.lines[1].context_after, BlockContext { in_code: true });
    assert_eq!(model.lines[1].display.as_ref().unwrap().text, markdown);
    let (outside, _, _) = build_model(
        &markdown,
        &style,
        234.0,
        Some(note.as_path()),
        None,
        0,
        None,
    );
    assert!(outside.lines[0].image.is_some());
    let (revealed, _, _) = build_model(&fenced, &style, 234.0, Some(note.as_path()), None, 1, None);
    assert_eq!(revealed.lines[0].display.as_ref().unwrap().text, "```");
    let _ = std::fs::remove_dir_all(note.parent().unwrap());
}

#[test]
fn block_state_change_invalidates_suffix_lines() {
    let style = style();
    let old = "alpha\n**bold**\ngamma";
    let new = "```\n**bold**\ngamma";
    let mut cache = NoteLayoutCache::default();
    let frame = render_frame(old, 0.0, 1);
    let _ = geometry_with_cache(&mut cache, &frame, &style, 250.0, 250.0);
    assert_eq!(cache.test_full_builds(), 1);
    assert_eq!(
        cache.model.as_ref().unwrap().lines[1]
            .display
            .as_ref()
            .unwrap()
            .text,
        "bold"
    );
    let mut edited = render_frame(new, 0.0, 2);
    edited.edit = Some(NoteEdit {
        start_char: 0,
        removed_chars: "alpha".chars().count(),
        inserted_chars: "```".chars().count(),
    });
    let _ = geometry_with_cache(&mut cache, &edited, &style, 250.0, 250.0);
    assert_eq!(
        cache.test_full_builds(),
        2,
        "fence edit reused stale suffix"
    );
    assert_eq!(
        cache.model.as_ref().unwrap().lines[1]
            .display
            .as_ref()
            .unwrap()
            .text,
        "**bold**"
    );
    assert!(
        cache.model.as_ref().unwrap().lines[1]
            .parsed
            .as_ref()
            .unwrap()
            .tokens
            .is_empty()
    );
}

#[test]
fn repeated_frames_reuse_marker_layouts_and_plain_cursor_moves_do_not_remeasure() {
    let style = style();
    let target = RenderTarget::new(250.0, 250.0, 1.0);
    let mut cache = NoteLayoutCache::default();
    let list_frame = render_frame("- one\n- two\n1. three", 0.0, 1);
    let render = |cache: &mut NoteLayoutCache, frame: &RenderFrame<'_>| {
        HeadlessSurface::render(target, |canvas| {
            render_with_cache(canvas, cache, frame, &style, 250.0, 250.0);
        })
        .unwrap();
    };
    render(&mut cache, &list_frame);
    assert_eq!(cache.test_marker_builds(), 2, "bullet and ordered marker");
    render(&mut cache, &list_frame);
    render(&mut cache, &list_frame);
    assert_eq!(cache.test_marker_builds(), 2, "marker layouts rebuilt");

    let mut plain_cache = NoteLayoutCache::default();
    let plain = render_frame("plain words here\nanother plain line", 0.0, 1);
    let _ = geometry_with_cache(&mut plain_cache, &plain, &style, 250.0, 250.0);
    assert_eq!(plain_cache.test_full_builds(), 1);
    let misses_before = plain_cache.test_stats().3;
    let mut moved = render_frame("plain words here\nanother plain line", 0.0, 1);
    moved.cursor = 5;
    let _ = geometry_with_cache(&mut plain_cache, &moved, &style, 250.0, 250.0);
    assert_eq!(plain_cache.test_full_builds(), 1);
    assert_eq!(plain_cache.test_stats().3, misses_before);
    assert!(
        plain_cache.model.as_ref().unwrap().lines[0]
            .parsed
            .as_ref()
            .unwrap()
            .cells
            .is_empty()
    );
}
