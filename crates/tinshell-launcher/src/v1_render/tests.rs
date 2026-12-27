use super::*;
use crate::sources::emoji::search_entries;
use crate::types::{RowAction, RowCategory};
use crate::window::SpinnerState;
use tinshell_ui::RenderTarget;

fn store() -> ConfigStore {
    ConfigStore::new(
        "/tmp/tinshell-launcher-v1-render-test.json",
        crate::schema(),
        crate::defaults(),
    )
}

fn test_window(input: &str) -> LauncherWindow {
    let mut window = LauncherWindow::new();
    window.visible = true;
    window.focused = false;
    window.show_cursor = false;
    window.input.set_text(input);
    window
}

fn test_row(title: &str, description: &str, prime: bool) -> LauncherRow {
    let mut row = LauncherRow::new(title, title, RowCategory::App)
        .description(description)
        .icon("utilities-terminal")
        .action(RowAction::Refuse);
    if prime {
        row.run_prime = Some(Box::new(RowAction::Refuse));
    }
    row
}

fn emoji_row(query: &str) -> LauncherRow {
    let entries = search_entries(query, usize::MAX);
    let mut row = LauncherRow::new(query, query, RowCategory::Emoji);
    row.emoji_entries = entries;
    row
}

#[test]
fn emoji_grid_fits_clamped_card_width_without_expanding_target() {
    let config = store();
    let mut window = test_window(":face");
    window.v1_reference_glyphs = true;
    window.results = vec![emoji_row(":face")];
    window.selected = 0;
    let (width, height) = target_size(&window, &config, 1440.0);
    assert_eq!((width, height), (432, 274));
    let layout = window.layout(f64::from(width), f64::from(height), &config);
    let first_row: Vec<_> = layout.rows[0]
        .emoji_cells
        .iter()
        .take(config::emoji_columns(&config))
        .collect();
    assert_eq!(first_row.len(), config::emoji_columns(&config));
    for (_, rect) in &first_row {
        assert!(rect.x >= 0.0 && rect.right() <= 426.0, "cell {rect:?}");
        assert!(rect.width < EMOJI_CELL_W && rect.width > 1.0);
    }
    let png = window
        .render_png(
            RenderTarget::new(f64::from(width), f64::from(height), 1.0),
            &config,
        )
        .unwrap();
    let (rendered_width, rendered_height, _) = decode(&png);
    assert_eq!((rendered_width, rendered_height), (432, 274));
}

#[test]
fn live_entry_selection_band_is_translucent_over_the_entry_wash() {
    let config = store();
    let mut window = test_window("term");
    window.v1_reference_glyphs = true;
    window.results = vec![
        test_row("Harness Terminal", "Fixture terminal application", true),
        emoji_row("term"),
    ];
    window.selected = 0;
    window.input.select_all();
    assert_eq!(window.entry_selection(), Some((0, 4)));
    let png = window
        .render_png(RenderTarget::new(468.0, 274.0, 2.0), &config)
        .unwrap();
    let (width, height, rgba) = decode(&png);
    assert_eq!((width, height), (936, 548));
    let pixel = |x: usize, y: usize| {
        let index = (y * width as usize + x) * 4;
        [
            rgba[index],
            rgba[index + 1],
            rgba[index + 2],
            rgba[index + 3],
        ]
    };
    assert_eq!(pixel(100, 50), [90, 60, 36, 174]);
    assert_eq!(pixel(120, 40), [90, 60, 36, 174]);
    assert_eq!(pixel(100, 70)[3], 140, "entry wash outside the selection");
}

fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
    let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
    let (width, height) = (surface.width(), surface.height());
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

#[test]
fn live_empty_card_renders_outer_geometry_without_anisotropic_scale() {
    let config = store();
    let window = test_window("");
    let target = RenderTarget::new(432.0, 48.0, 2.0);
    let bytes = window.render_png(target, &config).unwrap();
    let (width, height, rgba) = decode(&bytes);
    assert_eq!((width, height), (864, 96));
    let pixel = |x: usize, y: usize| {
        let index = (y * width as usize + x) * 4;
        [
            rgba[index],
            rgba[index + 1],
            rgba[index + 2],
            rgba[index + 3],
        ]
    };
    assert_eq!(pixel(0, 0)[3], 0, "panel corners stay rounded transparent");
    assert_eq!(pixel(432, 11)[3], 128, "panel padding above the entry");
    assert_eq!(pixel(432, 12)[3], 140, "entry wash starts 6 logical px in");
    assert_eq!(pixel(432, 83)[3], 140, "entry row is 36 logical px tall");
    assert_eq!(pixel(432, 84)[3], 128, "panel padding below the entry");
    let mut icon = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let pixel = pixel(x, y);
            let brightness = u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]);
            if pixel[3] > 150 && brightness > 330 {
                icon.0 = icon.0.min(x as i32);
                icon.1 = icon.1.min(y as i32);
                icon.2 = icon.2.max(x as i32);
                icon.3 = icon.3.max(y as i32);
            }
        }
    }
    let icon_w = icon.2 - icon.0 + 1;
    let icon_h = icon.3 - icon.1 + 1;
    assert!(
        icon_h >= 26 && (icon_w - icon_h).abs() <= 2,
        "search icon stays square at 16 px: {icon_w}x{icon_h}"
    );
    let layout = layout(&window, 432.0, 48.0, &config);
    assert_eq!(layout.card, Rect::new(0.0, 0.0, 432.0, 48.0));
    assert_eq!(layout.entry_row, Rect::new(6.0, 6.0, 420.0, 36.0));
    assert_eq!(
        target_size(&window, &config, 1440.0),
        (432, 48),
        "live 1440 monitor card is 432x48 logical"
    );
}

#[test]
fn live_emoji_glyphs_cap_at_full_row_size_for_fewer_cells_and_selection() {
    if std::env::var_os("TINSHELL_EMOJI_CAP_PINNED").is_none() {
        let exe = std::env::current_exe().unwrap();
        let cache = std::env::temp_dir().join(format!(
            "tinshell-launcher-emoji-cap-cache-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&cache);
        let fonts = format!("{}/testdata/fonts.conf", env!("CARGO_MANIFEST_DIR"));
        let output = std::process::Command::new(exe)
                .arg("--exact")
                .arg("v1_render::tests::live_emoji_glyphs_cap_at_full_row_size_for_fewer_cells_and_selection")
                .arg("--nocapture")
                .env("TINSHELL_EMOJI_CAP_PINNED", "1")
                .env("FONTCONFIG_FILE", fonts)
                .env("XDG_CACHE_HOME", &cache)
                .output()
                .unwrap();
        let _ = std::fs::remove_dir_all(&cache);
        assert!(
            output.status.success(),
            "pinned-font emoji cap check failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let config = store();
    let mut live = LauncherWindow::new();
    live.results = vec![emoji_row(":face")];
    live.selected = 0;
    let full_row = live
        .render_png(RenderTarget::new(320.0, 226.0, 1.0), &config)
        .unwrap();
    let (full_w, full_h, full_rgba) = decode(&full_row);
    let full_layout = layout(&live, 320.0, 226.0, &config);
    let full_cell = full_layout.rows[0].emoji_cells[0].1;
    let ink_bbox = |width: i32, height: i32, rgba: &[u8], rect: Rect| -> (i32, i32) {
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        let x0 = rect.x.max(1.0) as i32;
        let y0 = rect.y.max(1.0) as i32;
        let x1 = (rect.right() - 1.0).min(f64::from(width)).max(0.0) as i32;
        let y1 = (rect.bottom() - 1.0).min(f64::from(height)).max(0.0) as i32;
        for y in y0..y1 {
            for x in x0..x1 {
                let index = ((y * width + x) * 4) as usize;
                let r = rgba[index];
                let g = rgba[index + 1];
                let b = rgba[index + 2];
                let spread = r.max(g).max(b) - r.min(g).min(b);
                if spread > 60 || (r > 190 && g > 190 && b > 190) {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        if min_x == i32::MAX {
            (0, 0)
        } else {
            (max_x - min_x + 1, max_y - min_y + 1)
        }
    };
    let (regular_w, regular_h) = ink_bbox(full_w, full_h, &full_rgba, full_cell);
    assert!((10..=45).contains(&regular_w), "regular glyph {regular_w}");
    assert!((10..=45).contains(&regular_h), "regular glyph {regular_h}");

    let recents_window = || {
        let mut window = LauncherWindow::new();
        let mut row =
            LauncherRow::new("Emoji - 2 recents", "Emoji - 2 recents", RowCategory::Emoji);
        row.emoji_entries = vec![
            EmojiEntry {
                glyph: "🐱".into(),
                name: "cat".into(),
                keywords: Vec::new(),
            },
            EmojiEntry {
                glyph: "🚀".into(),
                name: "rocket".into(),
                keywords: Vec::new(),
            },
        ];
        window.results = vec![row];
        window.selected = 0;
        window
    };
    let live_recents = recents_window();
    let live_png = live_recents
        .render_png(RenderTarget::new(320.0, 226.0, 1.0), &config)
        .unwrap();
    let (lw, lh, lrgba) = decode(&live_png);
    let cells = layout(&live_recents, 320.0, 226.0, &config).rows[0]
        .emoji_cells
        .clone();
    let cap = emoji_cell_metrics(308.0, config::emoji_columns(&config));
    let cap_w = (cap.width * EMOJI_INK_W_RATIO).min(cap.width).ceil() as i32 + 4;
    let cap_h = (cap.height * EMOJI_INK_H_RATIO).min(cap.height).ceil() as i32 + 4;
    for (_, cell) in &cells {
        let (w, h) = ink_bbox(lw, lh, &lrgba, *cell);
        assert!(
            w <= cap_w && h <= cap_h,
            "emoji glyph exceeds full-row cap {cap_w}x{cap_h}: {w}x{h} in {cell:?}"
        );
    }

    let mut legacy = recents_window();
    legacy.v1_reference_glyphs = true;
    let legacy_png = legacy
        .render_png(RenderTarget::new(320.0, 226.0, 1.0), &config)
        .unwrap();
    let (lw2, lh2, lrgba2) = decode(&legacy_png);
    let rocket = cells[1].1;
    let (live_w, _) = ink_bbox(lw, lh, &lrgba, rocket);
    let (legacy_w, _) = ink_bbox(lw2, lh2, &lrgba2, rocket);
    assert!(
        legacy_w > cap_w * 2,
        "legacy fixture keeps the uncapped strike: {legacy_w} vs cap {cap_w}"
    );
    assert!(
        live_w <= cap_w,
        "live rocket glyph capped: {live_w} vs cap {cap_w}"
    );
}

#[test]
fn entry_caret_blinks_and_selection_renders() {
    let config = store();
    let mut window = test_window("term");
    window.focused = true;
    window.show_cursor = true;
    window.anim_clock_ms = 0;
    window.reset_cursor_blink(0);
    let target = RenderTarget::new(307.0, 48.0, 2.0);
    let caret_on = window.render_png(target, &config).unwrap();
    window.tick(1050);
    assert!((window.cursor_blink_opacity() - 0.5).abs() < 1e-6);
    let caret_fading = window.render_png(target, &config).unwrap();
    assert_ne!(caret_on, caret_fading);
    window.tick(1200);
    assert!(!window.cursor_blink_visible());
    let caret_off = window.render_png(target, &config).unwrap();
    assert_ne!(caret_on, caret_off);
    window.tick(1800);
    assert!(window.cursor_blink_visible());
    let caret_again = window.render_png(target, &config).unwrap();
    assert_eq!(caret_on, caret_again);

    window.input.set_selection(0, 4);
    assert_eq!(window.entry_selection(), Some((0, 4)));
    let selected = window.render_png(target, &config).unwrap();
    assert_ne!(selected, caret_off);
    let (_, _, rgba) = decode(&selected);
    let band = rgba
        .chunks_exact(4)
        .filter(|pixel| pixel[3] > 0 && pixel[0] > pixel[2] + 20)
        .count();
    assert!(band > 100, "selection band pixels: {band}");

    window.input.clear();
    window.focused = true;
    window.reset_cursor_blink(0);
    let empty_caret = window.render_png(target, &config).unwrap();
    window.focused = false;
    let empty_unfocused = window.render_png(target, &config).unwrap();
    assert_ne!(
        empty_caret, empty_unfocused,
        "focused empty entry paints caret and unfocused hides it"
    );
}

#[test]
fn emoji_hover_draws_hover_cell_fill() {
    let config = store();
    let mut window = test_window(":face");
    window.results = vec![emoji_row(":face")];
    window.selected = 0;
    let target = RenderTarget::new(1208.0, 274.0, 2.0);
    let base = window.render_png(target, &config).unwrap();
    window.hovered_emoji = Some(1);
    let hover = window.render_png(target, &config).unwrap();
    assert_ne!(base, hover);
    let (ew, eh, ep) = decode(&base);
    let (aw, ah, ap) = decode(&hover);
    assert_eq!((ew, eh), (aw, ah));
    let diff = ep
        .chunks_exact(4)
        .zip(ap.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(diff > 1000, "hover fill covers the emoji cell: {diff}");
}

#[test]
fn pending_buffer_grows_card_and_renders_label() {
    let config = store();
    let mut window = test_window(":face");
    window.results = vec![emoji_row(":face")];
    window.selected = 0;
    let base_height = target_height_for_width(&window, &config, 1208.0);
    window.pending_glyphs = vec!["a".into(), "b".into()];
    let pending_height = target_height_for_width(&window, &config, 1208.0);
    assert_eq!(pending_height, base_height + 22.0);
    let target = RenderTarget::new(1208.0, pending_height, 2.0);
    let base_target = RenderTarget::new(1208.0, base_height, 2.0);
    let plain = window.render_png(base_target, &config).unwrap();
    let pending = window.render_png(target, &config).unwrap();
    assert_ne!(plain, pending);
    assert_eq!(decode(&pending).1, (pending_height * 2.0) as i32);
    window.pending_glyphs = vec!["\u{1f92e}".into(), "\u{1f61b}".into()];
    let _ = target_height_for_width(&window, &config, 1208.0);
}

#[test]
fn long_result_rows_ellipsize_at_the_card_width() {
    assert_eq!(label_cap_width(295.0, CAP_PX_TITLE, 92.0), 188.0);
    assert_eq!(label_cap_width(295.0, CAP_PX_DESC, 92.0), 192.0);
    assert!(label_cap_width(456.0, CAP_PX_TITLE, 92.0) > 300.0);
    assert!(label_cap_width(456.0, CAP_PX_DESC, 92.0) > 300.0);
    let config = store();
    let title =
        "A very long application title that should fill the whole row width before ellipsis";
    let description = "A very long description string that continues across most of the launcher row width and should only ellipsize at the card edge";
    let mut narrow = test_window("fixturelong");
    narrow.results = vec![test_row(title, description, true)];
    narrow.selected = 0;
    let mut wide = test_window("fixturelong");
    wide.results = vec![test_row(title, description, true)];
    wide.selected = 0;
    let narrow_png = narrow
        .render_png(RenderTarget::new(307.0, 96.0, 2.0), &config)
        .unwrap();
    let wide_png = wide
        .render_png(RenderTarget::new(468.0, 96.0, 2.0), &config)
        .unwrap();
    assert_ne!(narrow_png, wide_png);
    assert_eq!(decode(&narrow_png).0, 614);
    assert_eq!(decode(&wide_png).0, 936);
    let (ew, _, ep) = decode(&narrow_png);
    let (aw, _, ap) = decode(&wide_png);
    let rightmost_ink = |width: i32, pixels: &[u8]| {
        let mut right = 0;
        for y in 20..130 {
            for x in 60..width - 40 {
                let index = ((y * width + x) * 4) as usize;
                if pixels[index] > 120 && pixels[index + 1] > 120 {
                    right = right.max(x);
                }
            }
        }
        right
    };
    assert!(rightmost_ink(aw, &ap) > rightmost_ink(ew, &ep) + 80);
}

#[test]
fn preview_row_measures_wrapped_lines_and_caps_at_four() {
    let short = "Tinshell is a fixture desktop shell used for deterministic captures.";
    let long = "First line of a long preview description that should use the full card width and wrap across several lines until it fills the available height in the preview block rather than stopping at a narrow column half way across the card. Tinshell is a fixture desktop shell used for deterministic captures.";
    let huge = format!("{long} {long} {long}");
    assert_eq!(preview_row_height(Some(short), 295.0), 55.0);
    assert_eq!(preview_row_height(Some(long), 295.0), 81.0);
    assert_eq!(preview_row_height(Some(&huge), 295.0), 81.0);
    let config = store();
    let mut window = test_window("!w tinshell");
    window.results = vec![test_row("Wikipedia: tinshell", long, false).preview()];
    window.selected = 0;
    assert_eq!(target_height_for_width(&window, &config, 307.0), 135.0);
    let png = window
        .render_png(RenderTarget::new(307.0, 135.0, 2.0), &config)
        .unwrap();
    let (width, height, _) = decode(&png);
    assert_eq!((width, height), (614, 270));
}

#[test]
fn prime_glyph_switches_green_on_hover_or_ctrl() {
    let config = store();
    let mut window = test_window("term");
    window.results = vec![test_row(
        "Harness Terminal",
        "Fixture terminal application",
        true,
    )];
    window.selected = 0;
    let target = RenderTarget::new(468.0, 96.0, 2.0);
    let rest = window.render_png(target, &config).unwrap();
    window.hovered_prime = Some(0);
    let hovered = window.render_png(target, &config).unwrap();
    assert_ne!(rest, hovered);
    window.hovered_prime = None;
    window.ctrl_held = true;
    let ctrl = window.render_png(target, &config).unwrap();
    assert_eq!(hovered, ctrl);
}

#[test]
fn emoji_glyph_fills_scaled_cell_at_clamped_widths() {
    let config = store();
    let mut window = test_window(":face");
    window.results = vec![emoji_row(":face")];
    window.selected = 0;
    for monitor in [1440.0, 2880.0] {
        let (w, h) = target_size(&window, &config, monitor);
        let layout = window.layout(f64::from(w), f64::from(h), &config);
        let cell = layout.rows[0].emoji_cells[0].1;
        let png = window
            .render_png(RenderTarget::new(f64::from(w), f64::from(h), 2.0), &config)
            .unwrap();
        let (width, _, rgba) = decode(&png);
        let x0 = (cell.x * 2.0).floor() as i32;
        let y0 = (cell.y * 2.0).floor() as i32;
        let x1 = (cell.right() * 2.0).ceil() as i32;
        let y1 = (cell.bottom() * 2.0).ceil() as i32;
        let mut ink = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for y in y0..y1 {
            for x in x0..x1 {
                let index = ((y * width + x) * 4) as usize;
                let (r, g, b) = (rgba[index], rgba[index + 1], rgba[index + 2]);
                let max = r.max(g).max(b);
                let min = r.min(g).min(b);
                if max > 140 && max - min > 40 {
                    ink.0 = ink.0.min(x);
                    ink.1 = ink.1.min(y);
                    ink.2 = ink.2.max(x);
                    ink.3 = ink.3.max(y);
                }
            }
        }
        assert!(ink.0 < ink.2 && ink.1 < ink.3, "emoji ink at {monitor}");
        let ink_w = f64::from(ink.2 - ink.0 + 1);
        let ink_h = f64::from(ink.3 - ink.1 + 1);
        let cell_w = cell.width * 2.0;
        let cell_h = cell.height * 2.0;
        let ratio_w = ink_w / cell_w;
        let ratio_h = ink_h / cell_h;
        assert!(
            (0.70..=0.92).contains(&ratio_w),
            "glyph width ratio {ratio_w} at {monitor}"
        );
        assert!(
            (0.70..=0.96).contains(&ratio_h),
            "glyph height ratio {ratio_h} at {monitor}"
        );
        assert!(ink.0 >= x0 && ink.2 < x1 && ink.1 >= y0 && ink.3 < y1);
    }
}

#[test]
fn layout_content_height_ignores_allocated_height_and_reflows_on_change() {
    let config = store();
    let mut window = test_window("content-size");
    assert_eq!(target_height_for_width(&window, &config, 468.0), 48.0);
    let empty = layout(&window, 468.0, 500.0, &config);
    assert_eq!(empty.card.height, 48.0);
    assert_eq!(empty.list.height, 0.0);

    window.results = vec![
        test_row("one", "First", false),
        test_row("two", "Second", false),
        test_row("three", "Third", false),
    ];
    let grown = layout(&window, 468.0, 500.0, &config);
    let tight = layout(&window, 468.0, 192.0, &config);
    assert_eq!(target_height_for_width(&window, &config, 468.0), 192.0);
    assert_eq!(grown.card.height, 192.0);
    assert_eq!(grown.card, tight.card);
    assert_eq!(grown.list, tight.list);
    assert_eq!(grown.rows.len(), 3);
    for (left, right) in grown.rows.iter().zip(tight.rows.iter()) {
        assert_eq!(left.rect, right.rect);
    }
    assert_eq!(grown.rows[0].rect.y, 48.0);

    window.results.truncate(1);
    let shrunk = layout(&window, 468.0, 500.0, &config);
    assert_eq!(target_height_for_width(&window, &config, 468.0), 96.0);
    assert_eq!(shrunk.card.height, 96.0);
    assert_eq!(shrunk.list.height, 42.0);
    assert_eq!(shrunk.rows.len(), 1);
    assert_eq!(shrunk.rows[0].rect.y, 48.0);
}

#[test]
fn preview_and_emoji_content_heights_do_not_follow_allocated_height() {
    let config = store();
    let long = "First line of a long preview description that should use the full card width and wrap across several lines until it fills the available height in the preview block rather than stopping at a narrow column half way across the card.";
    let mut preview = test_window("!w tinshell");
    preview.results = vec![test_row("Wikipedia: tinshell", long, false).preview()];
    assert_eq!(target_height_for_width(&preview, &config, 468.0), 135.0);
    let tall = layout(&preview, 468.0, 600.0, &config);
    let tight = layout(&preview, 468.0, 135.0, &config);
    assert_eq!(tall.card.height, 135.0);
    assert_eq!(tall.rows[0].rect, tight.rows[0].rect);
    assert_eq!(tall.rows[0].rect.height, 81.0);

    let mut emoji = test_window(":face");
    emoji.results = vec![emoji_row(":face")];
    let natural = target_height_for_width(&emoji, &config, 1208.0);
    let tall = layout(&emoji, 1208.0, 1000.0, &config);
    let tight = layout(&emoji, 1208.0, natural, &config);
    assert_eq!(tall.card.height, natural);
    assert_eq!(tall.card, tight.card);
    assert_eq!(tall.list, tight.list);
    assert_eq!(tall.rows[0].rect, tight.rows[0].rect);
    assert_eq!(tall.rows[0].grid_rect, tight.rows[0].grid_rect);
    assert_eq!(tall.rows[0].emoji_cells, tight.rows[0].emoji_cells);
    assert_eq!(
        tall.rows[0].rect.height,
        natural - 2.0 * CARD_PAD - ENTRY_H - GAP
    );
}

#[test]
fn shrinking_content_reflows_and_leaves_no_stale_panel_space() {
    let config = store();
    let mut window = test_window("shrink");
    window.results = vec![
        test_row("one", "First", false),
        test_row("two", "Second", false),
        test_row("three", "Third", false),
    ];
    let grown = window
        .render_png(RenderTarget::new(468.0, 192.0, 1.0), &config)
        .unwrap();
    let (_, _, grown_pixels) = decode(&grown);
    let alpha_at = |pixels: &[u8], x: usize, y: usize| pixels[(y * 468 + x) * 4 + 3];
    assert!(alpha_at(&grown_pixels, 200, 150) > 0);

    window.results.truncate(1);
    let stale_allocation = window
        .render_png(RenderTarget::new(468.0, 192.0, 1.0), &config)
        .unwrap();
    let (_, _, shrunk_pixels) = decode(&stale_allocation);
    assert_eq!(alpha_at(&shrunk_pixels, 200, 150), 0);
    assert!(alpha_at(&shrunk_pixels, 200, 60) > 0);
    let (_, _, shrunk_again) = decode(
        &window
            .render_png(RenderTarget::new(468.0, 192.0, 1.0), &config)
            .unwrap(),
    );
    assert_eq!(shrunk_pixels, shrunk_again);

    let tight = window
        .render_png(RenderTarget::new(468.0, 96.0, 1.0), &config)
        .unwrap();
    let (_, tight_height, tight_pixels) = decode(&tight);
    assert_eq!(tight_height, 96);
    for y in 0..96usize {
        for x in 0..468usize {
            assert_eq!(
                alpha_at(&shrunk_pixels, x, y),
                alpha_at(&tight_pixels, x, y),
                "stale allocation must paint the same card at {x},{y}"
            );
        }
    }

    window.results = vec![
        test_row("one", "First", true),
        test_row("two", "Second", true),
        test_row("three", "Third", true),
    ];
    let regrown = window
        .render_png(RenderTarget::new(468.0, 192.0, 1.0), &config)
        .unwrap();
    assert_ne!(grown, regrown, "result actions change the recomputed frame");
}

#[test]
fn content_change_invalidates_layout_and_rendered_frame() {
    let config = store();
    let mut window = test_window("cache");
    window.results = vec![test_row("one", "First", false)];
    let before_layout = layout(&window, 468.0, 96.0, &config);
    let before_png = window
        .render_png(RenderTarget::new(468.0, 96.0, 1.0), &config)
        .unwrap();
    window.results = vec![
        test_row("one", "First", false),
        test_row("two", "Second", false),
    ];
    let after_layout = layout(&window, 468.0, 144.0, &config);
    assert_ne!(before_layout.card.height, after_layout.card.height);
    assert_eq!(before_layout.rows.len(), 1);
    assert_eq!(after_layout.rows.len(), 2);
    assert_ne!(after_layout.rows[1].rect, before_layout.rows[0].rect);
    let after_png = window
        .render_png(RenderTarget::new(468.0, 144.0, 1.0), &config)
        .unwrap();
    assert_ne!(before_png, after_png);
    assert_eq!(
        after_png,
        window
            .render_png(RenderTarget::new(468.0, 144.0, 1.0), &config)
            .unwrap()
    );
}

#[test]
fn spinner_stops_dead_upright_without_an_ease_deadline() {
    let mut spinner = SpinnerState::new();
    spinner.advance(true, 0);
    spinner.advance(true, 1000);
    assert!(spinner.angle() > 0.0);
    assert_eq!(spinner.next_deadline_ms(1000, true), Some(1016));
    spinner.advance(false, 1000);
    assert_eq!(spinner.angle(), 0.0);
    assert_eq!(spinner.next_deadline_ms(1000, false), None);
}
