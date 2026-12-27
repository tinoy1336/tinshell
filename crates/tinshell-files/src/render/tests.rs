use super::*;
use crate::browser::BrowserOptions;
use crate::fs::SortPolicy;
use crate::preview::{PreviewSession, PreviewSettings};
use tinshell_ui::file_browser::{
    COLUMN_INDICATOR_GAP, SORT_CARET_HALF_HEIGHT, SORT_CARET_HALF_WIDTH, column_title_x,
};
use tinshell_ui::glow::HOVER_GLOW_BLUR;
use tinshell_ui::text::{aligned_text_xy, draw_aligned, measure_canvas};

fn wait_preview(window: &mut BrowserWindow) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        window.poll_preview();
        if !window.preview.is_loading() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "preview load timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn still_preview_details() -> Vec<crate::preview::DetailRow> {
    vec![
        crate::preview::DetailRow {
            label: "dimensions".into(),
            value: "40 × 20".into(),
        },
        crate::preview::DetailRow {
            label: "size".into(),
            value: "4.0 KiB".into(),
        },
        crate::preview::DetailRow {
            label: "modified".into(),
            value: "2 Sep 2026 19:31".into(),
        },
        crate::preview::DetailRow {
            label: "type".into(),
            value: "image/png".into(),
        },
    ]
}

fn sample_options() -> BrowserOptions {
    BrowserOptions {
        width: 620.0,
        height: 390.0,
        style: FilesStyle::default(),
        home: "/tmp/tester".into(),
        data_home: "/tmp/tester/.local/share".into(),
        preview_settings: PreviewSettings::default(),
        policy: SortPolicy {
            dirs_first: true,
            show_size: true,
            show_modified: true,
        },
        show_hidden: false,
        trash: crate::browser::TrashConfig {
            use_trash: true,
            confirm: true,
        },
        reload_debounce_ms: 300,
    }
}

#[test]
fn square_corners_fill_the_card_corner_pixels() {
    let window = sample_window(false, 620.0, 390.0);
    let rounded = render_browser_surface(&window, 1.0).unwrap();
    let square = render_browser_surface_with_corners(&window, 1.0, true).unwrap();
    let corner_alpha = |surface: &cairo::ImageSurface| {
        let stride = surface.stride() as usize;
        let mut alpha = 0;
        let _ = surface.with_data(|data| {
            alpha = data[3];
            let _ = stride;
        });
        alpha
    };
    assert!(corner_alpha(&square) >= 100, "square corner fills the card");
    assert!(
        corner_alpha(&rounded) < corner_alpha(&square),
        "rounded corner keeps the cut-out"
    );
    let center = |surface: &cairo::ImageSurface| {
        let stride = surface.stride() as usize;
        let mut pixel = [0u8; 4];
        let _ = surface.with_data(|data| {
            let offset = 195 * stride + 310 * 4;
            pixel.copy_from_slice(&data[offset..offset + 4]);
        });
        pixel
    };
    assert_eq!(center(&rounded), center(&square));
}

fn pixel(image: &(i32, i32, usize, Vec<u8>), x: i32, y: i32) -> (u8, u8, u8, u8) {
    let (_, _, stride, data) = image;
    let offset = y as usize * stride + x as usize * 4;
    (
        data[offset + 2],
        data[offset + 1],
        data[offset],
        data[offset + 3],
    )
}

#[test]
fn header_and_status_match_shared_chrome_geometry() {
    let window = sample_window(false, 620.0, 390.0);
    let layout = compute_layout(&window);
    let slots = tinshell_ui::chrome::layout_header(620.0, 3, 5, 0.0);
    assert_eq!(layout.header, slots.bar.rect);
    assert_eq!(layout.header_content, slots.bar.content);
    assert_eq!(layout.path_area, slots.middle);
    assert_eq!(layout.controls.len(), 8);
    assert_eq!(layout.controls[0].rect, slots.leading[0]);
    assert_eq!(layout.controls[2].rect, slots.leading[2]);
    assert_eq!(layout.controls[3].rect, slots.trailing[0]);
    assert_eq!(layout.controls[7].rect, slots.trailing[4]);
    let name = layout.status_name.unwrap();
    let separator = layout.status_separator.unwrap();
    let counts = layout.status_counts.unwrap();
    assert_eq!(
        name.x,
        layout.status.x + tinshell_ui::chrome::STATUS_PAD_SIDE
    );
    assert_eq!(
        name.y,
        layout.status.y + tinshell_ui::chrome::STATUS_PAD_TOP
    );
    assert_eq!(name.height, tinshell_ui::chrome::STATUS_CONTENT_HEIGHT);
    assert_eq!(separator.x, name.right());
    assert_eq!(counts.x, separator.right());
}

#[test]
fn browser_layout_has_header_controls_listing_and_status() {
    let window = sample_window(false, 620.0, 390.0);
    let layout = compute_layout(&window);
    assert_eq!(layout.surface, Rect::new(0.0, 0.0, 620.0, 390.0));
    assert_eq!(layout.header, Rect::new(0.0, 0.0, 620.0, HEADER_HEIGHT));
    assert_eq!(
        layout.control_rect(BrowserControl::Back),
        Some(Rect::new(6.0, 6.0, 32.0, 34.0))
    );
    assert_eq!(
        layout.control_rect(BrowserControl::Forward),
        Some(Rect::new(40.0, 6.0, 32.0, 34.0))
    );
    assert_eq!(
        layout.control_rect(BrowserControl::Up),
        Some(Rect::new(74.0, 6.0, 32.0, 34.0))
    );
    assert_eq!(
        layout.control_rect(BrowserControl::Reload),
        Some(Rect::new(582.0, 6.0, 32.0, 34.0))
    );
    assert_eq!(
        layout.control_rect(BrowserControl::Preview),
        Some(Rect::new(548.0, 6.0, 32.0, 34.0))
    );
    assert_eq!(
        layout.control_rect(BrowserControl::Hidden),
        Some(Rect::new(514.0, 6.0, 32.0, 34.0))
    );
    assert_eq!(
        layout.control_rect(BrowserControl::NewWindow),
        Some(Rect::new(480.0, 6.0, 32.0, 34.0))
    );
    assert_eq!(
        layout.control_rect(BrowserControl::NewFolder),
        Some(Rect::new(446.0, 6.0, 32.0, 34.0))
    );
    assert_eq!(layout.path_area.x, 108.0);
    assert_eq!(layout.path_area.width, 336.0);
    assert_eq!(layout.list, Some(Rect::new(0.0, 45.0, 612.0, 319.0)));
    assert_eq!(layout.status, Rect::new(0.0, 364.0, 620.0, 26.0));
    let columns = layout.columns.unwrap();
    assert_eq!(columns.modified_column.unwrap().width, 111.0);
    assert_eq!(columns.size_column.unwrap().width, 80.0);
    assert_eq!(columns.name_column.width, 612.0 - 80.0 - 111.0);
    assert_eq!(
        row_rect(layout.list.unwrap(), 0, 0.0),
        Rect::new(2.0, 75.0, 608.0, 46.0)
    );
    let hits = layout.hit_map(&window);
    assert!(hits.hit(point(20.0, 20.0)).is_some());
    assert!(!layout.segments.is_empty());
}

fn point(x: f64, y: f64) -> tinshell_draw::Point {
    tinshell_draw::Point::new(x, y)
}

#[test]
fn browser_draws_card_fill_hairline_selection_and_status_tokens() {
    let mut window = sample_window(true, 620.0, 390.0);
    let plain = render_rgba(&window, 1.0);
    window.selection = Some(1);
    let image = render_rgba(&window, 1.0);
    assert_eq!((image.0, image.1), (620, 390));
    let (r, g, b, a) = pixel(&image, 300, 200);
    assert!((a as i32 - 128).abs() <= 1, "card alpha {a}");
    assert!(r <= 10 && g <= 12 && b <= 17);
    let hairline = pixel(&image, 300, 44);
    assert!(hairline.3 > 128);
    let layout = compute_layout(&window);
    let row = row_rect(layout.list.unwrap(), 1, window.scroll.offset);
    let mut changed = 0usize;
    for y in row.y as i32..row.bottom() as i32 {
        for x in row.x as i32..row.right() as i32 {
            if pixel(&plain, x, y) != pixel(&image, x, y) {
                changed += 1;
            }
        }
    }
    assert!(changed > 20, "selected row paints glow pixels: {changed}");
    let status = pixel(&image, 12, 370);
    assert!(status.3 > 0);
}

fn window_with_code_entry(show_hidden: bool, width: f64, height: f64) -> BrowserWindow {
    let mut window = sample_window(show_hidden, width, height);
    let mut code = window
        .rows
        .iter()
        .find(|entry| !entry.is_dir && !entry.hidden)
        .expect("file row")
        .clone();
    code.name = "app.rs".into();
    code.display_name = "app.rs".into();
    code.path = "/tmp/demo/app.rs".into();
    window.items.push(code);
    window.rerender();
    window
}

fn test_row_indices(window: &BrowserWindow) -> [(&'static str, usize); 4] {
    let rows = &window.rows;
    let folder = rows
        .iter()
        .position(|entry| entry.is_dir)
        .expect("folder row");
    let file = rows
        .iter()
        .position(|entry| entry.name == "notes.txt")
        .expect("file row");
    let code = rows
        .iter()
        .position(|entry| entry.name == "app.rs")
        .expect("code row");
    let hidden = rows
        .iter()
        .position(|entry| entry.hidden)
        .expect("hidden file row");
    [
        ("folder", folder),
        ("file", file),
        ("code", code),
        ("hidden", hidden),
    ]
}

fn icon_layout_for(
    ui_style: &UiStyle,
    window: &BrowserWindow,
    entry: &DirEntry,
) -> (Layout, LayoutMetrics) {
    measure_canvas(|canvas| {
        text_layout(
            canvas,
            ui_style,
            window.style.icon_size,
            window.style.icon,
            TextStyleWeight::Normal,
            glyph_for(entry),
        )
    })
}

#[test]
fn row_icon_cell_centers_glyphs_and_keeps_name_start_fixed() {
    let ui_style = UiStyle::builtin();
    let window = window_with_code_entry(true, 620.0, 390.0);
    let (cell_width, cell_height) =
        measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &window));
    let rows = window.rows.clone();
    for (label, index) in test_row_indices(&window) {
        let entry = &rows[index];
        let (icon_layout, _) = icon_layout_for(&ui_style, &window, entry);
        let ink = icon_ink_bounds(&icon_layout);
        for (state, selection, hover) in [
            ("normal", None, None),
            ("hover", None, Some(index)),
            ("selected", Some(index), None),
            ("selected-hover", Some(index), Some(index)),
        ] {
            for width in [620.0, 900.0] {
                let mut state_window = window_with_code_entry(true, width, 390.0);
                state_window.selection = selection;
                state_window.hover_row = hover;
                let layout = compute_layout(&state_window);
                let list = layout.list.unwrap();
                let columns = layout.columns.unwrap();
                let row = row_rect(list, index, state_window.scroll.offset);
                let placement = row_icon_placement(row, ink, cell_width, cell_height);
                let state_entry = &state_window.rows[index];
                let (name_x, name_width, _, name_metrics) = measure_canvas(|canvas| {
                    row_name_layout(
                        canvas,
                        &ui_style,
                        &state_window,
                        state_entry,
                        &placement,
                        state_window.style.ink,
                        columns.name_column.right(),
                    )
                });
                let ink_top = placement.y + ink.y;
                let cell_center_x = placement.cell.x + placement.cell.width / 2.0;
                let cell_center_y = placement.cell.y + placement.cell.height / 2.0;
                let ink_center_x = placement.ink_left + ink.width / 2.0;
                let ink_center_y = ink_top + ink.height / 2.0;
                assert!(
                    (ink_center_x - cell_center_x).abs() < 1e-6,
                    "{label} {state} {width} icon ink horizontal centering"
                );
                assert!(
                    (ink_center_y - cell_center_y).abs() < 1e-6,
                    "{label} {state} {width} icon ink vertical centering"
                );
                assert_eq!(placement.cell.width, cell_width);
                assert_eq!(placement.cell.height, cell_height);
                assert_eq!(placement.cell.x, row.x + placement.visual_pad);
                assert_eq!(placement.cell.y, row.y + placement.visual_pad);
                assert!(
                    (placement.cell.bottom() - (row.bottom() - placement.visual_pad)).abs() < 1e-6
                );
                assert!(
                    placement.visual_pad > CELL_PAD_Y + 2.0,
                    "{label} {state} {width} visual pad {}",
                    placement.visual_pad
                );
                let name_ink_left = name_x + name_metrics.ink_x;
                let fixed_name_left = row.x + 2.0 * placement.visual_pad + placement.cell.width;
                assert!(
                    (name_ink_left - fixed_name_left).abs() < 1e-6,
                    "{label} {state} {width} name start {name_ink_left} vs fixed {fixed_name_left}"
                );
                assert!((name_ink_left - placement.name_ink_left).abs() < 1e-6);
                assert!(name_width >= 0.0);
                assert!(
                    name_x + name_width + CELL_PAD_X <= columns.name_column.right() + 1e-6,
                    "{label} {state} {width} name width stays inside name column"
                );
            }
        }
    }
}

fn rendered_row_ink_gaps(
    image: &(i32, i32, usize, Vec<u8>),
    row: Rect,
    scale: f64,
    split_x: f64,
    search_right: f64,
) -> (f64, f64, f64, f64, f64) {
    fn ink_pixel(r: u8, g: u8, b: u8) -> bool {
        (r > 150 && g > 150 && b > 150) || (b > 200 && b > r.saturating_add(50) && g > 140)
    }
    let (w, h, stride, data) = image;
    let y0 = (row.y * scale).floor() as i32;
    let y1 = (row.bottom() * scale).ceil() as i32;
    let mut icon_min_x = i32::MAX;
    let mut icon_max_x = i32::MIN;
    let mut icon_min_y = i32::MAX;
    let mut icon_max_y = i32::MIN;
    let icon_x0 = ((row.x + 1.0) * scale).floor() as i32;
    let icon_x1 = (split_x * scale).floor() as i32;
    for y in y0..y1.min(*h) {
        for x in icon_x0..icon_x1.min(*w) {
            let offset = y as usize * *stride + x as usize * 4;
            let (b, g, r) = (data[offset], data[offset + 1], data[offset + 2]);
            if ink_pixel(r, g, b) {
                icon_min_x = icon_min_x.min(x);
                icon_max_x = icon_max_x.max(x);
                icon_min_y = icon_min_y.min(y);
                icon_max_y = icon_max_y.max(y);
            }
        }
    }
    assert!(
        icon_min_x <= icon_max_x,
        "rendered icon ink pixels were not found"
    );
    let name_x0 = (split_x * scale).ceil() as i32;
    let name_x1 = (search_right * scale).floor() as i32;
    let mut name_min_x = i32::MAX;
    for y in y0..y1.min(*h) {
        for x in name_x0.max(0)..name_x1.min(*w) {
            let offset = y as usize * *stride + x as usize * 4;
            let (b, g, r) = (data[offset], data[offset + 1], data[offset + 2]);
            if ink_pixel(r, g, b) {
                name_min_x = name_min_x.min(x);
            }
        }
    }
    assert!(
        name_min_x != i32::MAX,
        "rendered name ink pixels were not found"
    );
    (
        icon_min_x as f64 / scale - row.x,
        icon_min_y as f64 / scale - row.y,
        row.bottom() - (icon_max_y + 1) as f64 / scale,
        (icon_max_x + 1) as f64 / scale,
        name_min_x as f64 / scale,
    )
}

#[test]
fn row_icon_painted_ink_gaps_are_square_for_file_and_folder_rows() {
    let ui_style = UiStyle::builtin();
    let template = window_with_code_entry(true, 620.0, 390.0);
    let (cell_width, cell_height) =
        measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &template));
    let rows = template.rows.clone();
    for (label, index) in test_row_indices(&template) {
        if label == "hidden" {
            continue;
        }
        let entry = &rows[index];
        let (icon_layout, _) = icon_layout_for(&ui_style, &template, entry);
        let ink = icon_ink_bounds(&icon_layout);
        for (state, selection, hover) in [
            ("normal", None, None),
            ("hover", None, Some(index)),
            ("selected", Some(index), None),
            ("selected-hover", Some(index), Some(index)),
        ] {
            let mut window = window_with_code_entry(true, 620.0, 390.0);
            window.selection = selection;
            window.hover_row = hover;
            let layout = compute_layout(&window);
            let list = layout.list.unwrap();
            let columns = layout.columns.unwrap();
            let row = row_rect(list, index, window.scroll.offset);
            let placement = row_icon_placement(row, ink, cell_width, cell_height);
            let split_x = placement.cell.right() + placement.visual_pad / 2.0;
            let search_right = columns.name_column.right();
            for scale in [1.0, 2.0] {
                let image = render_rgba(&window, scale);
                let (left, top, bottom, icon_right, name_left) =
                    rendered_row_ink_gaps(&image, row, scale, split_x, search_right);
                let painted_center = (row.x + left + icon_right) / 2.0;
                let expected_center = placement.cell.x + placement.cell.width / 2.0;
                assert!(
                    (painted_center - expected_center).abs() <= 1.0,
                    "{label} {state} {scale}x icon center {painted_center} vs cell {expected_center}"
                );
                assert!(
                    (top - bottom).abs() <= 1.0,
                    "{label} {state} {scale}x top={top} bottom={bottom}"
                );
                assert!(
                    left >= placement.visual_pad - 0.01,
                    "{label} {state} {scale}x icon ink left {left} outside cell pad {}",
                    placement.visual_pad
                );
                assert!(
                    (name_left - placement.name_ink_left).abs() <= 1.0,
                    "{label} {state} {scale}x painted name {name_left} vs fixed {}",
                    placement.name_ink_left
                );
            }
        }
    }
}

#[test]
fn name_starts_at_same_x_across_row_icon_glyph_types() {
    let ui_style = UiStyle::builtin();
    let mut window = sample_window(false, 720.0, 480.0);
    let template = window
        .rows
        .iter()
        .find(|entry| !entry.is_dir && !entry.hidden)
        .expect("file row")
        .clone();
    for (name, size) in [
        ("tomato.gif", 1_900_000u64),
        ("test.html", 2_700),
        ("video.mp4", 824_000),
        ("bundle.zip", 4_096),
        ("main.rs", 5_120),
    ] {
        let mut entry = template.clone();
        entry.name = name.into();
        entry.display_name = name.into();
        entry.path = format!("/tmp/demo/{name}");
        entry.size = size;
        window.items.push(entry);
    }
    window.rerender();
    window.select(None);
    window.hover_row = None;
    let layout = compute_layout(&window);
    let list = layout.list.unwrap();
    let columns = layout.columns.unwrap();
    let (cell_width, cell_height) =
        measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &window));
    let image = render_rgba(&window, 1.0);
    let image_scaled = render_rgba(&window, 2.0);
    let mut glyphs = std::collections::HashSet::new();
    let mut layout_starts = Vec::new();
    let mut painted_starts = Vec::new();
    for index in 0..window.rows.len() {
        let entry = &window.rows[index];
        let row = row_rect(list, index, window.scroll.offset);
        if row.bottom() > list.bottom() + 0.01 {
            break;
        }
        glyphs.insert(glyph_for(entry));
        let (icon_layout, _) = icon_layout_for(&ui_style, &window, entry);
        let ink = icon_ink_bounds(&icon_layout);
        let placement = row_icon_placement(row, ink, cell_width, cell_height);
        let (name_x, _, _, name_metrics) = measure_canvas(|canvas| {
            row_name_layout(
                canvas,
                &ui_style,
                &window,
                entry,
                &placement,
                window.style.ink,
                columns.name_column.right(),
            )
        });
        assert!(
            (name_x + name_metrics.ink_x - placement.name_ink_left).abs() < 1e-6,
            "{} layout name start",
            entry.name
        );
        layout_starts.push(placement.name_ink_left);
        for (scale, surface) in [(1.0, &image), (2.0, &image_scaled)] {
            let split_x = placement.cell.right() + placement.visual_pad / 2.0;
            let (w, h, stride, data) = surface;
            let y0 = (row.y * scale).floor() as i32;
            let y1 = (row.bottom() * scale).ceil() as i32;
            let x0 = (split_x * scale).ceil() as i32;
            let x1 = (columns.name_column.right() * scale).floor() as i32;
            let mut first_ink = i32::MAX;
            for y in y0..y1.min(*h) {
                for x in x0..x1.min(*w) {
                    let offset = y as usize * *stride + x as usize * 4;
                    let (b, g, r) = (data[offset], data[offset + 1], data[offset + 2]);
                    if (r > 150 && g > 150 && b > 150)
                        || (b > 200 && b > r.saturating_add(50) && g > 140)
                    {
                        first_ink = first_ink.min(x);
                    }
                }
            }
            assert!(
                first_ink != i32::MAX,
                "{} name ink painted at {scale}x",
                entry.name
            );
            let painted = first_ink as f64 / scale;
            assert!(
                (painted - placement.name_ink_left).abs() <= 1.0,
                "{} painted name {painted} vs fixed {} at {scale}x",
                entry.name,
                placement.name_ink_left
            );
            if scale == 1.0 {
                painted_starts.push(painted);
            }
        }
    }
    assert!(
        glyphs.len() >= 5,
        "fixture should span multiple icon glyphs: {glyphs:?}"
    );
    for start in &layout_starts {
        assert!(
            (start - layout_starts[0]).abs() < 1e-6,
            "layout name starts stayed equal: {layout_starts:?}"
        );
    }
    let min = painted_starts.iter().copied().fold(f64::INFINITY, f64::min);
    let max = painted_starts
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(
        max - min <= 1.0,
        "painted name starts stayed equal: {painted_starts:?}"
    );
}

#[test]
fn long_row_name_ellipsizes_inside_name_column_and_keeps_meta_columns() {
    let ui_style = UiStyle::builtin();
    let mut window = window_with_code_entry(true, 620.0, 390.0);
    let base_columns = compute_layout(&window).columns.unwrap();
    let index = test_row_indices(&window)[0].1;
    let long = "a-very-long-folder-name-that-must-truncate-with-ellipsis-inside-the-name-column";
    window.rows[index].display_name = long.into();
    let layout = compute_layout(&window);
    let columns = layout.columns.unwrap();
    assert_eq!(columns.name_column.width, base_columns.name_column.width);
    assert_eq!(
        columns.size_column.unwrap().x,
        base_columns.size_column.unwrap().x
    );
    assert_eq!(
        columns.modified_column.unwrap().x,
        base_columns.modified_column.unwrap().x
    );
    let list = layout.list.unwrap();
    let row = row_rect(list, index, window.scroll.offset);
    let entry = &window.rows[index];
    let (cell_width, cell_height) =
        measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &window));
    let (icon_layout, _) = icon_layout_for(&ui_style, &window, entry);
    let ink = icon_ink_bounds(&icon_layout);
    let placement = row_icon_placement(row, ink, cell_width, cell_height);
    let (name_x, name_width, _, name_metrics) = measure_canvas(|canvas| {
        row_name_layout(
            canvas,
            &ui_style,
            &window,
            entry,
            &placement,
            window.style.ink,
            columns.name_column.right(),
        )
    });
    let natural = text_width(
        &ui_style,
        window.style.font_size,
        long,
        TextStyleWeight::Normal,
    );
    assert!(
        name_width < natural,
        "long name shrinks available width name_width={name_width} natural={natural}"
    );
    assert!((name_x + name_metrics.ink_x - placement.name_ink_left).abs() < 1e-6);
    assert!(name_metrics.logical_width <= name_width + 1.0);
    assert!((name_x + name_width + CELL_PAD_X - columns.name_column.right()).abs() < 1e-6);
    let image = render_rgba(&window, 1.0);
    let split_x = placement.ink_right + placement.visual_pad / 2.0;
    let mut max_ink = i32::MIN;
    for y in row.y as i32..row.bottom() as i32 {
        for x in (split_x.ceil() as i32)..(columns.size_column.unwrap().x as i32) {
            let px = pixel(&image, x, y);
            if px.0 > 150 && px.1 > 150 && px.2 > 150 {
                max_ink = max_ink.max(x);
            }
        }
    }
    assert!(
        max_ink as f64 <= columns.name_column.right() - CELL_PAD_X + 1.0,
        "ellipsized name stays inside name column max_ink={max_ink}"
    );
}

fn glow_delta_stats(
    plain: &(i32, i32, usize, Vec<u8>),
    lit: &(i32, i32, usize, Vec<u8>),
    rect: Rect,
) -> (usize, i64, i64, i64) {
    let mut changed = 0usize;
    let (mut red, mut green, mut blue) = (0i64, 0i64, 0i64);
    for y in rect.y.floor() as i32..rect.bottom().ceil() as i32 {
        for x in rect.x.floor() as i32..rect.right().ceil() as i32 {
            let before = pixel(plain, x, y);
            let after = pixel(lit, x, y);
            let dr = i64::from(after.0) - i64::from(before.0);
            let dg = i64::from(after.1) - i64::from(before.1);
            let db = i64::from(after.2) - i64::from(before.2);
            if dr.abs().max(dg.abs()).max(db.abs()) > 3 {
                changed += 1;
                red += dr;
                green += dg;
                blue += db;
            }
        }
    }
    (changed, red, green, blue)
}

#[test]
fn focused_and_hovered_rows_glow_text_columns_without_rectangular_fill() {
    let mut plain = sample_window(false, 620.0, 390.0);
    plain.select(None);
    let plain_img = render_rgba(&plain, 1.0);
    let layout = compute_layout(&plain);
    let list = layout.list.unwrap();
    let columns = layout.columns.unwrap();
    let index = 1;
    let row = row_rect(list, index, plain.scroll.offset);
    let size_column = columns.size_column.unwrap();
    let modified_column = columns.modified_column.unwrap();
    let column_rects = [
        (
            "name",
            Rect::new(
                columns.name_column.x,
                row.y,
                columns.name_column.width,
                row.height,
            ),
        ),
        (
            "size",
            Rect::new(size_column.x, row.y, size_column.width, row.height),
        ),
        (
            "modified",
            Rect::new(modified_column.x, row.y, modified_column.width, row.height),
        ),
    ];
    let mut selected = sample_window(false, 620.0, 390.0);
    selected.select(Some(index));
    let selected_img = render_rgba(&selected, 1.0);
    let mut hovered = sample_window(false, 620.0, 390.0);
    hovered.selection = None;
    hovered.hover_row = Some(index);
    let hovered_img = render_rgba(&hovered, 1.0);

    for (label, rect) in column_rects {
        let (changed, red, green, blue) = glow_delta_stats(&plain_img, &selected_img, rect);
        assert!(
            changed > 20,
            "{label} focused row paints glow pixels: {changed}"
        );
        assert!(
            blue > green && green > red && blue > 0,
            "{label} focused glow is blue: r={red} g={green} b={blue}"
        );
        let (changed, red, green, blue) = glow_delta_stats(&plain_img, &hovered_img, rect);
        assert!(
            changed > 20,
            "{label} hovered row paints glow pixels: {changed}"
        );
        let spread = (red - green)
            .abs()
            .max((green - blue).abs())
            .max((red - blue).abs());
        let total = red.abs() + green.abs() + blue.abs();
        assert!(
            red > 0 && green > 0 && blue > 0 && spread * 4 <= total,
            "{label} hover glow is white: r={red} g={green} b={blue}"
        );
    }

    let mid_y = (row.y + row.height * 0.5) as i32;
    for (x, y) in [
        ((row.x + 1.0) as i32, mid_y),
        ((row.right() - 1.0) as i32, mid_y),
        ((row.x + 3.0) as i32, (row.y + 3.0) as i32),
        ((row.right() - 3.0) as i32, (row.bottom() - 3.0) as i32),
    ] {
        let before = pixel(&plain_img, x, y);
        for (state, image) in [("selected", &selected_img), ("hovered", &hovered_img)] {
            let after = pixel(image, x, y);
            let delta = (i64::from(after.0) - i64::from(before.0))
                .abs()
                .max((i64::from(after.1) - i64::from(before.1)).abs())
                .max((i64::from(after.2) - i64::from(before.2)).abs());
            assert!(
                delta < 3,
                "{state} row paints no rectangular fill at ({x},{y}): {before:?} -> {after:?}"
            );
        }
    }

    let mut both = sample_window(false, 620.0, 390.0);
    both.select(Some(index));
    both.hover_row = Some(index);
    let both_img = render_rgba(&both, 1.0);
    assert_eq!(
        both_img.3, selected_img.3,
        "focused selection glow wins over hover glow on the same row"
    );
}

#[test]
fn multi_selection_rows_glow_blue_and_hovered_row_glows_white() {
    let mut plain = sample_window(false, 620.0, 390.0);
    plain.select(None);
    let plain_img = render_rgba(&plain, 1.0);
    let layout = compute_layout(&plain);
    let list = layout.list.unwrap();
    let columns = layout.columns.unwrap();
    let mut multi = sample_window(false, 620.0, 390.0);
    multi.select(Some(1));
    multi.picked = multi.rows[0..2]
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    multi.hover_row = Some(2);
    let multi_img = render_rgba(&multi, 1.0);
    for index in [0usize, 1] {
        let row = row_rect(list, index, multi.scroll.offset);
        let rect = Rect::new(
            columns.name_column.x,
            row.y,
            columns.name_column.width,
            row.height,
        );
        let (changed, red, green, blue) = glow_delta_stats(&plain_img, &multi_img, rect);
        assert!(changed > 10, "selected row {index} glows: {changed}");
        assert!(
            blue > green && green > red && blue > 0,
            "selected row {index} glow is blue: r={red} g={green} b={blue}"
        );
    }
    let hover_row = row_rect(list, 2, multi.scroll.offset);
    let size = columns.size_column.unwrap();
    let rect = Rect::new(size.x, hover_row.y, size.width, hover_row.height);
    let (changed, red, green, blue) = glow_delta_stats(&plain_img, &multi_img, rect);
    assert!(changed > 10, "hovered row glows: {changed}");
    let spread = (red - green)
        .abs()
        .max((green - blue).abs())
        .max((red - blue).abs());
    let total = red.abs() + green.abs() + blue.abs();
    assert!(
        red > 0 && green > 0 && blue > 0 && spread * 4 <= total,
        "hovered non-selected row glow is white: r={red} g={green} b={blue}"
    );
}

#[test]
fn focused_row_text_paints_selection_blue_and_hover_keeps_ink() {
    let mut plain = sample_window(false, 620.0, 390.0);
    plain.select(None);
    let layout = compute_layout(&plain);
    let list = layout.list.unwrap();
    let columns = layout.columns.unwrap();
    let index = 1;
    let row = row_rect(list, index, plain.scroll.offset);
    let size_column = columns.size_column.unwrap();
    let modified_column = columns.modified_column.unwrap();
    let column_rects = [
        (
            "name",
            Rect::new(
                columns.name_column.x,
                row.y,
                columns.name_column.width,
                row.height,
            ),
        ),
        (
            "size",
            Rect::new(size_column.x, row.y, size_column.width, row.height),
        ),
        (
            "modified",
            Rect::new(modified_column.x, row.y, modified_column.width, row.height),
        ),
    ];
    let selection = plain.style.selection;
    let expected = (
        (selection.r * 255.0).round() as i32,
        (selection.g * 255.0).round() as i32,
        (selection.b * 255.0).round() as i32,
    );
    assert_eq!(expected, (138, 181, 247));
    let blue_ink = |image: &(i32, i32, usize, Vec<u8>), rect: Rect| -> (usize, usize) {
        let mut bright = 0usize;
        let mut matching = 0usize;
        for y in rect.y.floor() as i32..rect.bottom().ceil() as i32 {
            for x in rect.x.floor() as i32..rect.right().ceil() as i32 {
                let (r, g, b, a) = pixel(image, x, y);
                if a == 255 && b >= 200 && g >= 140 && r >= 90 && i32::from(b) > i32::from(r) + 40 {
                    bright += 1;
                    if (i32::from(r) - expected.0).abs() <= 16
                        && (i32::from(g) - expected.1).abs() <= 16
                        && (i32::from(b) - expected.2).abs() <= 16
                    {
                        matching += 1;
                    }
                }
            }
        }
        (bright, matching)
    };
    let mut selected = sample_window(false, 620.0, 390.0);
    selected.select(Some(index));
    let selected_img = render_rgba(&selected, 1.0);
    let mut hovered = sample_window(false, 620.0, 390.0);
    hovered.select(None);
    hovered.hover_row = Some(index);
    let hovered_img = render_rgba(&hovered, 1.0);
    for (label, rect) in column_rects {
        let (bright, matching) = blue_ink(&selected_img, rect);
        assert!(bright > 0, "{label} focused text paints blue ink: {bright}");
        assert!(
            matching > 0,
            "{label} focused text uses selection blue {expected:?}: {matching} matching pixels"
        );
        let (hover_bright, _) = blue_ink(&hovered_img, rect);
        assert_eq!(
            hover_bright, 0,
            "{label} hovered row keeps neutral ink under white glow"
        );
    }
}

#[test]
fn browser_render_is_byte_identical_and_scales() {
    let window = sample_window(false, 620.0, 390.0);
    let first = render_browser_png(&window, 2.0).unwrap();
    let second = render_browser_png(&window, 2.0).unwrap();
    assert_eq!(first, second);
    assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
    let surface = render_rgba(&window, 1.0);
    assert_eq!((surface.0, surface.1), (620, 390));
    let scaled = render_rgba(&window, 2.0);
    assert_eq!((scaled.0, scaled.1), (1240, 780));
}

#[test]
fn browser_empty_error_and_hidden_states_change_the_frame() {
    let mut window = sample_window(false, 620.0, 390.0);
    let mut blank = BrowserWindow::new(2, "/tmp/demo", sample_options());
    blank.set_error(Some("No such file or directory".into()));
    assert_eq!(blank.status_text(), "error: no such file or directory");
    assert_eq!(blank.empty_text(), "cannot read this folder");
    let hidden_window = sample_window(true, 620.0, 390.0);
    let rows = window.rows.len();
    assert_eq!(rows, 3);
    assert_eq!(hidden_window.rows.len(), 4);
    let plain_bytes = render_browser_png(&window, 1.0).unwrap();
    let hidden_bytes = render_browser_png(&hidden_window, 1.0).unwrap();
    assert_ne!(plain_bytes, hidden_bytes);
    let empty_bytes = render_browser_png(&blank, 1.0).unwrap();
    assert_ne!(plain_bytes, empty_bytes);
    window.items.clear();
    window.rerender();
    let cleared = render_browser_png(&window, 1.0).unwrap();
    assert_ne!(cleared, plain_bytes);
}

#[test]
fn browser_preview_side_and_full_modes_change_layout() {
    let mut options = sample_options();
    options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Pane,
        width: 260,
    };
    let mut pane_window = BrowserWindow::new(3, "/tmp/demo", options);
    pane_window.items = sample_entries();
    pane_window.preview_session = PreviewSession { enabled: true };
    pane_window.rerender();
    let layout = compute_layout(&pane_window);
    assert_eq!(layout.preview.as_ref().unwrap().pane.width, 268.0);
    assert_eq!(layout.list.unwrap().width, 342.0);
    assert_eq!(layout.divider_x, Some(350.0));
    let pane_image = render_rgba(&pane_window, 1.0);
    assert_eq!((pane_image.0, pane_image.1), (620, 390));

    let mut full_options = sample_options();
    full_options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Full,
        width: 260,
    };
    let mut full_window = BrowserWindow::new(4, "/tmp/demo", full_options);
    full_window.items = sample_entries();
    full_window.preview_session = PreviewSession { enabled: true };
    full_window.rerender();
    assert!(full_window.is_full());
    let full_layout = compute_layout(&full_window);
    assert!(full_layout.list.is_none());
    assert_eq!(full_layout.preview.as_ref().unwrap().pane, full_layout.body);
    let full_image = render_rgba(&full_window, 1.0);
    assert_eq!((full_image.0, full_image.1), (620, 390));
}

#[test]
fn decoded_still_preview_hides_open_row_and_fills_the_viewport() {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-files-render-still-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let png = HeadlessSurface::render_png(RenderTarget::new(40.0, 20.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 40.0, 20.0),
            Paint::new(0.8, 0.2, 0.2, 1.0),
        );
    })
    .unwrap();
    let image_path = dir.join("shot.png");
    std::fs::write(&image_path, &png).unwrap();
    let note_path = dir.join("note.txt");
    std::fs::write(&note_path, b"hello").unwrap();
    let mut options = sample_options();
    options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Pane,
        width: 260,
    };
    let mut window = BrowserWindow::new(7, "/tmp/demo", options);
    window.preview_session = PreviewSession { enabled: true };
    let make = |name: &str, path: &std::path::Path, is_dir: bool, size: u64| -> DirEntry {
        DirEntry {
            name: name.into(),
            display_name: name.into(),
            path: path.to_string_lossy().into_owned(),
            kind: if is_dir {
                crate::fs::EntryKind::Directory
            } else {
                crate::fs::EntryKind::File
            },
            is_dir,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size,
            modified_ms: 1_767_268_800_000,
        }
    };
    window.items = vec![make("shot.png", &image_path, false, png.len() as u64)];
    window.rerender();
    wait_preview(&mut window);
    assert!(matches!(
        window.preview.content,
        PreviewContent::Still { .. }
    ));
    let still_layout = compute_layout(&window);
    let still_preview = still_layout.preview.as_ref().unwrap();
    assert!(still_preview.open_button.is_none());
    assert!(!window.preview.openable);
    let still_view_height = still_preview.view.height;

    window.items = vec![make("note.txt", &note_path, false, 5)];
    window.rerender();
    wait_preview(&mut window);
    let plain_layout = compute_layout(&window);
    let plain_preview = plain_layout.preview.as_ref().unwrap();
    assert!(plain_preview.open_button.is_some());
    assert!(plain_preview.view.height < still_view_height);
    let image = render_rgba(&window, 1.0);
    assert_eq!((image.0, image.1), (620, 390));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn loading_listing_is_blank_and_focused_header_draws_no_border() {
    let mut window = sample_window(false, 620.0, 390.0);
    let base = render_rgba(&window, 1.0);
    window.header_state.focused = Some(WidgetId(BrowserControl::Reload.id()));
    let focused = render_rgba(&window, 1.0);
    assert_eq!(base.3, focused.3);

    window.items.clear();
    window.loading = false;
    window.rerender();
    let empty = render_rgba(&window, 1.0);
    window.loading = true;
    let loading = render_rgba(&window, 1.0);
    assert_ne!(empty.3, loading.3);
    let sample = pixel(&loading, 620 / 2, 45 + 319 / 2);
    let background = pixel(&loading, 620 / 2, 45);
    assert_eq!(sample, background);
}

#[test]
fn narrow_preview_columns_keep_a_name_column_and_clip_to_the_list() {
    let mut options = sample_options();
    options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Pane,
        width: 409,
    };
    let mut narrow = BrowserWindow::new(5, "/tmp/demo", options);
    narrow.items = sample_entries();
    narrow.preview_session = PreviewSession { enabled: true };
    narrow.rerender();
    let layout = compute_layout(&narrow);
    let list = layout.list.unwrap();
    let columns = layout.columns.as_ref().unwrap();
    assert!(columns.name_column.width > 0.0);
    assert!(columns.name_header.width > 0.0);
    assert_eq!(
        list.width,
        columns.name_column.width
            + columns.size_column.unwrap().width
            + columns.modified_column.unwrap().width
    );
    assert_eq!(
        columns.size_column.unwrap().x,
        list.x + columns.name_column.width
    );
    assert_eq!(
        columns.modified_column.unwrap().x,
        list.x + columns.name_column.width + columns.size_column.unwrap().width
    );
    assert_eq!(columns.name_column.right(), columns.size_column.unwrap().x);
    assert_eq!(
        columns.size_column.unwrap().right(),
        columns.modified_column.unwrap().x
    );
    let narrow_image = render_rgba(&narrow, 1.0);
    assert_eq!((narrow_image.0, narrow_image.1), (620, 390));

    let mut min_options = sample_options();
    min_options.width = 520.0;
    min_options.height = 360.0;
    min_options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Pane,
        width: 260,
    };
    let mut minimum = BrowserWindow::new(6, "/tmp/demo", min_options);
    minimum.items = sample_entries();
    minimum.preview_session = PreviewSession { enabled: true };
    minimum.rerender();
    let min_layout = compute_layout(&minimum);
    assert_eq!(min_layout.surface, Rect::new(0.0, 0.0, 520.0, 360.0));
    assert!(min_layout.list.unwrap().width > 0.0);
    let min_columns = min_layout.columns.as_ref().unwrap();
    assert!(min_columns.name_column.width > 0.0);
    assert_eq!(
        min_columns.name_column.right(),
        min_columns.size_column.unwrap().x
    );
    let min_image = render_rgba(&minimum, 1.0);
    assert_eq!((min_image.0, min_image.1), (520, 360));
    let first = render_browser_png(&narrow, 2.0).unwrap();
    let second = render_browser_png(&narrow, 2.0).unwrap();
    assert_eq!(first, second);
}

#[test]
fn breadcrumb_hover_state_and_tail_hit_region_follow_the_path_slot() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.path = "/tmp/demo".into();
    window.path_bar.set_path("/tmp/demo");
    let layout = compute_layout(&window);
    let index = layout
        .segments
        .iter()
        .position(|segment| segment.target.as_ref() == "/tmp")
        .unwrap();
    let plain = render_browser_png(&window, 2.0).unwrap();
    window.hover_segment = Some(index);
    let hovered = render_browser_png(&window, 2.0).unwrap();
    assert_ne!(plain, hovered, "segment hover changes the painted frame");
    let segment = &layout.segments[index];
    assert!(segment.rect.x >= layout.path_area.x);
    assert!(segment.rect.right() <= layout.path_area.right());

    let tail = Rect::new(
        layout.path_area.right() - 2.0,
        layout.path_area.y,
        2.0,
        layout.path_area.height,
    );
    let hits = layout.hit_map(&window);
    assert_eq!(
        hits.hit(point(tail.x + tail.width / 2.0, tail.y + tail.height / 2.0)),
        Some(WidgetId(9))
    );
    let segment_hit = point(
        segment.rect.x + segment.rect.width / 2.0,
        segment.rect.y + segment.rect.height / 2.0,
    );
    assert_eq!(
        hits.hit(segment_hit),
        Some(WidgetId(PATH_SEGMENT_HIT_BASE + index as u64))
    );

    window.path = "/tmp/demo/a-very-long-folder-name-that-overflows-the-slot".into();
    window.path_bar.set_path(window.path.clone());
    let deep = compute_layout(&window);
    assert!(deep.segments[0].rect.x < deep.path_area.x);
    assert!((deep.segments.last().unwrap().rect.right() - deep.path_area.right()).abs() < 1e-6);
    assert!(deep.path_scroll.max_offset > 0.0);
    assert!(deep.path_scroll.left_indicator.is_some());
    assert!(deep.path_scroll.right_indicator.is_none());
    let deep_hits = deep.hit_map(&window);
    assert_ne!(
        deep_hits.hit(point(deep.path_area.right() - 2.0, deep.path_area.y + 4.0)),
        Some(WidgetId(9)),
        "an overflowing breadcrumb has no empty tail"
    );
}

#[test]
fn browser_layout_segments_track_path_and_edit_mode_replaces_them() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.path = "/tmp/demo".into();
    window.path_bar.set_path("/tmp/demo");
    let layout = compute_layout(&window);
    let labels: Vec<&str> = layout
        .segments
        .iter()
        .filter(|segment| !segment.target.is_empty())
        .map(|segment| segment.label.as_ref())
        .collect();
    assert_eq!(labels.len(), 3);
    assert!(labels.contains(&"tmp"));
    assert!(labels.contains(&"demo"));
    let last = layout
        .segments
        .iter()
        .rfind(|segment| segment.target.as_ref() == "/tmp/demo")
        .unwrap();
    assert!(last.current);
    window.path_bar.begin_edit();
    let edit_layout = compute_layout(&window);
    let hits = edit_layout.hit_map(&window);
    assert_eq!(
        hits.hit(point(edit_layout.path_area.x + 4.0, 20.0)),
        Some(WidgetId(9))
    );
}
#[test]
fn live_96dpi_header_columns_and_preview_caps_match_live_metrics() {
    assert_eq!(HEADER_TITLE_FONT_SIZE, LIVE_INHERITED_FONT_SIZE * 0.9);
    let mut window = sample_window(false, 620.0, 390.0);
    window.items = vec![DirEntry {
        name: "00-photo.png".into(),
        display_name: "00-photo.png".into(),
        path: "/tmp/demo/00-photo.png".into(),
        kind: crate::fs::EntryKind::File,
        is_dir: false,
        is_symlink: false,
        is_executable: false,
        hidden: false,
        size: 10 * 1024,
        modified_ms: 0,
    }];
    window.rerender();
    let layout = compute_layout(&window);
    let columns = layout.columns.unwrap();
    assert_eq!(columns.size_column.unwrap().width, 88.0);
    assert_eq!(columns.modified_column.unwrap().width, 93.0);
    assert_eq!(columns.name_column.width, 612.0 - 88.0 - 93.0);

    let rows = vec![
        crate::preview::DetailRow {
            label: "dimensions".into(),
            value: "1600 × 1000".into(),
        },
        crate::preview::DetailRow {
            label: "modified".into(),
            value: "1 Jan 2026 00:00".into(),
        },
    ];
    let ui_style = UiStyle::builtin();
    let natural_label = PREVIEW_DETAIL_LABELS
        .iter()
        .map(|label| text_width(&ui_style, 13.0, label, TextStyleWeight::Normal).ceil())
        .fold(0.0_f64, f64::max);
    assert_eq!(
        preview_detail_label_width(&ui_style, 13.0, &rows, 500.0),
        natural_label
    );
    let narrow = preview_detail_label_width(&ui_style, 13.0, &rows, 120.0);
    assert!(narrow < natural_label);

    let mut options = sample_options();
    options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Pane,
        width: 260,
    };
    let mut folder = BrowserWindow::new(9, "/tmp/demo", options);
    folder.items = sample_entries();
    folder.rerender();
    folder.select(Some(0));
    wait_preview(&mut folder);
    let layout = compute_layout(&folder);
    let button = layout.preview.unwrap().open_button.unwrap();
    assert_eq!((button.width, button.height), (52.0, 30.0));
}

#[test]
fn configured_width_clamps_long_status_and_preview_split_matches_live() {
    let mut options = sample_options();
    options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Pane,
        width: 409,
    };
    let mut window = BrowserWindow::new(8, "/tmp/demo", options);
    let mut items = vec![DirEntry {
        name: "00-photo-landscape-very-long-descriptive-filename-for-preview-testing.png".into(),
        display_name: "00-photo-landscape-very-long-descriptive-filename-for-preview-testing.png"
            .into(),
        path: "/tmp/demo/00-photo-landscape-very-long-descriptive-filename-for-preview-testing.png"
            .into(),
        kind: crate::fs::EntryKind::File,
        is_dir: false,
        is_symlink: false,
        is_executable: false,
        hidden: false,
        size: 10 * 1024,
        modified_ms: 0,
    }];
    for index in 1..20 {
        items.push(DirEntry {
            name: format!("file-{index:02}.txt"),
            display_name: format!("file-{index:02}.txt"),
            path: format!("/tmp/demo/file-{index:02}.txt"),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 1,
            modified_ms: 0,
        });
    }
    window.items = items;
    window.free_space = Some(crate::fs::FreeSpace {
        free: 7_086_000_000,
        total: 8_589_934_592,
    });
    window.rerender();
    window.select(Some(0));
    let status = window.status_text();
    let (_, metrics) = measure_canvas(|canvas| {
        text_layout(
            canvas,
            &UiStyle::builtin(),
            STATUS_FONT_SIZE,
            Paint::new(1.0, 1.0, 1.0, 1.0),
            TextStyleWeight::Normal,
            &status,
        )
    });
    assert!(natural_width(&metrics) + 2.0 * STATUS_PAD_SIDE > 620.0);
    let width = window_width(&window);
    assert_eq!(width, 620.0);
    let layout = compute_layout(&window);
    assert_eq!(layout.surface.width, width);
    let png = render_browser_png(&window, 2.0).unwrap();
    let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&png)).unwrap();
    assert_eq!(surface.width(), (width * 2.0).round() as i32);

    let base = 620.0;
    let list_min = 63.0 + 88.0 + 93.0;
    let seed = (base - 409.0 - PANED_HANDLE_STRIP).max(list_min + PANED_HANDLE_STRIP);
    let position = (seed * width / base).round();
    assert_eq!(layout.divider_x, Some(position - 1.0));
    assert_eq!(layout.list.unwrap().width, position - PANED_HANDLE_STRIP);
    assert_eq!(layout.preview.as_ref().unwrap().pane.x, position + 1.0);
    assert_eq!(
        layout.preview.as_ref().unwrap().pane.width,
        width - position - 1.0
    );

    let mut errored = sample_window(false, 620.0, 390.0);
    errored.set_error(Some(
        format!(
            "error opening directory '/tmp/{}/missing-directory-does-not-exist': no such file or directory",
            "example-long-parent-folder/".repeat(3)
        ),
    ));
    assert_eq!(window_width(&errored), 620.0);
    let error_layout = compute_layout(&errored);
    assert_eq!(error_layout.surface.width, 620.0);
}

#[test]
fn overflowing_path_bar_auto_scrolls_to_end_and_indicators_track_offset() {
    let path = "/tmp/tinshell-fixture/dev/tinshell-rs/crates/tinshell-annotate";
    let mut window = sample_window(false, 620.0, 390.0);
    window.path = path.into();
    window.path_bar.set_path(path);
    let auto = compute_layout(&window);
    let scroll = auto.path_scroll;
    assert!(scroll.max_offset > 0.0);
    assert_eq!(scroll.offset, scroll.max_offset);
    assert!(scroll.left_indicator.is_some());
    assert!(scroll.right_indicator.is_none());
    let left_indicator = scroll.left_indicator.unwrap();
    assert_eq!(left_indicator.width, PATH_INDICATOR_WIDTH);
    assert_eq!(left_indicator.height, PATH_INDICATOR_HEIGHT);
    assert!(left_indicator.height < auto.path_area.height - 4.0);
    let top_gap = left_indicator.y - auto.path_area.y;
    let bottom_gap = auto.path_area.bottom() - left_indicator.bottom();
    assert!(top_gap > 0.0);
    assert!(
        (top_gap - bottom_gap).abs() < 1e-6,
        "pipe is vertically centered"
    );
    let auto_thumb = scroll
        .horizontal_scrollbar
        .expect("overflow scrollbar visible");
    assert_eq!(auto_thumb.height, SCROLLBAR_THIN_WIDTH);
    assert!(auto_thumb.y >= auto.path_area.y && auto_thumb.bottom() <= auto.path_area.bottom());
    assert!((auto_thumb.right() - (auto.path_area.right() - 4.0)).abs() <= 0.01);
    let auto_hits = auto.hit_map(&window);
    let indicator = scroll.left_indicator.unwrap();
    assert!(
        auto_hits
            .regions()
            .iter()
            .all(|region| region.rect != indicator),
        "cut-off pipe has no hit region"
    );
    let indicator_point = point(
        indicator.x + indicator.width / 2.0,
        indicator.y + indicator.height / 2.0,
    );
    assert_eq!(
        auto_hits.cursor_at(indicator_point),
        CursorRole::Default,
        "cut-off pipe keeps default cursor"
    );
    let last = auto.segments.last().unwrap();
    assert!(last.current);
    assert!((last.rect.right() - auto.path_area.right()).abs() < 1e-6);
    assert!(auto.segments[0].rect.x < auto.path_area.x);
    let hits = auto.hit_map(&window);
    let mut checked_visible = 0;
    for (index, segment) in auto.segments.iter().enumerate() {
        let x = segment.rect.x + segment.rect.width / 2.0;
        if x > auto.path_area.x + PATH_INDICATOR_WIDTH
            && x < auto.path_area.right() - PATH_INDICATOR_WIDTH
        {
            assert_eq!(
                hits.hit(point(x, auto.path_area.y + auto.path_area.height / 2.0)),
                Some(WidgetId(PATH_SEGMENT_HIT_BASE + index as u64))
            );
            checked_visible += 1;
        }
    }
    assert!(checked_visible > 0, "auto right end keeps visible segments");

    window.path_scroll = Some(0.0);
    let left = compute_layout(&window);
    assert_eq!(left.path_scroll.offset, 0.0);
    assert_eq!(left.segments[0].rect.x, left.path_area.x);
    assert!(left.segments.last().unwrap().rect.right() > left.path_area.right());
    assert!(left.path_scroll.left_indicator.is_none());
    assert!(left.path_scroll.right_indicator.is_some());
    let left_thumb = left
        .path_scroll
        .horizontal_scrollbar
        .expect("scrollbar visible at left edge");
    assert!((left_thumb.x - (left.path_area.x + 4.0)).abs() <= 0.01);
    assert!((left_thumb.width - auto_thumb.width).abs() <= 0.01);
    assert!(left_thumb.width < left.path_area.width);

    window.path_scroll = Some(left.path_scroll.max_offset / 2.0);
    let middle = compute_layout(&window);
    assert!(middle.path_scroll.offset > 0.0);
    assert!(middle.path_scroll.offset < middle.path_scroll.max_offset);
    assert!(middle.path_scroll.left_indicator.is_some());
    assert!(middle.path_scroll.right_indicator.is_some());
    let middle_thumb = middle
        .path_scroll
        .horizontal_scrollbar
        .expect("scrollbar visible mid-path");
    assert!(middle_thumb.x > left_thumb.x && middle_thumb.x < auto_thumb.x);
    assert!((middle_thumb.width - left_thumb.width).abs() <= 0.01);

    window.path_scroll = Some(1_000_000.0);
    assert_eq!(
        compute_layout(&window).path_scroll.offset,
        scroll.max_offset
    );
    window.path_scroll = Some(-50.0);
    assert_eq!(compute_layout(&window).path_scroll.offset, 0.0);

    window.path_scroll = Some(scroll.max_offset / 2.0);
    window.width = 520.0;
    let narrowed = compute_layout(&window);
    assert!(narrowed.path_scroll.max_offset > scroll.max_offset);
    assert!(narrowed.path_scroll.offset < narrowed.path_scroll.max_offset);
    assert!(narrowed.path_scroll.left_indicator.is_some());
    assert!(narrowed.path_scroll.right_indicator.is_some());
    let narrow_thumb = narrowed
        .path_scroll
        .horizontal_scrollbar
        .expect("resized scrollbar visible");
    assert!(narrow_thumb.width < auto_thumb.width);
    assert!(narrow_thumb.height == SCROLLBAR_THIN_WIDTH);

    window.path_scroll = None;
    window.width = 1200.0;
    let fitted = compute_layout(&window);
    assert_eq!(fitted.path_scroll.max_offset, 0.0);
    assert_eq!(fitted.path_scroll.offset, 0.0);
    assert!(fitted.path_scroll.left_indicator.is_none());
    assert!(fitted.path_scroll.right_indicator.is_none());
    assert_eq!(fitted.path_scroll.horizontal_scrollbar, None);
}

#[test]
fn deep_path_scroll_reuses_cached_segments_and_draws_only_visible_strip() {
    let mut window = sample_window(false, 620.0, 390.0);
    let mut path = String::new();
    for index in 0..240 {
        path.push_str(&format!("/segment-{index:03}"));
    }
    window.path = path.clone();
    window.path_bar.set_path(path);
    let initial = compute_layout(&window);
    assert!(initial.path_scroll.max_offset > 1_000.0);
    let builds = window.render_cache.borrow().path_segment_builds;
    assert_eq!(builds, 1, "deep path widths build once");
    let meta_builds = window.render_cache.borrow().meta_builds;
    let max = initial.path_scroll.max_offset;
    let mut previous_first_x = f64::INFINITY;
    let mut moved = false;
    for step in 0..320 {
        let offset = max * step as f64 / 319.0;
        window.path_scroll = Some(offset);
        let layout = compute_layout(&window);
        assert_eq!(
            window.render_cache.borrow().path_segment_builds,
            builds,
            "scroll step {step} reuses cached segment width/bounds"
        );
        let first_x = layout.segments[0].rect.x;
        if step > 0 {
            assert!(
                first_x < previous_first_x,
                "offset translates cached geometry"
            );
            moved = true;
        }
        previous_first_x = first_x;
    }
    assert!(moved);
    assert_eq!(window.render_cache.borrow().meta_builds, meta_builds);

    window.path_scroll = Some(max / 2.0);
    window.render_cache.borrow_mut().path_drawn_segments = 0;
    let image = render_rgba(&window, 1.0);
    assert_eq!(image.0, 620);
    let drawn = window.render_cache.borrow().path_drawn_segments;
    assert!(
        drawn > 0 && drawn <= 16,
        "deep scroll draws only visible segments: {drawn}"
    );
}

#[test]
fn overflowing_path_bar_paints_thin_scrollbar_at_rest_and_inert_pipes() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.path = "/tmp/a-very-long-folder-name-that-overflows-the-header-path-slot".into();
    window.path_bar.set_path(window.path.clone());
    window.path_scroll = Some(0.0);
    let layout = compute_layout(&window);
    assert_eq!(layout.segments[0].rect.x, layout.path_area.x);
    assert!(layout.segments.last().unwrap().rect.right() > layout.path_area.right());
    let thumb = layout
        .path_scroll
        .horizontal_scrollbar
        .expect("overflow paints horizontal scrollbar at rest");
    assert_eq!(thumb.height, SCROLLBAR_THIN_WIDTH);
    assert!(thumb.y >= layout.path_area.y && thumb.bottom() <= layout.path_area.bottom());
    let image = render_rgba(&window, 1.0);
    let thumb_x = (thumb.x + thumb.width / 2.0).floor() as i32;
    let thumb_y = (thumb.y + thumb.height / 2.0).floor() as i32;
    let background_x = (thumb.x - 4.0).floor() as i32;
    let foreground = pixel(&image, thumb_x, thumb_y);
    let background = pixel(&image, background_x, thumb_y);
    assert_ne!(
        foreground, background,
        "thin horizontal thumb is painted at the bottom of the path strip"
    );
    let right_indicator = layout.path_scroll.right_indicator.unwrap();
    assert_eq!(right_indicator.height, PATH_INDICATOR_HEIGHT);
    let top_gap = right_indicator.y - layout.path_area.y;
    let bottom_gap = layout.path_area.bottom() - right_indicator.bottom();
    assert!(top_gap > 0.0);
    assert!(
        (top_gap - bottom_gap).abs() < 1e-6,
        "pipe is vertically centered"
    );
    let indicator_center = point(
        right_indicator.x + right_indicator.width / 2.0,
        right_indicator.y + right_indicator.height / 2.0,
    );
    let hits = layout.hit_map(&window);
    assert!(
        hits.regions()
            .iter()
            .all(|region| region.rect != right_indicator),
        "inert pipe indicator has no hit region"
    );
    assert_eq!(hits.cursor_at(indicator_center), CursorRole::Default);
    let pipe_pixel_x = (right_indicator.x + right_indicator.width / 2.0).floor() as i32;
    let pipe_y = (layout.path_area.y + layout.path_area.height / 2.0).floor() as i32;
    let plain = render_rgba(&sample_window(false, 620.0, 390.0), 1.0);
    assert_ne!(
        pixel(&image, pipe_pixel_x, pipe_y),
        pixel(&plain, pipe_pixel_x, pipe_y),
        "inert vertical pipe paints at the clipped edge"
    );
    let background_x = (right_indicator.x - 3.0).floor() as i32;
    assert_ne!(
        pixel(&image, pipe_pixel_x, pipe_y),
        pixel(&image, background_x, pipe_y),
        "pipe ink sits inside the shorter indicator band"
    );
    for outside_y in [
        right_indicator.y.floor() as i32 - 2,
        right_indicator.bottom().ceil() as i32 + 2,
    ] {
        assert_eq!(
            pixel(&image, pipe_pixel_x, outside_y),
            pixel(&image, background_x, outside_y),
            "pipe stops short of the path strip edge"
        );
    }
}

#[test]
fn column_header_and_status_filename_hover_paint_glow() {
    let window = sample_window(false, 620.0, 390.0);
    let plain = render_browser_png(&window, 2.0).unwrap();
    let mut header = sample_window(false, 620.0, 390.0);
    header.hover_column = Some(SortKey::Name);
    assert_ne!(render_browser_png(&header, 2.0).unwrap(), plain);
    let mut status = sample_window(false, 620.0, 390.0);
    status.hover_status_name = true;
    assert_ne!(render_browser_png(&status, 2.0).unwrap(), plain);
}

#[test]
fn status_name_and_counts_keep_separator_spacing_across_widths() {
    let ui_style = UiStyle::builtin();
    let long_name = "00-photo-landscape-very-long-descriptive-filename.png";
    for (name, is_dir, width) in [
        ("aur", true, 520.0),
        ("aur", true, 1000.0),
        (long_name, false, 520.0),
        (long_name, false, 1000.0),
    ] {
        let mut window = sample_window(false, width, 390.0);
        let mut items = vec![DirEntry {
            name: name.into(),
            display_name: name.into(),
            path: format!("/tmp/demo/{name}"),
            kind: if is_dir {
                crate::fs::EntryKind::Directory
            } else {
                crate::fs::EntryKind::File
            },
            is_dir,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 10 * 1024,
            modified_ms: 0,
        }];
        for index in 1..20 {
            items.push(DirEntry {
                name: format!("file-{index:02}.txt"),
                display_name: format!("file-{index:02}.txt"),
                path: format!("/tmp/demo/file-{index:02}.txt"),
                kind: crate::fs::EntryKind::File,
                is_dir: false,
                is_symlink: false,
                is_executable: false,
                hidden: false,
                size: 1,
                modified_ms: 0,
            });
        }
        window.items = items;
        window.rerender();
        window.select(Some(0));

        let label = window.status_name_label().unwrap();
        assert_eq!(label, format!("{name}{}", if is_dir { "/" } else { "" }));
        let counts = window.status_counts_text();
        assert!(counts.starts_with("20 items"));
        assert_eq!(
            window.status_text(),
            format!("{label}{STATUS_SEPARATOR}{counts}")
        );

        let layout = compute_layout(&window);
        let name_rect = layout.status_name.unwrap();
        let separator_rect = layout.status_separator.unwrap();
        let counts_rect = layout.status_counts.unwrap();
        assert_eq!(name_rect.x, layout.status.x + STATUS_PAD_SIDE);
        assert_eq!(name_rect.y, layout.status.y + STATUS_PAD_TOP);
        assert_eq!(name_rect.height, STATUS_CONTENT_HEIGHT);
        assert_eq!(separator_rect.x, name_rect.right());
        assert_eq!(counts_rect.x, separator_rect.right());
        assert!(counts_rect.x > name_rect.right());

        let (name_metrics, separator_metrics, counts_metrics) = measure_canvas(|canvas| {
            let measure = |text: &str| {
                text_layout(
                    canvas,
                    &ui_style,
                    STATUS_FONT_SIZE,
                    Paint::new(1.0, 1.0, 1.0, 1.0),
                    TextStyleWeight::Normal,
                    text,
                )
                .1
            };
            (measure(&label), measure(STATUS_SEPARATOR), measure(&counts))
        });
        assert_eq!(name_rect.width, natural_width(&name_metrics));
        assert_eq!(separator_rect.width, natural_width(&separator_metrics));
        assert_eq!(counts_rect.width, natural_width(&counts_metrics));
        assert_eq!(separator_rect.width, counts_rect.x - name_rect.right());

        let name_ink = Rect::new(
            name_rect.x + name_metrics.ink_x,
            name_rect.y,
            name_metrics.ink_width,
            name_metrics.ink_height,
        );
        let separator_ink = Rect::new(
            separator_rect.x + separator_metrics.ink_x,
            separator_rect.y,
            separator_metrics.ink_width,
            separator_metrics.ink_height,
        );
        let counts_ink = Rect::new(
            counts_rect.x + counts_metrics.ink_x,
            counts_rect.y,
            counts_metrics.ink_width,
            counts_metrics.ink_height,
        );
        assert!(separator_metrics.ink_width > 0.0);
        assert!(name_ink.right() < separator_ink.x);
        assert!(separator_ink.right() < counts_ink.x);
        assert!(name_ink.right() < counts_ink.x);

        let hits = layout.hit_map(&window);
        let mid_y = name_rect.y + name_rect.height * 0.5;
        assert_eq!(
            hits.hit(point(name_rect.x + 0.5, mid_y)),
            Some(WidgetId(12))
        );
        assert_eq!(
            hits.hit(point(name_rect.right() - 0.5, mid_y)),
            Some(WidgetId(12))
        );
        assert_eq!(
            hits.hit(point(name_rect.x - 1.0, mid_y)),
            Some(WidgetId(11))
        );
        assert_eq!(
            hits.hit(point(name_rect.right() + 1.0, mid_y)),
            Some(WidgetId(11))
        );
        assert_eq!(
            hits.hit(point(name_rect.x + 0.5, name_rect.y - 1.0)),
            Some(WidgetId(11))
        );
        assert_eq!(
            hits.hit(point(name_rect.x + 0.5, name_rect.bottom() + 1.0)),
            Some(WidgetId(11))
        );
    }
}

#[test]
fn preview_detail_values_share_exact_x_with_single_digit_modified_day() {
    let modified = crate::fs::format_modified_with_offset(1_788_377_460_000, 0).unwrap();
    assert_eq!(modified, "2 Sep 2026 19:31");
    let rows = vec![
        crate::preview::DetailRow {
            label: "dimensions".into(),
            value: "2560 x 1440".into(),
        },
        crate::preview::DetailRow {
            label: "size".into(),
            value: "4.0 KiB".into(),
        },
        crate::preview::DetailRow {
            label: "modified".into(),
            value: modified,
        },
        crate::preview::DetailRow {
            label: "type".into(),
            value: "inode/directory".into(),
        },
        crate::preview::DetailRow {
            label: "note".into(),
            value: "first frame".into(),
        },
        crate::preview::DetailRow {
            label: "kind".into(),
            value: "value".into(),
        },
    ];
    for row in &rows {
        assert!(
            !row.value.starts_with(char::is_whitespace),
            "detail value must not begin with padding: {:?}",
            row.value
        );
    }
    let mut window = sample_window(false, 620.0, 390.0);
    window.preview_session = PreviewSession { enabled: true };
    window.rerender();
    window.preview.details = rows.clone();
    window.preview.openable = true;

    let ui_style = UiStyle::builtin();
    let note_size = (window.style.font_size - 3.0).max(10.0);
    let layout = compute_layout(&window);
    let preview_layout = layout.preview.unwrap();
    let content = preview_layout.details_content.unwrap();
    let row_height = preview_layout.details_row_height;
    let expected_label =
        preview_detail_label_width(&ui_style, note_size, &rows, content.width).ceil();
    assert_eq!(preview_layout.details_label_width, expected_label);
    let expected_value_x = (content.x + expected_label + PANE_DETAILS_COLUMN_SPACING).round();
    assert_eq!(preview_layout.details_value_x, expected_value_x);
    assert_eq!(preview_layout.details_value_x.fract(), 0.0);

    let mut previous_y = None;
    for (index, row) in rows.iter().enumerate() {
        let (label_rect, value_rect) = preview_layout.details_row_geometry(index).unwrap();
        assert_eq!(value_rect.x, preview_layout.details_value_x);
        assert_eq!(value_rect.x, expected_value_x);
        assert_eq!(value_rect.x.fract(), 0.0);
        assert_eq!(label_rect.x, content.x);
        assert_eq!(label_rect.width, preview_layout.details_label_width);
        assert_eq!(
            value_rect.x - label_rect.right(),
            PANE_DETAILS_COLUMN_SPACING
        );
        assert!(
            text_width(&ui_style, note_size, &row.label, TextStyleWeight::Normal,).ceil()
                <= label_rect.width
        );
        assert_eq!(label_rect.y, value_rect.y);
        assert_eq!(label_rect.height, row_height);
        assert_eq!(value_rect.height, row_height);
        if let Some(previous) = previous_y {
            assert_eq!(
                label_rect.y - previous,
                row_height + PANE_DETAILS_ROW_SPACING
            );
        }
        previous_y = Some(label_rect.y);
    }
}

#[test]
fn preview_detail_columns_stay_fixed_across_value_lengths_and_fit_labels() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.preview_session = PreviewSession { enabled: true };
    window.rerender();
    let short_rows = vec![
        crate::preview::DetailRow {
            label: "name".into(),
            value: "a".into(),
        },
        crate::preview::DetailRow {
            label: "dimensions".into(),
            value: "1 × 1".into(),
        },
        crate::preview::DetailRow {
            label: "size".into(),
            value: "1 B".into(),
        },
        crate::preview::DetailRow {
            label: "modified".into(),
            value: "1 Jan 2026 00:00".into(),
        },
        crate::preview::DetailRow {
            label: "type".into(),
            value: "image/png".into(),
        },
    ];
    let long_rows = vec![
        crate::preview::DetailRow {
            label: "name".into(),
            value: "a-very-long-file-name-that-wraps-or-ellipsizes-in-the-value-column.png".into(),
        },
        crate::preview::DetailRow {
            label: "dimensions".into(),
            value: "12345 × 67890".into(),
        },
        crate::preview::DetailRow {
            label: "size".into(),
            value: "1023.9 GiB".into(),
        },
        crate::preview::DetailRow {
            label: "modified".into(),
            value: "31 Dec 2026 23:59".into(),
        },
        crate::preview::DetailRow {
            label: "type".into(),
            value: "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
        },
    ];
    window.preview.details = short_rows;
    window.preview.openable = false;
    let short = compute_layout(&window).preview.unwrap();
    window.preview.details = long_rows;
    let long = compute_layout(&window).preview.unwrap();
    assert_eq!(short.details_label_width, long.details_label_width);
    assert_eq!(short.details_value_x, long.details_value_x);
    assert_eq!(
        short.details_row_geometry(0).unwrap().0.x,
        long.details_row_geometry(0).unwrap().0.x
    );
    assert_eq!(
        short.details_row_geometry(0).unwrap().1.x,
        long.details_row_geometry(0).unwrap().1.x
    );
    let ui_style = UiStyle::builtin();
    let note_size = (window.style.font_size - 3.0).max(10.0);
    for label in ["name", "dimensions", "modified"] {
        assert!(
            text_width(&ui_style, note_size, label, TextStyleWeight::Normal).ceil()
                <= short.details_label_width,
            "fixed label column fits {label} without ellipsis"
        );
    }
}

#[test]
fn loading_placeholder_is_dots_only_centered_on_image_view() {
    for (window_width, window_height, mode, image_width, image_height, rows) in [
        (620.0, 390.0, PreviewMode::Pane, 40, 20, 4usize),
        (520.0, 600.0, PreviewMode::Pane, 20, 40, 4usize),
        (900.0, 360.0, PreviewMode::Full, 120, 30, 4usize),
        (620.0, 700.0, PreviewMode::Full, 30, 120, 12usize),
    ] {
        let mut window = sample_window(false, window_width, window_height);
        window.preview.enabled = true;
        window.preview.mode = mode;
        window.preview.width = 260.0;
        window.preview.current = window.selected().cloned();
        let mut details = still_preview_details();
        while details.len() < rows {
            let index = details.len();
            details.push(crate::preview::DetailRow {
                label: format!("label-{index}"),
                value: format!("value-{index}"),
            });
        }
        details.truncate(rows);
        window.preview.details = details;
        window.preview.details_scroll.offset = 40.0;
        window.preview.openable = false;
        window.preview.content = PreviewContent::Loading { frame: 2 };
        let loading_layout = compute_layout(&window);
        let preview_layout = loading_layout.preview.as_ref().unwrap();
        assert!(preview_layout.placeholder_glyph_ink.is_none());
        let label = preview_layout.placeholder_label_ink.unwrap();
        let view = preview_layout.view;
        assert!(label.width > 0.0 && label.height > 0.0);
        assert!(
            (label.x + label.width / 2.0 - (view.x + view.width / 2.0)).abs() <= 0.51,
            "loading dots horizontally centered on image view"
        );
        assert!(
            (label.y + label.height / 2.0 - (view.y + view.height / 2.0)).abs() <= 0.51,
            "loading dots vertically centered on image view"
        );
        let loading = preview_layout.loading_dots.unwrap();
        let dots = loading.rects;
        assert_eq!(loading.glow_dot, 2);
        let min_x = dots.iter().map(|rect| rect.x).fold(f64::INFINITY, f64::min);
        let max_x = dots
            .iter()
            .map(|rect| rect.right())
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = dots.iter().map(|rect| rect.y).fold(f64::INFINITY, f64::min);
        let max_y = dots
            .iter()
            .map(|rect| rect.bottom())
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            ((min_x + max_x) / 2.0 - (view.x + view.width / 2.0)).abs() <= 1.01,
            "three-dot bounds horizontally centered on image view"
        );
        assert!(
            ((min_y + max_y) / 2.0 - (view.y + view.height / 2.0)).abs() <= 1.01,
            "three-dot bounds vertically centered on image view"
        );
        let surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, image_width, image_height).unwrap();
        window.preview.content = PreviewContent::Still {
            surface: std::rc::Rc::new(surface),
            width: image_width as u32,
            height: image_height as u32,
        };
        let still_layout = compute_layout(&window);
        let still_preview = still_layout.preview.unwrap();
        assert_eq!(still_preview.view, view);
        assert_eq!(
            still_preview.details_content_height,
            window.preview.details.len() as f64 * still_preview.details_row_height
                + (window.preview.details.len() as f64 - 1.0) * PANE_DETAILS_ROW_SPACING
        );
        let fitted = still_preview_dest(
            f64::from(image_width),
            f64::from(image_height),
            still_preview.view,
        );
        assert!(
            (label.x + label.width / 2.0 - (fitted.x + fitted.width / 2.0)).abs() <= 1.01,
            "placeholder center equals final image destination center horizontally"
        );
        assert!(
            (label.y + label.height / 2.0 - (fitted.y + fitted.height / 2.0)).abs() <= 1.01,
            "placeholder center equals final image destination center vertically"
        );
    }
}

fn dot_pixel_score(image: &(i32, i32, usize, Vec<u8>), rect: Rect) -> u32 {
    let mut best = 0u32;
    for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
        for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
            let px = pixel(image, x, y);
            let score = u32::from(px.0) + u32::from(px.1) + u32::from(px.2) + u32::from(px.3);
            best = best.max(score);
        }
    }
    best
}

#[test]
fn loading_placeholder_shows_three_dots_with_ping_pong_glow() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.preview.enabled = true;
    window.preview.mode = PreviewMode::Pane;
    window.preview.width = 260.0;
    window.preview.current = window.selected().cloned();
    window.preview.details = still_preview_details();
    window.preview.openable = false;
    let mut first_dots: Option<[Rect; 3]> = None;
    let expected_glow = [0usize, 1, 2, 1, 0, 1];
    for (step, expected_dot) in expected_glow.into_iter().enumerate() {
        window.preview.content = PreviewContent::Loading { frame: step as u8 };
        let layout = compute_layout(&window);
        let preview = layout.preview.as_ref().unwrap();
        let loading = preview.loading_dots.expect("three loading dots");
        let dots = loading.rects;
        assert_eq!(
            loading.glow_dot, expected_dot,
            "glow ping-pongs left-middle-right-middle-left-middle"
        );
        match first_dots {
            None => first_dots = Some(dots),
            Some(first) => assert_eq!(dots, first, "dots stay fixed at every phase"),
        }
        let view = preview.view;
        let image = render_rgba(&window, 1.0);
        let background = pixel(
            &image,
            (view.x + 2.0).floor() as i32,
            (view.y + 2.0).floor() as i32,
        );
        let background_score = u32::from(background.0)
            + u32::from(background.1)
            + u32::from(background.2)
            + u32::from(background.3);
        let scores: Vec<u32> = dots
            .iter()
            .map(|rect| dot_pixel_score(&image, *rect))
            .collect();
        for (index, score) in scores.iter().enumerate() {
            assert!(
                *score > background_score + 30,
                "dot {index} stays visible at phase {step}: {score} vs {background_score}"
            );
        }
        let brightest = scores
            .iter()
            .enumerate()
            .max_by_key(|(_, score)| **score)
            .map(|(index, _)| index)
            .unwrap();
        assert_eq!(
            brightest, expected_dot,
            "phase {step} glows the expected dot: scores={scores:?}"
        );
        assert!(
            scores[expected_dot] > scores[(expected_dot + 1) % 3] + 20,
            "active dot is clearly brighter at phase {step}: {scores:?}"
        );
    }
}

#[test]
fn deferred_still_load_reserves_details_for_identical_view_center() {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-files-deferred-center-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let png = HeadlessSurface::render_png(RenderTarget::new(40.0, 20.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 40.0, 20.0),
            Paint::new(0.8, 0.2, 0.2, 1.0),
        );
    })
    .unwrap();
    let image_path = dir.join("shot.png");
    std::fs::write(&image_path, &png).unwrap();
    let mut options = sample_options();
    options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Pane,
        width: 260,
    };
    let mut window = BrowserWindow::new(14, dir.to_string_lossy(), options);
    window.preview_session = PreviewSession { enabled: true };
    window.items = vec![DirEntry {
        name: "shot.png".into(),
        display_name: "shot.png".into(),
        path: image_path.to_string_lossy().into_owned(),
        kind: crate::fs::EntryKind::File,
        is_dir: false,
        is_symlink: false,
        is_executable: false,
        hidden: false,
        size: png.len() as u64,
        modified_ms: 1_767_268_800_000,
    }];
    window.rerender();
    assert!(matches!(
        window.preview.content,
        PreviewContent::Loading { .. }
    ));
    assert!(
        window
            .preview
            .details
            .iter()
            .any(|row| row.label == "dimensions" && row.value == "40 × 20")
    );
    let loading_layout = compute_layout(&window);
    let loading_preview = loading_layout.preview.as_ref().unwrap();
    let label = loading_preview.placeholder_label_ink.unwrap();
    let loading_view = loading_preview.view;
    wait_preview(&mut window);
    assert!(matches!(
        window.preview.content,
        PreviewContent::Still { .. }
    ));
    let still_layout = compute_layout(&window);
    let still_preview = still_layout.preview.as_ref().unwrap();
    assert_eq!(still_preview.view, loading_view);
    let dest = still_preview_dest(40.0, 20.0, still_preview.view);
    assert!((label.x + label.width / 2.0 - (dest.x + dest.width / 2.0)).abs() <= 1.01);
    assert!((label.y + label.height / 2.0 - (dest.y + dest.height / 2.0)).abs() <= 1.01);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn still_preview_image_destination_is_centered_in_view() {
    for (window_width, window_height, mode, image_width, image_height) in [
        (620.0, 390.0, PreviewMode::Pane, 40, 20),
        (520.0, 600.0, PreviewMode::Pane, 20, 40),
        (900.0, 360.0, PreviewMode::Full, 120, 30),
        (620.0, 700.0, PreviewMode::Full, 30, 120),
    ] {
        let mut window = sample_window(false, window_width, window_height);
        window.preview.enabled = true;
        window.preview.mode = mode;
        window.preview.width = 260.0;
        window.preview.current = window.selected().cloned();
        window.preview.details = still_preview_details();
        window.preview.openable = false;
        let surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, image_width, image_height).unwrap();
        window.preview.content = PreviewContent::Still {
            surface: std::rc::Rc::new(surface),
            width: image_width as u32,
            height: image_height as u32,
        };
        let layout = compute_layout(&window);
        let preview_layout = layout.preview.unwrap();
        let view = preview_layout.view;
        let dest = still_preview_dest(f64::from(image_width), f64::from(image_height), view);
        assert!(dest.x >= view.x && dest.right() <= view.right() + 0.001);
        assert!(dest.y >= view.y && dest.bottom() <= view.bottom() + 0.001);
        assert!(
            (dest.x + dest.width / 2.0 - (view.x + view.width / 2.0)).abs() <= 0.51,
            "image horizontally centered for {window_width}x{window_height} {mode:?}"
        );
        assert!(
            (dest.y + dest.height / 2.0 - (view.y + view.height / 2.0)).abs() <= 0.51,
            "image vertically centered for {window_width}x{window_height} {mode:?}"
        );
    }
}

#[test]
fn drop_target_pulse_schedules_frames_and_clears_to_idle() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.select(None);
    let hub = crate::listing::ListingHub::new();
    assert!(window.set_drop_hover(Some(DropHoverTarget::Row(1)), 1_000));
    assert_eq!(window.drop_target, Some(DropHoverTarget::Row(1)));
    assert_eq!(window.drop_pulse_deadline_ms(), Some(1_016));
    assert_eq!(window.drop_pulse_phase(), 0.0);
    assert!((window.drop_pulse_alpha() - 1.0).abs() < 1e-6);
    window.tick(1_048, &hub);
    assert_eq!(window.drop_pulse_deadline_ms(), Some(1_064));
    assert!((window.drop_pulse_phase() - 48.0 / 1280.0).abs() < 1e-6);
    assert!((0.45..1.0).contains(&window.drop_pulse_alpha()));
    window.tick(1_640, &hub);
    assert!((window.drop_pulse_phase() - 0.5).abs() < 1e-6);
    assert!((window.drop_pulse_alpha() - 0.45).abs() < 1e-6);
    window.clear_drop_hover();
    assert_eq!(window.drop_target, None);
    assert_eq!(window.drop_pulse_deadline_ms(), None);
    window.tick(1_400, &hub);
    assert_eq!(window.drop_pulse_deadline_ms(), None);
}

#[test]
fn drop_target_glow_paints_valid_targets_and_clears() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.select(None);
    let layout = compute_layout(&window);
    let list = layout.list.unwrap();
    let row = row_rect(list, 1, window.scroll.offset);
    let plain = render_rgba(&window, 1.0);
    window.set_drop_hover(Some(DropHoverTarget::Row(1)), 1_000);
    let row_lit = render_rgba(&window, 1.0);
    let mut row_changed = 0usize;
    for y in row.y as i32..row.bottom() as i32 {
        for x in row.x as i32..row.right() as i32 {
            if pixel(&plain, x, y) != pixel(&row_lit, x, y) {
                row_changed += 1;
            }
        }
    }
    assert!(row_changed > 20, "drop row target glows: {row_changed}");
    window.tick(1_320, &crate::listing::ListingHub::new());
    let row_dim = render_rgba(&window, 1.0);
    assert_ne!(row_lit.3, row_dim.3, "pulse phase changes rendered glow");
    window.clear_drop_hover();
    let cleared = render_rgba(&window, 1.0);
    assert_eq!(
        plain.3, cleared.3,
        "clearing the drop target restores the frame"
    );

    let segment_index = layout
        .segments
        .iter()
        .position(|segment| !segment.target.is_empty())
        .expect("path segment");
    let segment_plain = render_rgba(&window, 1.0);
    window.set_drop_hover(
        Some(DropHoverTarget::BreadcrumbSegment(segment_index)),
        1_000,
    );
    let segment_lit = render_rgba(&window, 1.0);
    assert_ne!(segment_plain.3, segment_lit.3, "breadcrumb segment glows");
    window.clear_drop_hover();

    let background_plain = render_rgba(&window, 1.0);
    window.set_drop_hover(Some(DropHoverTarget::ListingBackground), 1_000);
    let background_lit = render_rgba(&window, 1.0);
    assert_ne!(
        background_plain.3, background_lit.3,
        "listing background glows"
    );
    let edge_x = (list.x + 2.0) as i32;
    let edge_y = (list.bottom() - 2.0) as i32;
    let before = pixel(&background_plain, edge_x, edge_y);
    let after = pixel(&background_lit, edge_x, edge_y);
    assert!(
        after.0 > before.0 || after.1 > before.1 || after.2 > before.2,
        "listing edge glow brightens: {before:?} -> {after:?}"
    );
    window.clear_drop_hover();

    let mut menu_window = sample_window(false, 620.0, 390.0);
    let arrow_index = compute_layout(&menu_window)
        .segments
        .iter()
        .position(|segment| segment.target.is_empty())
        .unwrap();
    menu_window.breadcrumb_menu = Some(BreadcrumbMenu {
        arrow_index,
        parent: "/".into(),
        entries: vec![crate::browser::BreadcrumbEntry {
            label: "alpha".into(),
            path: "/alpha".into(),
            current: false,
        }],
        scroll_offset: 0.0,
        horizontal_scroll_offset: 0.0,
    });
    menu_window.select(None);
    let menu_plain = render_rgba(&menu_window, 1.0);
    menu_window.set_drop_hover(Some(DropHoverTarget::BreadcrumbPopupRow(0)), 1_000);
    let menu_lit = render_rgba(&menu_window, 1.0);
    assert_ne!(menu_plain.3, menu_lit.3, "breadcrumb popup row glows");
    menu_window.clear_drop_hover();
    let menu_cleared = render_rgba(&menu_window, 1.0);
    assert_eq!(menu_plain.3, menu_cleared.3);
}

#[test]
fn animated_preview_paints_current_frame_and_updates_on_tick() {
    use tinshell_media::animated::{AnimatedPlayer, AnimationFrame};
    let frames = vec![
        AnimationFrame {
            delay_ms: 100,
            width: 4,
            height: 2,
            rgba: [255u8, 0, 0, 255].repeat(8),
        },
        AnimationFrame {
            delay_ms: 100,
            width: 4,
            height: 2,
            rgba: [0u8, 0, 255, 255].repeat(8),
        },
    ];
    let mut player = AnimatedPlayer::from_frames(frames, u32::MAX).unwrap();
    player.start();
    let mut window = sample_window(false, 620.0, 390.0);
    window.preview.enabled = true;
    window.preview.mode = PreviewMode::Pane;
    window.preview.width = 260.0;
    window.preview.details = still_preview_details();
    window.preview.openable = false;
    window.preview.content = PreviewContent::Animated {
        player,
        width: 4,
        height: 2,
    };
    let layout = compute_layout(&window);
    let view = layout.preview.unwrap().view;
    let (cx, cy) = (
        (view.x + view.width / 2.0) as i32,
        (view.y + view.height / 2.0) as i32,
    );
    let first = render_rgba(&window, 1.0);
    let first_pixel = pixel(&first, cx, cy);
    assert!(
        first_pixel.0 > 200 && first_pixel.2 < 50,
        "first animated frame paints red: {first_pixel:?}"
    );
    match &mut window.preview.content {
        PreviewContent::Animated { player, .. } => {
            assert!(
                player.tick(100).is_some(),
                "animation advances to frame two"
            );
            assert_eq!(player.current_index(), 1);
        }
        other => panic!("expected animated preview, got {other:?}"),
    }
    let second = render_rgba(&window, 1.0);
    let second_pixel = pixel(&second, cx, cy);
    assert!(
        second_pixel.2 > 200 && second_pixel.0 < 50,
        "second animated frame paints blue: {second_pixel:?}"
    );
    assert_ne!(first.3, second.3);
    let repeat = render_rgba(&window, 1.0);
    assert_eq!(second.3, repeat.3, "unchanged frame renders stable bytes");
}

#[test]
fn preview_animation_deadline_pauses_when_unfocused_and_stops_on_teardown() {
    use tinshell_media::animated::{AnimatedPlayer, AnimationFrame};
    let frames = vec![
        AnimationFrame {
            delay_ms: 100,
            width: 2,
            height: 1,
            rgba: [255u8, 0, 0, 255].repeat(2),
        },
        AnimationFrame {
            delay_ms: 100,
            width: 2,
            height: 1,
            rgba: [0u8, 0, 255, 255].repeat(2),
        },
    ];
    let mut player = AnimatedPlayer::from_frames(frames, u32::MAX).unwrap();
    player.start();
    let mut window = sample_window(false, 620.0, 390.0);
    window.preview.enabled = true;
    window.preview.width = 260.0;
    window.preview.content = PreviewContent::Animated {
        player,
        width: 2,
        height: 1,
    };
    let hub = crate::listing::ListingHub::new();
    assert_eq!(window.preview_deadline_ms(), Some(0));
    window.tick(50, &hub);
    assert_eq!(window.preview_deadline_ms(), Some(150));
    window.focused = false;
    assert_eq!(window.preview_deadline_ms(), None);
    window.tick(150, &hub);
    let frame_index = |window: &BrowserWindow| match &window.preview.content {
        PreviewContent::Animated { player, .. } => player.current_index(),
        other => panic!("expected animated preview, got {other:?}"),
    };
    assert_eq!(frame_index(&window), 0, "unfocused preview pauses frames");
    window.focused = true;
    assert_eq!(window.preview_deadline_ms(), Some(0));
    window.tick(200, &hub);
    assert_eq!(window.preview_deadline_ms(), Some(300));
    window.tick(300, &hub);
    assert_eq!(frame_index(&window), 1);
    assert_eq!(window.preview_deadline_ms(), Some(400));
    window.teardown();
    assert_eq!(window.preview_deadline_ms(), None);
    assert!(matches!(window.preview.content, PreviewContent::Empty));
}

#[test]
fn preview_details_pad_align_rows_and_scrollbar_tracks_scroll() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.preview_session = PreviewSession { enabled: true };
    window.rerender();
    let rows: Vec<crate::preview::DetailRow> = (0..14)
        .map(|index| crate::preview::DetailRow {
            label: match index % 3 {
                0 => "modified".to_string(),
                1 => "size".to_string(),
                _ => "type".to_string(),
            },
            value: format!("value-{index}"),
        })
        .collect();
    window.preview.details = rows.clone();
    window.preview.openable = true;

    let ui_style = UiStyle::builtin();
    let note_size = (window.style.font_size - 3.0).max(10.0);
    let layout = compute_layout(&window);
    let preview_layout = layout.preview.clone().unwrap();
    let details = preview_layout.details.unwrap();
    let content = preview_layout.details_content.unwrap();
    assert_eq!(content.x, details.x + PANE_DETAILS_PAD_X);
    assert_eq!(content.right(), details.right() - PANE_DETAILS_PAD_X);
    assert_eq!(content.width, details.width - 2.0 * PANE_DETAILS_PAD_X);
    assert_eq!(content.height, details.height);
    let row_height = preview_layout.details_row_height;
    let natural_height =
        rows.len() as f64 * row_height + (rows.len() as f64 - 1.0) * PANE_DETAILS_ROW_SPACING;
    assert_eq!(preview_layout.details_content_height, natural_height);
    assert!(natural_height > details.height);
    let thumb = preview_layout.details_scrollbar.unwrap();
    assert_eq!(thumb.width, tinshell_ui::scroll::SCROLLBAR_THIN_WIDTH);
    assert_eq!(
        thumb.right(),
        details.right() - tinshell_ui::scroll::SCROLLBAR_RIGHT_INSET
    );
    assert_eq!(thumb.x, content.right());
    let expected_thumb_height =
        (details.height * (details.height / natural_height)).clamp(12.0, details.height);
    assert!((thumb.height - expected_thumb_height).abs() <= 0.01);
    assert_eq!(thumb.y, details.y);
    let expected_label =
        preview_detail_label_width(&ui_style, note_size, &rows, content.width).ceil();
    assert_eq!(preview_layout.details_label_width, expected_label);
    assert_eq!(
        preview_layout.details_value_x,
        (content.x + expected_label + PANE_DETAILS_COLUMN_SPACING).round()
    );

    let mut previous_y = None;
    for index in 0..rows.len() {
        let (label_rect, value_rect) = preview_layout.details_row_geometry(index).unwrap();
        assert_eq!(label_rect.x, content.x);
        assert_eq!(label_rect.width, preview_layout.details_label_width);
        assert_eq!(value_rect.x, preview_layout.details_value_x);
        assert_eq!(value_rect.right(), content.right());
        assert_eq!(label_rect.y, value_rect.y);
        assert_eq!(label_rect.height, row_height);
        assert_eq!(value_rect.height, row_height);
        assert_eq!(value_rect.x.fract(), 0.0);
        assert_eq!(label_rect.x.fract(), 0.0);
        assert_eq!(label_rect.y.fract(), 0.0);
        if let Some(previous) = previous_y {
            assert_eq!(
                label_rect.y - previous,
                row_height + PANE_DETAILS_ROW_SPACING
            );
        }
        previous_y = Some(label_rect.y);
    }
    let (first_label, _) = preview_layout.details_row_geometry(0).unwrap();
    assert_eq!(first_label.y, content.y);

    window.preview.details_scroll.offset = 1_000_000.0;
    let scrolled = compute_layout(&window).preview.unwrap();
    assert_eq!(
        scrolled.details_scroll_offset,
        scrolled.details_max_scroll()
    );
    assert!(scrolled.details_max_scroll() > 0.0);
    let scrolled_thumb = scrolled.details_scrollbar.unwrap();
    assert_eq!(scrolled_thumb.width, thumb.width);
    assert_eq!(scrolled_thumb.height, thumb.height);
    assert_eq!(scrolled_thumb.right(), thumb.right());
    assert_eq!(
        scrolled_thumb.bottom(),
        details.bottom(),
        "scrolled thumb reaches the bottom of the details viewport"
    );
    assert!(scrolled_thumb.y > thumb.y);
    assert_eq!(
        scrolled.details_label_width,
        preview_layout.details_label_width
    );
    assert_eq!(scrolled.details_value_x, preview_layout.details_value_x);
    assert_eq!(
        scrolled.details_content, preview_layout.details_content,
        "scrollbar overlays the gutter without changing content padding"
    );
    let (first_scrolled, _) = scrolled.details_row_geometry(0).unwrap();
    let (second_scrolled, _) = scrolled.details_row_geometry(1).unwrap();
    assert_eq!(
        second_scrolled.y - first_scrolled.y,
        row_height + PANE_DETAILS_ROW_SPACING
    );

    window.preview.details.truncate(2);
    window.preview.details_scroll = tinshell_ui::ScrollState::default();
    let compact = compute_layout(&window).preview.unwrap();
    assert_eq!(compact.details_scroll_offset, 0.0);
    let compact_details = compact.details.unwrap();
    assert_eq!(compact_details.height, compact.details_content_height);
    assert!(compact.details_content_height <= compact_details.height);
    assert_eq!(
        compact.details_scrollbar, None,
        "scrollbar hidden when details fit"
    );
}

#[test]
fn listing_scrollbar_hidden_when_rows_fit_and_shows_on_overflow() {
    let mut fit = sample_window(false, 620.0, 390.0);
    assert!(
        compute_layout(&fit).listing_scrollbar.is_none(),
        "listing scrollbar hidden when rows fit"
    );
    fit.note_listing_scrollbar_activity(1_000);
    assert!(
        compute_layout(&fit).listing_scrollbar.is_none(),
        "activity does not paint a scrollbar when rows fit"
    );

    let mut window = generated_large_window(40);
    window.selection = None;
    window.hover_row = None;
    window.policy.show_size = false;
    window.policy.show_modified = false;
    window.rerender();
    let hidden_layout = compute_layout(&window);
    assert_eq!(
        hidden_layout.listing_scrollbar, None,
        "notes-style auto scrollbar starts hidden on overflow"
    );
    let list = hidden_layout.list.unwrap();
    let rows_top = list.y + COLUMN_HEADER_HEIGHT;
    let rows_bottom = list.bottom();
    let rows_height = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
    let viewport = listing_scrollbar_viewport(list);
    let hover_zone = window.listing_scrollbar.hover_rect(viewport);
    assert_eq!(
        hover_zone.right(),
        list.right() + GRAB_RESERVE,
        "proximity zone ends at the listing right gutter edge"
    );
    let hidden_image = render_rgba(&window, 1.0);

    window.note_listing_scrollbar_activity(1_000);
    assert_eq!(window.listing_scrollbar_deadline_ms(1_000), Some(2_000));
    let shown_layout = compute_layout(&window);
    let thumb = shown_layout.listing_scrollbar.unwrap();
    assert_eq!(thumb.width, SCROLLBAR_THIN_WIDTH);
    assert_eq!(
        thumb.right(),
        list.right() + GRAB_RESERVE,
        "listing strip sits flush against the right gutter/window edge"
    );
    assert!(
        thumb.x >= list.right(),
        "listing strip stays in the right gutter outside the modified column"
    );
    assert!((thumb.y - rows_top).abs() <= 0.01);
    let content = window.scroll.content;
    let state_viewport = window.scroll.viewport;
    let expected_height = ((rows_height * (state_viewport / content)).max(12.0)).min(rows_height);
    assert!((thumb.height - expected_height).abs() <= 0.01);
    let shown_image = render_rgba(&window, 1.0);
    let thumb_x = (thumb.x + thumb.width / 2.0).floor() as i32;
    let thumb_y = (thumb.y + thumb.height / 2.0).floor() as i32;
    let shown_pixel = pixel(&shown_image, thumb_x, thumb_y);
    let hidden_pixel = pixel(&hidden_image, thumb_x, thumb_y);
    assert!(
        shown_pixel.3 > hidden_pixel.3.saturating_add(15),
        "visible listing thumb overlays the thin strip: {shown_pixel:?} vs {hidden_pixel:?}"
    );
    let max_channel = shown_pixel.0.max(shown_pixel.1).max(shown_pixel.2);
    let min_channel = shown_pixel.0.min(shown_pixel.1).min(shown_pixel.2);
    assert!(
        max_channel - min_channel <= 8,
        "listing scrollbar thumb uses neutral white ink: {shown_pixel:?}"
    );
    let mut changed = 0usize;
    let (_, _, stride, data) = &shown_image;
    let (_, _, _, before_data) = &hidden_image;
    for y in 0..shown_image.1 {
        for x in 0..shown_image.0 {
            let index = y as usize * *stride + x as usize * 4;
            if before_data[index..index + 4] != data[index..index + 4] {
                changed += 1;
                let px = x as f64;
                let py = y as f64;
                assert!(
                    px >= thumb.x.floor()
                        && px < thumb.right().ceil()
                        && py >= thumb.y.floor()
                        && py < thumb.bottom().ceil(),
                    "scrollbar paint stays inside the thin strip at ({px}, {py})"
                );
            }
        }
    }
    assert!(changed > 0);
    assert_eq!(
        pixel(&hidden_image, (thumb.right() + 1.0).floor() as i32, thumb_y),
        pixel(&shown_image, (thumb.right() + 1.0).floor() as i32, thumb_y),
        "no wider scrollbar rectangle or track paints right of the strip"
    );
    assert_eq!(
        pixel(&hidden_image, (thumb.x - 1.0).floor() as i32, thumb_y),
        pixel(&shown_image, (thumb.x - 1.0).floor() as i32, thumb_y),
        "no wider scrollbar rectangle or track paints left of the strip"
    );
    assert!(thumb.bottom() <= rows_bottom + 0.01);

    window.policy.show_size = true;
    window.policy.show_modified = true;
    window.rerender();
    window.note_listing_scrollbar_activity(1_030);
    let full_layout = compute_layout(&window);
    let full_thumb = full_layout.listing_scrollbar.unwrap();
    let modified_right = full_layout
        .columns
        .unwrap()
        .modified_column
        .unwrap()
        .right();
    assert!(
        full_thumb.x >= modified_right,
        "listing strip never overlaps modified column content or header"
    );
    assert!(full_thumb.x > modified_right - 6.0);

    window.listing_scrollbar.set_pointer(false, false, 1_030.0);
    assert_eq!(window.listing_scrollbar_deadline_ms(1_030), Some(2_030));
    window.listing_scrollbar.tick(2_030.0);
    window.listing_scrollbar.tick(2_190.0);
    assert_eq!(
        compute_layout(&window).listing_scrollbar,
        None,
        "auto-retractible listing scrollbar hides after the idle delay"
    );
}

#[test]
fn listing_scrollbar_thumb_tracks_scroll_proportionally() {
    let mut window = generated_large_window(40);
    window.selection = None;
    window.hover_row = None;
    window.note_listing_scrollbar_activity(1_000);
    let layout = compute_layout(&window);
    let list = layout.list.unwrap();
    let rows_top = list.y + COLUMN_HEADER_HEIGHT;
    let rows_bottom = list.bottom();
    let rows_height = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
    let top = layout.listing_scrollbar.unwrap();
    let max_offset = window.scroll.max_offset();
    assert!(max_offset > 0.0);

    window.scroll.offset = max_offset * 0.5;
    window.note_listing_scrollbar_activity(1_010);
    let middle = compute_layout(&window).listing_scrollbar.unwrap();
    assert_eq!(middle.width, top.width);
    assert!((middle.height - top.height).abs() <= 0.01);
    assert_eq!(middle.right(), top.right());
    let expected_middle_y = rows_top + (rows_height - top.height) * 0.5;
    assert!((middle.y - expected_middle_y).abs() <= 0.01);
    assert!(middle.y > top.y);

    window.scroll.offset = max_offset;
    window.note_listing_scrollbar_activity(1_020);
    let bottom = compute_layout(&window).listing_scrollbar.unwrap();
    assert_eq!(bottom.width, top.width);
    assert!((bottom.height - top.height).abs() <= 0.01);
    assert_eq!(bottom.right(), top.right());
    assert!((bottom.bottom() - rows_bottom).abs() <= 0.01);
    assert!(bottom.y > middle.y);

    window.preview_session = PreviewSession { enabled: true };
    window.rerender();
    window.note_listing_scrollbar_activity(1_030);
    let preview_layout = compute_layout(&window);
    let divider = preview_layout.divider_x.expect("preview divider visible");
    let strip = preview_layout
        .listing_scrollbar
        .expect("overflowing listing strip remains visible with preview");
    assert_eq!(
        strip.right(),
        divider,
        "listing strip sits directly left of the preview divider"
    );
    assert_eq!(strip.width, SCROLLBAR_THIN_WIDTH);
    let modified_right = preview_layout
        .columns
        .unwrap()
        .modified_column
        .unwrap()
        .right();
    assert!(strip.x >= modified_right);
}

#[test]
fn preview_details_scrollbar_paints_neutral_thumb_and_moves_with_scroll() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.preview_session = PreviewSession { enabled: true };
    window.rerender();
    window.preview.details = (0..24)
        .map(|index| crate::preview::DetailRow {
            label: format!("label-{index}"),
            value: format!("value-{index}"),
        })
        .collect();
    let layout = compute_layout(&window);
    let preview_layout = layout.preview.clone().unwrap();
    let thumb = preview_layout.details_scrollbar.unwrap();
    let details = preview_layout.details.unwrap();
    let top_image = render_rgba(&window, 1.0);
    let thumb_x = (thumb.x + thumb.width / 2.0).floor() as i32;
    let thumb_y = (thumb.y + thumb.height / 2.0).floor() as i32;
    let top_pixel = pixel(&top_image, thumb_x, thumb_y);
    let background = pixel(&top_image, (thumb.x - 2.0).floor() as i32, thumb_y);
    assert!(
        top_pixel.3 > background.3.saturating_add(15),
        "thumb overlays neutral thumb ink on the details gutter: {top_pixel:?} vs {background:?}"
    );
    let max_channel = top_pixel.0.max(top_pixel.1).max(top_pixel.2);
    let min_channel = top_pixel.0.min(top_pixel.1).min(top_pixel.2);
    assert!(
        max_channel - min_channel <= 8,
        "scrollbar thumb uses neutral white ink: {top_pixel:?}"
    );
    assert_eq!(thumb.width, SCROLLBAR_THIN_WIDTH);
    let right_gutter = pixel(&top_image, (thumb.right() + 2.0).floor() as i32, thumb_y);
    let far_gutter = pixel(&top_image, (details.right() - 2.0).floor() as i32, thumb_y);
    assert_eq!(
        right_gutter, far_gutter,
        "no wider scrollbar rectangle or track paints outside the thin strip"
    );
    assert_eq!(
        layout.listing_scrollbar, None,
        "listing scrollbar stays hidden when the listing rows fit"
    );

    window.preview.details_scroll.offset = preview_layout.details_max_scroll();
    let scrolled = compute_layout(&window).preview.unwrap();
    let scrolled_thumb = scrolled.details_scrollbar.unwrap();
    let image = render_rgba(&window, 1.0);
    assert!(
        pixel(
            &image,
            thumb_x,
            (scrolled_thumb.y + scrolled_thumb.height / 2.0).floor() as i32
        )
        .3 > background.3.saturating_add(15),
        "thumb moves to the bottom after scrolling"
    );
    assert!(
        scrolled_thumb.y > thumb.y,
        "scrolled thumb sits lower within the details viewport"
    );
    assert!(details.bottom() <= layout.surface.bottom());
}

#[test]
fn folder_preview_groups_icon_and_label_tightly_above_details() {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-files-folder-preview-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let folder_path = dir.join("aur");
    std::fs::create_dir_all(&folder_path).unwrap();
    let mut options = sample_options();
    options.preview_settings = PreviewSettings {
        enabled: true,
        mode: PreviewMode::Pane,
        width: 260,
    };
    let mut window = BrowserWindow::new(12, "/tmp", options);
    window.items = vec![DirEntry {
        name: "aur".into(),
        display_name: "aur".into(),
        path: folder_path.to_string_lossy().into_owned(),
        kind: crate::fs::EntryKind::Directory,
        is_dir: true,
        is_symlink: false,
        is_executable: false,
        hidden: false,
        size: 4096,
        modified_ms: 0,
    }];
    window.rerender();
    wait_preview(&mut window);
    assert!(matches!(
        &window.preview.content,
        PreviewContent::Placeholder { glyph, note }
            if *glyph == crate::preview::PREVIEW_GLYPH_FOLDER && *note == "folder"
    ));
    let layout = compute_layout(&window);
    let preview_layout = layout.preview.unwrap();
    let glyph = preview_layout.placeholder_glyph_ink.unwrap();
    let label = preview_layout.placeholder_label_ink.unwrap();
    let view = preview_layout.view;
    assert!(glyph.width > 0.0 && glyph.height > 0.0);
    assert!(label.width > 0.0 && label.height > 0.0);
    assert!((label.y - glyph.bottom() - PLACEHOLDER_GAP).abs() < 0.001);
    assert!(glyph.x >= view.x && glyph.right() <= view.right() + 0.001);
    assert!(label.x >= view.x && label.right() <= view.right() + 0.001);
    assert!(glyph.y >= view.y - 0.001 && label.bottom() <= view.bottom() + 0.001);
    assert!((glyph.y - view.y).abs() <= 1.0);
    assert!((view.bottom() - label.bottom()).abs() <= 1.0);
    let view_center = view.x + view.width / 2.0;
    assert!((glyph.x + glyph.width / 2.0 - view_center).abs() <= 1.0);
    assert!((label.x + label.width / 2.0 - view_center).abs() <= 1.0);
    let details = preview_layout
        .details
        .expect("folder details start below the placeholder");
    assert!(details.y >= label.bottom());
    assert!(details.y - label.bottom() <= PANE_SPACING + 1.0);
    assert_eq!(
        preview_layout.details_row_geometry(0).unwrap().0.y,
        preview_layout.details_content.unwrap().y
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preview_detail_labels_expand_when_panel_is_wide_and_truncate_when_narrow() {
    let rows = vec![
        crate::preview::DetailRow {
            label: "dimensions".into(),
            value: "2560 x 1440".into(),
        },
        crate::preview::DetailRow {
            label: "modified".into(),
            value: "10 Dec 2026 19:39 extended value".into(),
        },
    ];
    let ui_style = UiStyle::builtin();
    let natural = PREVIEW_DETAIL_LABELS
        .iter()
        .map(|label| text_width(&ui_style, 13.0, label, TextStyleWeight::Normal).ceil())
        .fold(0.0_f64, f64::max);
    let mut window = sample_window(false, 620.0, 390.0);
    window.preview.enabled = true;
    window.preview.mode = PreviewMode::Pane;
    window.preview.details = rows.clone();
    window.preview.width = 200.0;
    let narrow = compute_layout(&window).preview.unwrap().details.unwrap();
    let narrow_label = preview_detail_label_width(&ui_style, 13.0, &rows, narrow.width);
    assert!(narrow_label < natural);
    window.preview.width = 420.0;
    let wide = compute_layout(&window).preview.unwrap().details.unwrap();
    let wide_label = preview_detail_label_width(&ui_style, 13.0, &rows, wide.width);
    assert_eq!(wide_label, natural);
}

#[test]
fn path_bar_and_preview_detail_glyph_tops_paint_unclipped() {
    fn surface_bytes(
        scale: f64,
        text: &str,
        size: f64,
        weight: TextStyleWeight,
        clipped: bool,
    ) -> Vec<u8> {
        let target = RenderTarget::new(300.0, 48.0, scale);
        let surface = HeadlessSurface::render(target, |canvas| {
            let ui_style = UiStyle::builtin();
            let (layout, metrics) = text_layout(
                canvas,
                &ui_style,
                size,
                Paint::new(1.0, 1.0, 1.0, 1.0),
                weight,
                text,
            );
            let rect = Rect::new(10.0, 7.0, 280.0, 32.0);
            if clipped {
                draw_aligned(canvas, rect, &layout, &metrics, 0.0, 0.5);
            } else {
                let pixel_height = metrics.logical_height.ceil();
                let y = rect.y + ((rect.height - pixel_height) * 0.5).floor();
                canvas.draw_layout(rect.x, y, &layout);
            }
        })
        .unwrap();
        let stride = surface.stride() as usize;
        let height = surface.height() as usize;
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(&data[..stride * height]))
            .unwrap();
        bytes
    }

    let note_size = (FilesStyle::default().font_size - 3.0).max(10.0);
    for scale in [1.0, 2.0] {
        for (text, size, weight) in [
            ("wallpapers", PATH_FONT_SIZE, TextStyleWeight::Bold),
            ("3.7 MP", note_size, TextStyleWeight::Normal),
        ] {
            let unclipped = surface_bytes(scale, text, size, weight, false);
            let clipped = surface_bytes(scale, text, size, weight, true);
            assert!(
                unclipped.chunks_exact(4).any(|pixel| pixel[3] > 0),
                "{text} at {scale}x paints glyph pixels"
            );
            assert_eq!(clipped, unclipped, "{text} at {scale}x is not clipped");
        }
    }
}

#[test]
fn column_separators_paint_at_draggable_boundaries() {
    let window = sample_window(false, 620.0, 390.0);
    let layout = compute_layout(&window);
    let columns = layout.columns.as_ref().unwrap();
    let size_x = columns.size_column.unwrap().x;
    let modified_x = columns.modified_column.unwrap().x;
    let hits = layout.hit_map(&window);
    for (id, boundary) in [(500u64, size_x), (501u64, modified_x)] {
        let region = hits
            .regions()
            .iter()
            .find(|region| region.id == WidgetId(id))
            .unwrap();
        assert_eq!(region.rect.x + region.rect.width / 2.0, boundary);
    }
    let image = render_rgba(&window, 1.0);
    let header_y = (columns.header.y + 10.0) as i32;
    let row_y = (columns.name_column.y + 23.0) as i32;
    for boundary in [size_x, modified_x] {
        let x = boundary.floor() as i32;
        assert_ne!(
            pixel(&image, x, header_y),
            pixel(&image, x + 2, header_y),
            "header separator paints at {boundary}"
        );
        assert_ne!(
            pixel(&image, x, row_y),
            pixel(&image, x + 2, row_y),
            "listing separator paints at {boundary}"
        );
    }
}

#[test]
fn path_segment_hover_glows_in_its_own_colour() {
    let mut plain_window = sample_window(false, 620.0, 390.0);
    plain_window.path = "/tmp/demo".into();
    plain_window.path_bar.set_path("/tmp/demo");
    let layout = compute_layout(&plain_window);
    let parent_index = layout
        .segments
        .iter()
        .position(|segment| !segment.current && !segment.target.is_empty())
        .unwrap();
    let current_index = layout
        .segments
        .iter()
        .position(|segment| segment.current)
        .unwrap();
    let plain = render_rgba(&plain_window, 1.0);
    let scan = |hover_index: usize| -> (i64, i64, i64) {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/tmp/demo".into();
        window.path_bar.set_path("/tmp/demo");
        window.hover_segment = Some(hover_index);
        let hovered = render_rgba(&window, 1.0);
        let area = layout.path_area;
        let mut sums = (0i64, 0i64, 0i64);
        for y in area.y as i32..area.bottom() as i32 {
            for x in area.x as i32..area.right() as i32 {
                let before = pixel(&plain, x, y);
                let after = pixel(&hovered, x, y);
                sums.0 += (i64::from(after.0) - i64::from(before.0)).max(0);
                sums.1 += (i64::from(after.1) - i64::from(before.1)).max(0);
                sums.2 += (i64::from(after.2) - i64::from(before.2)).max(0);
            }
        }
        sums
    };
    let (parent_r, parent_g, parent_b) = scan(parent_index);
    let parent_total = parent_r + parent_g + parent_b;
    assert!(parent_total > 0, "parent segment hover paints glow");
    let parent_max = parent_r.max(parent_g).max(parent_b);
    let parent_min = parent_r.min(parent_g).min(parent_b);
    assert!(
        parent_max - parent_min <= parent_max / 4,
        "parent glow should be neutral white: {parent_r}/{parent_g}/{parent_b}"
    );
    let (current_r, current_g, current_b) = scan(current_index);
    assert!(current_b > 0, "current segment hover paints glow");
    assert!(
        current_b > current_g && current_g > current_r,
        "current glow should use accent blue: {current_r}/{current_g}/{current_b}"
    );
    let arrow_index = layout
        .segments
        .iter()
        .position(|segment| segment.target.is_empty())
        .unwrap();
    let (arrow_r, arrow_g, arrow_b) = scan(arrow_index);
    let arrow_total = arrow_r + arrow_g + arrow_b;
    assert!(arrow_total > 0, "breadcrumb arrow hover paints glow");
    let arrow_max = arrow_r.max(arrow_g).max(arrow_b);
    let arrow_min = arrow_r.min(arrow_g).min(arrow_b);
    assert!(
        arrow_max - arrow_min <= arrow_max / 4,
        "arrow glow should be neutral white: {arrow_r}/{arrow_g}/{arrow_b}"
    );
}

#[test]
fn breadcrumb_separator_hover_glows_white_without_rectangular_fill() {
    let mut plain_window = sample_window(false, 620.0, 390.0);
    plain_window.path = "/tmp/demo".into();
    plain_window.path_bar.set_path("/tmp/demo");
    let layout = compute_layout(&plain_window);
    let arrow_index = layout
        .segments
        .iter()
        .position(|segment| segment.target.is_empty())
        .expect("separator chevron");
    let arrow_rect = layout.segments[arrow_index].rect;
    let plain = render_rgba(&plain_window, 1.0);
    let mut hovered_window = sample_window(false, 620.0, 390.0);
    hovered_window.path = "/tmp/demo".into();
    hovered_window.path_bar.set_path("/tmp/demo");
    hovered_window.hover_segment = Some(arrow_index);
    let hovered = render_rgba(&hovered_window, 1.0);
    let area = layout.path_area;
    let mut sums = (0i64, 0i64, 0i64);
    for y in area.y as i32..area.bottom() as i32 {
        for x in area.x as i32..area.right() as i32 {
            let before = pixel(&plain, x, y);
            let after = pixel(&hovered, x, y);
            sums.0 += (i64::from(after.0) - i64::from(before.0)).max(0);
            sums.1 += (i64::from(after.1) - i64::from(before.1)).max(0);
            sums.2 += (i64::from(after.2) - i64::from(before.2)).max(0);
        }
    }
    let total = sums.0 + sums.1 + sums.2;
    assert!(total > 0, "separator hover paints glow");
    let max = sums.0.max(sums.1).max(sums.2);
    let min = sums.0.min(sums.1).min(sums.2);
    assert!(
        max - min <= max / 4,
        "separator glow is neutral white: {}/{}/{}",
        sums.0,
        sums.1,
        sums.2
    );
    let corner = ((arrow_rect.x + 1.0) as i32, (arrow_rect.y + 1.0) as i32);
    assert_eq!(
        pixel(&hovered, corner.0, corner.1),
        pixel(&plain, corner.0, corner.1),
        "separator hover paints no rectangular fill"
    );
}

#[test]
fn breadcrumb_caret_glyph_is_larger_and_keeps_hit_and_alignment() {
    let ui_style = UiStyle::builtin();
    let mut window = sample_window(false, 620.0, 390.0);
    window.path = "/tmp/demo".into();
    window.path_bar.set_path("/tmp/demo");
    let layout = compute_layout(&window);
    let arrow_index = layout
        .segments
        .iter()
        .position(|segment| segment.target.is_empty())
        .unwrap();
    let arrow = layout.segments[arrow_index].rect;
    assert_eq!(arrow.height, HEADER_CONTENT_HEIGHT);
    assert_eq!(arrow.y, layout.path_area.y);
    let expected_width = text_width(
        &ui_style,
        SEPARATOR_FONT_SIZE,
        PREVIEW_GLYPH_CHEVRON,
        TextStyleWeight::Normal,
    );
    let previous_width = text_width(
        &ui_style,
        11.0,
        PREVIEW_GLYPH_CHEVRON,
        TextStyleWeight::Normal,
    );
    assert!((arrow.width - expected_width).abs() < 1e-9);
    assert!(expected_width > previous_width);
    let hits = layout.hit_map(&window);
    let center = point(arrow.x + arrow.width / 2.0, arrow.y + arrow.height / 2.0);
    assert_eq!(
        hits.hit(center),
        Some(WidgetId(PATH_SEGMENT_HIT_BASE + arrow_index as u64))
    );
    let label = layout
        .segments
        .iter()
        .find(|segment| segment.current)
        .unwrap();
    assert_eq!(label.rect.y, arrow.y);
    assert_eq!(label.rect.height, arrow.height);
}

#[test]
fn breadcrumb_menu_padding_is_equal_and_frosted() {
    let mut window = sample_window(false, 620.0, 390.0);
    let layout = compute_layout(&window);
    let arrow_index = layout
        .segments
        .iter()
        .position(|segment| segment.target.is_empty())
        .unwrap();
    window.breadcrumb_menu = Some(BreadcrumbMenu {
        arrow_index,
        parent: "/".into(),
        entries: vec![crate::browser::BreadcrumbEntry {
            label: "tinoy".into(),
            path: "/tinoy".into(),
            current: true,
        }],
        scroll_offset: 0.0,
        horizontal_scroll_offset: 0.0,
    });
    let layout = compute_layout(&window);
    let menu = layout.breadcrumb_menu.as_ref().unwrap();
    let row = menu.rows[0];
    let top = menu.inner.y - menu.rect.y;
    let bottom = menu.rect.bottom() - menu.inner.bottom();
    let left = row.rect.x - menu.rect.x;
    let right = menu.rect.right() - row.rect.right();
    assert_eq!(top, BREADCRUMB_MENU_OUTER_PAD + BREADCRUMB_MENU_GLOW_PAD_Y);
    assert_eq!(
        bottom,
        BREADCRUMB_MENU_OUTER_PAD + BREADCRUMB_MENU_GLOW_PAD_Y
    );
    assert_eq!(left, BREADCRUMB_MENU_OUTER_PAD);
    assert_eq!(right, BREADCRUMB_MENU_OUTER_PAD);
    assert_eq!(top, bottom);
    assert_eq!(left, right);
    assert_eq!(menu.content_clip.y, menu.rect.y + BREADCRUMB_MENU_OUTER_PAD);
    assert_eq!(
        menu.content_clip.height,
        BREADCRUMB_MENU_ROW_HEIGHT + 2.0 * BREADCRUMB_MENU_GLOW_PAD_Y
    );
    let text_left = row.rect.x + BREADCRUMB_MENU_PAD_X - menu.rect.x;
    let text_right =
        menu.rect.right() - (row.rect.x + BREADCRUMB_MENU_PAD_X + menu.label_viewport_width);
    assert_eq!(text_left, BREADCRUMB_MENU_OUTER_PAD + BREADCRUMB_MENU_PAD_X);
    assert_eq!(text_left, text_right);
    assert_eq!(menu.rect.height, BREADCRUMB_MENU_ROW_HEIGHT + top + bottom);
    let shared_style = UiStyle::builtin();
    let palette = tinshell_ui::CardPalette::from_style(&shared_style);
    let (frost, radii, border) = breadcrumb_menu_surface(&shared_style);
    assert_eq!(frost.colour, shared_style.panel);
    assert_eq!(frost.colour, palette.card);
    assert_eq!(radii, CornerRadii::uniform(shared_style.panel_radius));
    assert_eq!(border, shared_style.hairline);
    assert_eq!(frost.radius, BREADCRUMB_MENU_BLUR_RADIUS);
    assert_eq!(frost.ignore_alpha, 0.2);
    assert!(frost.colour.a < 0.9);
    assert_eq!(menu.max_horizontal_scroll, 0.0);
    assert_eq!(menu.horizontal_scroll_offset, 0.0);
    let image = render_rgba(&window, 1.0);
    let blank_x = (menu.rect.right() - 6.0) as i32;
    let blank_y = (row.rect.y + row.rect.height / 2.0) as i32;
    let blank = pixel(&image, blank_x, blank_y);
    let glass_alpha = (tinshell_ui::popup_surface::glass_scale(frost.colour, window.style.card)
        * 255.0)
        .round() as u8;
    assert_eq!(
        blank.3, glass_alpha,
        "popup glass paints the shared panel token over the card surface"
    );
    assert!(blank.3 < 255, "popup glass stays translucent");
}

#[test]
fn breadcrumb_frost_surface_uses_shared_fill_and_blurs_underlay() {
    let style = UiStyle::builtin();
    let palette = tinshell_ui::CardPalette::from_style(&style);
    let frost = breadcrumb_menu_frost(&style);
    assert_eq!(frost.colour, style.panel);
    assert_eq!(frost.colour, palette.card);
    let card = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
    let render = |content: bool| {
        let (surface, cr) = Canvas::new_surface(160, 100).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.fill_rect(Rect::new(0.0, 0.0, 160.0, 100.0), card);
        if content {
            canvas.fill_rect(
                Rect::new(110.0, 20.0, 30.0, 60.0),
                Paint::new(1.0, 1.0, 1.0, 1.0),
            );
        }
        surface.flush();
        let (blurred, left, top) = build_backdrop_blur(
            &canvas,
            Rect::new(0.0, 0.0, 160.0, 100.0),
            BREADCRUMB_MENU_BLUR_RADIUS,
            frost.colour,
            card,
        )
        .unwrap();
        assert_eq!((left, top), (0, 0));
        let mut bytes = Vec::new();
        blurred
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    };
    let empty = render(false);
    let fill_alpha = frost.colour.a;
    let pass = 1.0 - fill_alpha;
    let glass_alpha =
        (tinshell_ui::popup_surface::glass_scale(frost.colour, card) * 255.0).round() as u8;
    let expected = [
        (frost.colour.b * fill_alpha * 255.0 + card.b * card.a * 255.0 * pass).round() as u8,
        (frost.colour.g * fill_alpha * 255.0 + card.g * card.a * 255.0 * pass).round() as u8,
        (frost.colour.r * fill_alpha * 255.0 + card.r * card.a * 255.0 * pass).round() as u8,
        glass_alpha,
    ];
    assert_eq!(expected, [13, 9, 8, 191]);
    for pixel in empty.chunks_exact(4) {
        assert_eq!(
            pixel, expected,
            "empty underlay keeps shared panel fill over the card surface"
        );
    }
    let with_content = render(true);
    assert_ne!(with_content, empty, "underlay content reaches the frost");
    assert!(
        with_content
            .chunks_exact(4)
            .all(|pixel| pixel[3] == glass_alpha),
        "blurred underlay keeps the uniform glass alpha"
    );
    assert!(
        with_content.chunks_exact(4).all(|pixel| pixel[..3]
            .iter()
            .zip(expected[..3].iter())
            .all(|(channel, base)| channel >= base)),
        "blurred content only adds positive delta over the glass tint"
    );
    assert!(
        with_content
            .chunks_exact(4)
            .any(|pixel| pixel[..3] != expected[..3]),
        "blurred content changes frost colour"
    );
}

#[test]
fn breadcrumb_menu_rows_glow_without_rectangular_fill() {
    let menu_window = |current: bool, hover: Option<usize>| {
        let mut window = sample_window(false, 620.0, 390.0);
        let layout = compute_layout(&window);
        let arrow_index = layout
            .segments
            .iter()
            .position(|segment| segment.target.is_empty())
            .unwrap();
        window.breadcrumb_menu = Some(BreadcrumbMenu {
            arrow_index,
            parent: "/".into(),
            entries: vec![
                crate::browser::BreadcrumbEntry {
                    label: "alpha".into(),
                    path: "/alpha".into(),
                    current,
                },
                crate::browser::BreadcrumbEntry {
                    label: "beta".into(),
                    path: "/beta".into(),
                    current: false,
                },
            ],
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
        });
        window.hover_breadcrumb_menu_row = hover;
        window
    };
    let active = menu_window(true, None);
    let plain = menu_window(false, None);
    let layout = compute_layout(&active);
    let menu = layout.breadcrumb_menu.as_ref().unwrap();
    let row = menu.rows[0];
    let active_img = render_rgba(&active, 1.0);
    let plain_img = render_rgba(&plain, 1.0);
    let mut max_delta = 0i64;
    for y in row.rect.y as i32..row.rect.bottom() as i32 {
        for x in row.rect.x as i32..row.rect.right() as i32 {
            let before = pixel(&plain_img, x, y);
            let after = pixel(&active_img, x, y);
            max_delta = max_delta.max(
                (i64::from(after.0) - i64::from(before.0))
                    .abs()
                    .max((i64::from(after.1) - i64::from(before.1)).abs())
                    .max((i64::from(after.2) - i64::from(before.2)).abs()),
            );
        }
    }
    assert!(max_delta > 20, "active row text glows: {max_delta}");
    let corner_x = (row.rect.right() - 2.0) as i32;
    let corner_y = (row.rect.bottom() - 2.0) as i32;
    let corner_before = pixel(&plain_img, corner_x, corner_y);
    let corner_after = pixel(&active_img, corner_x, corner_y);
    let corner_delta = (i64::from(corner_after.0) - i64::from(corner_before.0))
        .abs()
        .max((i64::from(corner_after.1) - i64::from(corner_before.1)).abs())
        .max((i64::from(corner_after.2) - i64::from(corner_before.2)).abs());
    assert!(
        corner_delta < 5,
        "active row has no rectangular fill: {corner_delta}"
    );
    let hovered = menu_window(false, Some(1));
    let hovered_img = render_rgba(&hovered, 1.0);
    let hover_row = compute_layout(&hovered).breadcrumb_menu.unwrap().rows[1];
    let mut hover_max = 0i64;
    for y in hover_row.rect.y as i32..hover_row.rect.bottom() as i32 {
        for x in hover_row.rect.x as i32..hover_row.rect.right() as i32 {
            let before = pixel(&plain_img, x, y);
            let after = pixel(&hovered_img, x, y);
            hover_max = hover_max.max(
                (i64::from(after.0) - i64::from(before.0))
                    .abs()
                    .max((i64::from(after.1) - i64::from(before.1)).abs())
                    .max((i64::from(after.2) - i64::from(before.2)).abs()),
            );
        }
    }
    assert!(hover_max > 10, "hovered row text glows: {hover_max}");
}

#[test]
fn breadcrumb_menu_glow_padding_fits_first_widest_and_last_entries() {
    let ui_style = UiStyle::builtin();
    let labels = ["dev", ".vscode-oss-shared", "zeta"];
    let arrow_for = |window: &BrowserWindow| {
        compute_layout(window)
            .segments
            .iter()
            .position(|segment| segment.target.is_empty())
            .unwrap()
    };
    let make_window = |active: Option<usize>, hover: Option<usize>| {
        let mut window = sample_window(false, 620.0, 390.0);
        let arrow_index = arrow_for(&window);
        window.breadcrumb_menu = Some(BreadcrumbMenu {
            arrow_index,
            parent: "/".into(),
            entries: labels
                .iter()
                .enumerate()
                .map(|(index, label)| crate::browser::BreadcrumbEntry {
                    label: (*label).into(),
                    path: format!("/{label}"),
                    current: active == Some(index),
                })
                .collect(),
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
        });
        window.hover_breadcrumb_menu_row = hover;
        window
    };
    let plain = make_window(None, None);
    let plain_image = render_rgba(&plain, 1.0);
    let clip_radius = glow::glow_extent(HOVER_GLOW_BLUR);
    for (case, index) in [("first", 0usize), ("widest", 1usize), ("last", 2usize)] {
        for hovered in [false, true] {
            let window = if hovered {
                make_window(None, Some(index))
            } else {
                make_window(Some(index), None)
            };
            let layout = compute_layout(&window);
            let menu = layout.breadcrumb_menu.as_ref().unwrap();
            let row = menu.rows[index];
            let colour = if hovered {
                ui_style.ink
            } else {
                ui_style.accent
            };
            let (_, metrics) = measure_canvas(|canvas| {
                styled_layout(
                    canvas,
                    &ui_style,
                    labels[index],
                    LayoutSpec {
                        size: BREADCRUMB_MENU_FONT_SIZE,
                        colour,
                        weight: TextStyleWeight::Normal,
                        wrap_width: None,
                        ellipsize: false,
                    },
                )
            });
            let label_rect = Rect::new(
                row.rect.x + BREADCRUMB_MENU_PAD_X,
                row.rect.y,
                menu.label_viewport_width,
                row.rect.height,
            );
            let (x, y) = aligned_text_xy(label_rect, &metrics, 0.0, 0.5);
            let ink_left = x + metrics.ink_x;
            let ink_right = ink_left + metrics.ink_width;
            let glow_bounds = glow::text_glow_bounds(x, y, &metrics, HOVER_GLOW_BLUR);
            assert_eq!(clip_radius, glow::glow_extent(HOVER_GLOW_BLUR));
            assert!(
                glow_bounds.x >= menu.content_clip.x - 0.001,
                "{case} hover={hovered} glow left {} clips {}",
                glow_bounds.x,
                menu.content_clip.x
            );
            assert!(
                glow_bounds.right() <= menu.content_clip.right() + 0.001,
                "{case} hover={hovered} glow right {} clips {}",
                glow_bounds.right(),
                menu.content_clip.right()
            );
            assert!(
                glow_bounds.y >= menu.content_clip.y - 0.001,
                "{case} hover={hovered} glow top {} clips {}",
                glow_bounds.y,
                menu.content_clip.y
            );
            assert!(
                glow_bounds.bottom() <= menu.content_clip.bottom() + 0.001,
                "{case} hover={hovered} glow bottom {} clips {}",
                glow_bounds.bottom(),
                menu.content_clip.bottom()
            );
            let active_image = render_rgba(&window, 1.0);
            let max_diff = |x0: i32, x1: i32, y0: i32, y1: i32| -> u32 {
                let mut out = 0u32;
                for y in y0.max(0)..y1.max(0) {
                    for x in x0.max(0)..x1.max(0) {
                        let before = pixel(&plain_image, x, y);
                        let after = pixel(&active_image, x, y);
                        out = out.max(u32::from(after.0.abs_diff(before.0)));
                        out = out.max(u32::from(after.1.abs_diff(before.1)));
                        out = out.max(u32::from(after.2.abs_diff(before.2)));
                    }
                }
                out
            };
            let clip_left = menu.content_clip.x.floor() as i32;
            let clip_right = menu.content_clip.right().ceil() as i32;
            let clip_top = menu.content_clip.y.floor() as i32;
            let clip_bottom = menu.content_clip.bottom().ceil() as i32;
            let row_top = row.rect.y.floor() as i32;
            let row_bottom = row.rect.bottom().ceil() as i32;
            let left_glow = max_diff(clip_left, ink_left.floor() as i32, row_top, row_bottom);
            let right_glow = max_diff(ink_right.ceil() as i32, clip_right, row_top, row_bottom);
            let top_glow = max_diff(clip_left, clip_right, clip_top, row_top);
            let bottom_glow = max_diff(clip_left, clip_right, row_bottom, clip_bottom);
            assert!(
                left_glow > 0,
                "{case} hover={hovered} paints glow in the left padding"
            );
            assert!(
                right_glow > 0,
                "{case} hover={hovered} paints glow in the right padding"
            );
            assert!(
                top_glow > 0,
                "{case} hover={hovered} paints glow in the top glow padding"
            );
            assert!(
                bottom_glow > 0,
                "{case} hover={hovered} paints glow in the bottom glow padding"
            );
        }
    }
}

#[test]
fn breadcrumb_menu_horizontal_scroll_activates_on_overflow_and_clamps_in_window() {
    let make_window = |width: f64, path: &str, label: &str, offset: f64| {
        let mut window = sample_window(false, width, 390.0);
        window.path = path.into();
        window.path_bar.set_path(path);
        let layout = compute_layout(&window);
        let arrow_index = layout
            .segments
            .iter()
            .rposition(|segment| segment.target.is_empty())
            .unwrap();
        window.breadcrumb_menu = Some(BreadcrumbMenu {
            arrow_index,
            parent: "/".into(),
            entries: vec![crate::browser::BreadcrumbEntry {
                label: label.into(),
                path: "/x".into(),
                current: true,
            }],
            scroll_offset: 0.0,
            horizontal_scroll_offset: offset,
        });
        window
    };
    let fit = make_window(620.0, "/tmp/demo", "alpha", 0.0);
    let fit_layout = compute_layout(&fit);
    let fit_menu = fit_layout.breadcrumb_menu.as_ref().unwrap();
    assert_eq!(fit_menu.max_horizontal_scroll, 0.0);
    assert_eq!(fit_menu.horizontal_scroll_offset, 0.0);
    assert_eq!(fit_menu.horizontal_scrollbar, None);
    let mut fit_shifted = make_window(620.0, "/tmp/demo", "alpha", 500.0);
    fit_shifted
        .breadcrumb_menu
        .as_mut()
        .unwrap()
        .horizontal_scroll_offset = 500.0;
    let fit_shifted = compute_layout(&fit_shifted).breadcrumb_menu.unwrap();
    assert_eq!(fit_shifted.horizontal_scroll_offset, 0.0);

    let long_label = "a-very-long-directory-name-that-overflows-the-breadcrumb-popup-width-0123456789abcdefghijklmnopqrstuvwxyz";
    let long_path = "/tmp/one-two-three-four-five-six-seven-eight-nine/demo";
    for width in [520.0, 900.0] {
        let overflow = make_window(width, long_path, long_label, 0.0);
        let layout = compute_layout(&overflow);
        let menu = layout.breadcrumb_menu.as_ref().unwrap();
        assert!(menu.max_horizontal_scroll > 0.0);
        assert!(menu.content_width > menu.label_viewport_width);
        assert!(menu.rect.width <= BREADCRUMB_MENU_MAX_WIDTH);
        assert!(menu.rect.x >= 0.0 && menu.rect.y >= 0.0);
        assert!(menu.rect.right() <= layout.surface.right() + 0.001);
        assert!(menu.rect.bottom() <= layout.surface.bottom() + 0.001);
        let thumb = menu
            .horizontal_scrollbar
            .expect("overflow paints horizontal thumb");
        assert_eq!(thumb.height, SCROLLBAR_THIN_WIDTH);
        assert!((thumb.x - (menu.rect.x + 8.0)).abs() <= 0.01);
        let expected = (((menu.rect.width - 16.0)
            * (menu.label_viewport_width / menu.content_width))
            .max(12.0))
        .min(menu.rect.width - 16.0);
        assert!((thumb.width - expected).abs() <= 0.05);
        assert!(thumb.y > menu.inner.bottom());
        assert!(thumb.bottom() <= menu.rect.bottom());
    }
    let mut high = make_window(520.0, long_path, long_label, 0.0);
    high.breadcrumb_menu
        .as_mut()
        .unwrap()
        .horizontal_scroll_offset = 1_000_000.0;
    let high_layout = compute_layout(&high);
    let high_menu = high_layout.breadcrumb_menu.as_ref().unwrap();
    assert_eq!(
        high_menu.horizontal_scroll_offset,
        high_menu.max_horizontal_scroll
    );
    let high_thumb = high_menu
        .horizontal_scrollbar
        .expect("high scroll keeps horizontal thumb");
    assert!((high_thumb.right() - (high_menu.rect.right() - 8.0)).abs() <= 0.01);
    assert_eq!(high_thumb.height, SCROLLBAR_THIN_WIDTH);
    let mut low = make_window(520.0, long_path, long_label, 0.0);
    low.breadcrumb_menu
        .as_mut()
        .unwrap()
        .horizontal_scroll_offset = -50.0;
    assert_eq!(
        compute_layout(&low)
            .breadcrumb_menu
            .unwrap()
            .horizontal_scroll_offset,
        0.0
    );
}

#[test]
fn breadcrumb_menu_horizontal_scrollbar_paints_at_rest_on_overflow() {
    let long_label = "a-very-long-directory-name-that-overflows-the-breadcrumb-popup-width-0123456789abcdefghijklmnopqrstuvwxyz";
    let mut window = sample_window(false, 620.0, 390.0);
    let arrow_index = compute_layout(&window)
        .segments
        .iter()
        .position(|segment| segment.target.is_empty())
        .unwrap();
    window.breadcrumb_menu = Some(BreadcrumbMenu {
        arrow_index,
        parent: "/".into(),
        entries: vec![crate::browser::BreadcrumbEntry {
            label: long_label.into(),
            path: "/x".into(),
            current: false,
        }],
        scroll_offset: 0.0,
        horizontal_scroll_offset: 0.0,
    });
    let layout = compute_layout(&window);
    let menu = layout.breadcrumb_menu.as_ref().unwrap();
    let thumb = menu
        .horizontal_scrollbar
        .expect("popup overflow paints scrollbar at rest");
    assert_eq!(thumb.height, SCROLLBAR_THIN_WIDTH);
    assert!(thumb.y > menu.inner.bottom() && thumb.bottom() <= menu.rect.bottom());
    let image = render_rgba(&window, 1.0);
    let thumb_x = (thumb.x + thumb.width / 2.0).floor() as i32;
    let thumb_y = (thumb.y + thumb.height / 2.0).floor() as i32;
    let background_x = (thumb.x - 4.0).floor() as i32;
    assert_ne!(
        pixel(&image, thumb_x, thumb_y),
        pixel(&image, background_x, thumb_y),
        "popup horizontal thumb is painted at rest"
    );
    window.breadcrumb_menu.as_mut().unwrap().entries[0].label = "alpha".into();
    let fit = compute_layout(&window);
    assert_eq!(
        fit.breadcrumb_menu.unwrap().horizontal_scrollbar,
        None,
        "fitting popup hides horizontal scrollbar"
    );
}

#[test]
fn root_path_segment_uses_slash_and_root_tooltip() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.path = "/tmp/demo".into();
    window.path_bar.set_path("/tmp/demo");
    let layout = compute_layout(&window);
    let home_index = layout
        .segments
        .iter()
        .position(|segment| segment.target.as_ref() == "/")
        .unwrap();
    let home = &layout.segments[home_index];
    assert_eq!(home.label.as_ref(), "/");
    assert!(!home.label.contains('\u{f02de}'));
    let expected_width = text_width(
        &UiStyle::builtin(),
        PATH_FONT_SIZE,
        "/",
        TextStyleWeight::Normal,
    ) + 2.0 * PATH_PAD_X;
    assert_eq!(home.rect.width, expected_width);
    let hits = layout.hit_map(&window);
    assert_eq!(
        hits.hit(point(home.rect.x + home.rect.width / 2.0, 20.0)),
        Some(WidgetId(PATH_SEGMENT_HIT_BASE + home_index as u64))
    );
    let plain = render_rgba(&window, 1.0);
    window.hover_segment = Some(home_index);
    let hovered = render_rgba(&window, 1.0);
    assert_ne!(plain.3, hovered.3, "home slash keeps hover glow");
    window.path_tooltip = Some(home_index);
    let tooltip_layout = compute_layout(&window);
    let bounds = header_tooltip_bounds(&window, &tooltip_layout).unwrap();
    assert!(bounds.x >= 0.0 && bounds.y >= 0.0);
    assert!(bounds.right() <= tooltip_layout.surface.right() + 0.001);
    assert!(bounds.bottom() <= tooltip_layout.surface.bottom() + 0.001);
    assert!(bounds.y >= home.rect.bottom());
    assert_eq!(
        tooltip_anchor_text(&window, &tooltip_layout),
        Some((home.rect, "Root"))
    );
}

#[test]
fn up_control_is_disabled_at_filesystem_root_and_enabled_below_it() {
    let mut window = sample_window(false, 620.0, 390.0);
    assert!(control_enabled(&window, BrowserControl::Up));
    window.path = "/".into();
    window.path_bar.set_path("/");
    assert!(!control_enabled(&window, BrowserControl::Up));
    assert!(control_enabled(&window, BrowserControl::Reload));
    window.up(&crate::listing::ListingHub::new());
    assert_eq!(window.path, "/");
}

#[test]
fn root_up_control_paints_disabled_colour_matching_back_and_forward() {
    let peak = |image: &(i32, i32, usize, Vec<u8>), rect: Rect| {
        let mut peak = 0u8;
        for y in rect.y as i32..rect.bottom() as i32 {
            for x in rect.x as i32..rect.right() as i32 {
                let (r, g, b, _) = pixel(image, x, y);
                peak = peak.max(r).max(g).max(b);
            }
        }
        peak
    };
    for root in ["/", "//", ""] {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = root.into();
        window.path_bar.set_path(root);
        let layout = compute_layout(&window);
        assert!(!control_enabled(&window, BrowserControl::Back));
        assert!(!control_enabled(&window, BrowserControl::Forward));
        assert!(!control_enabled(&window, BrowserControl::Up));
        let hits = layout.hit_map(&window);
        let up_rect = layout.control_rect(BrowserControl::Up).unwrap();
        assert_eq!(
            hits.hit(point(
                up_rect.x + up_rect.width / 2.0,
                up_rect.y + up_rect.height / 2.0
            )),
            Some(WidgetId(BrowserControl::Up.id())),
            "disabled Up stays hittable and visible"
        );
        let image = render_rgba(&window, 1.0);
        let back = peak(&image, layout.control_rect(BrowserControl::Back).unwrap());
        let forward = peak(
            &image,
            layout.control_rect(BrowserControl::Forward).unwrap(),
        );
        let up = peak(&image, up_rect);
        assert_eq!(up, back, "{root:?} up={up} back={back} forward={forward}");
        assert_eq!(up, forward, "{root:?} up={up} forward={forward}");
        let mut hovered = sample_window(false, 620.0, 390.0);
        hovered.path = root.into();
        hovered.path_bar.set_path(root);
        hovered.hover_control = Some(BrowserControl::Up);
        hovered.pressed_control = Some(BrowserControl::Up);
        let pressed = render_rgba(&hovered, 1.0);
        assert_eq!(
            peak(&pressed, up_rect),
            up,
            "{root:?} disabled Up ignores hover and press"
        );
    }
    let enabled = sample_window(false, 620.0, 390.0);
    let layout = compute_layout(&enabled);
    let image = render_rgba(&enabled, 1.0);
    let up = peak(&image, layout.control_rect(BrowserControl::Up).unwrap());
    let disabled = {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/".into();
        window.path_bar.set_path("/");
        let layout = compute_layout(&window);
        peak(
            &render_rgba(&window, 1.0),
            layout.control_rect(BrowserControl::Up).unwrap(),
        )
    };
    assert!(
        up > disabled,
        "enabled Up {up} brighter than disabled {disabled}"
    );
}

#[test]
fn header_button_hover_glows_without_rectangular_fill() {
    let make_window = || {
        let mut window = sample_window(false, 620.0, 390.0);
        window.back_stack.push("/tmp".into());
        window.forward_stack.push("/tmp/other".into());
        window
    };
    let plain_window = make_window();
    let layout = compute_layout(&plain_window);
    let plain = render_rgba(&plain_window, 1.0);
    let mut peak_deltas = Vec::new();
    for control in BrowserControl::ALL {
        let button = layout.control_rect(control).unwrap();
        let mut hovered_window = make_window();
        hovered_window.hover_control = Some(control);
        let hovered = render_rgba(&hovered_window, 1.0);
        let mut changed = 0usize;
        let mut max_delta = 0i64;
        for y in button.y as i32..button.bottom() as i32 {
            for x in button.x as i32..button.right() as i32 {
                let before = pixel(&plain, x, y);
                let after = pixel(&hovered, x, y);
                if before != after {
                    changed += 1;
                }
                max_delta = max_delta.max(
                    (i64::from(after.0) - i64::from(before.0))
                        .abs()
                        .max((i64::from(after.1) - i64::from(before.1)).abs())
                        .max((i64::from(after.2) - i64::from(before.2)).abs()),
                );
            }
        }
        assert!(changed > 0, "{control:?} hover paints glow");
        assert!(
            max_delta > 30,
            "{control:?} glyph glow is visible: {max_delta}"
        );
        peak_deltas.push(max_delta);
        let corner = pixel(&plain, (button.x + 4.0) as i32, (button.y + 4.0) as i32);
        let corner_hover = pixel(&hovered, (button.x + 4.0) as i32, (button.y + 4.0) as i32);
        let corner_delta = (i64::from(corner_hover.0) - i64::from(corner.0))
            .abs()
            .max((i64::from(corner_hover.1) - i64::from(corner.1)).abs())
            .max((i64::from(corner_hover.2) - i64::from(corner.2)).abs());
        assert!(
            corner_delta < 10,
            "{control:?} no rectangular fill at button corner: {corner_delta}"
        );
    }
    let peak_max = peak_deltas.iter().copied().max().unwrap();
    let peak_min = peak_deltas.iter().copied().min().unwrap();
    assert!(
        peak_max - peak_min <= peak_max / 3,
        "all header button glows share one peak strength: {peak_deltas:?}"
    );
}

#[test]
fn swipe_glow_lights_only_corresponding_history_arrow() {
    let make_window = || {
        let mut window = sample_window(false, 620.0, 390.0);
        window.back_stack.push("/tmp".into());
        window.forward_stack.push("/tmp/other".into());
        window
    };
    let plain_window = make_window();
    let layout = compute_layout(&plain_window);
    let plain = render_rgba(&plain_window, 1.0);
    let max_delta = |image: &(i32, i32, usize, Vec<u8>), control: BrowserControl| {
        let button = layout.control_rect(control).unwrap();
        let mut delta = 0i64;
        for y in button.y as i32..button.bottom() as i32 {
            for x in button.x as i32..button.right() as i32 {
                let before = pixel(&plain, x, y);
                let after = pixel(image, x, y);
                delta = delta.max(
                    (i64::from(after.0) - i64::from(before.0))
                        .abs()
                        .max((i64::from(after.1) - i64::from(before.1)).abs())
                        .max((i64::from(after.2) - i64::from(before.2)).abs()),
                );
            }
        }
        delta
    };
    for (direction, lit, dark) in [
        (
            SwipeDirection::Back,
            BrowserControl::Back,
            BrowserControl::Forward,
        ),
        (
            SwipeDirection::Forward,
            BrowserControl::Forward,
            BrowserControl::Back,
        ),
    ] {
        let mut window = make_window();
        window.swipe_glow = Some(direction);
        let rendered = render_rgba(&window, 1.0);
        assert!(
            max_delta(&rendered, lit) > 30,
            "{direction:?} swipe glows {lit:?}"
        );
        assert!(
            max_delta(&rendered, dark) < 10,
            "{direction:?} swipe leaves {dark:?} unchanged"
        );
    }
    let mut cleared = make_window();
    cleared.swipe_glow = None;
    assert_eq!(render_rgba(&cleared, 1.0), plain);
}

#[test]
fn header_tooltips_are_concise_and_stay_inside_window() {
    let base_window = sample_window(false, 620.0, 390.0);
    let base_layout = compute_layout(&base_window);
    let base_hits = base_layout.hit_map(&base_window);
    for control in BrowserControl::ALL {
        let label = control.tooltip();
        assert!(!label.is_empty());
        assert!(
            label.split_whitespace().count() <= 2,
            "tooltip should be one or two words: {label}"
        );
        let mut window = sample_window(false, 620.0, 390.0);
        window.tooltip = Some(control);
        let layout = compute_layout(&window);
        let rect = header_tooltip_bounds(&window, &layout).unwrap();
        let anchor = layout.control_rect(control).unwrap();
        assert!(rect.x >= 0.0 && rect.y >= 0.0);
        assert!(rect.right() <= layout.surface.right() + 0.001);
        assert!(rect.bottom() <= layout.surface.bottom() + 0.001);
        assert!(rect.y >= anchor.bottom());
        assert_eq!(layout.hit_map(&window), base_hits);
    }
    let mut window = sample_window(false, 620.0, 390.0);
    window.tooltip = Some(BrowserControl::Back);
    let layout = compute_layout(&window);
    let rect = header_tooltip_bounds(&window, &layout).unwrap();
    let plain = render_rgba(&base_window, 1.0);
    let tooltip = render_rgba(&window, 1.0);
    assert_ne!(
        pixel(&plain, (rect.x + 3.0) as i32, (rect.y + 3.0) as i32),
        pixel(&tooltip, (rect.x + 3.0) as i32, (rect.y + 3.0) as i32)
    );
}

fn assert_reduced_sort_caret(bounds: (i32, i32, i32, i32)) {
    let width = bounds.2 - bounds.0 + 1;
    let height = bounds.3 - bounds.1 + 1;
    assert_eq!(SORT_CARET_HALF_WIDTH, 4.0);
    assert_eq!(SORT_CARET_HALF_HEIGHT, 2.5);
    assert!(
        (width as f64 - 2.0 * SORT_CARET_HALF_WIDTH).abs() <= 1.0,
        "sort caret painted width {width} matches reduced size {bounds:?}"
    );
    assert!(
        (height as f64 - 2.0 * SORT_CARET_HALF_HEIGHT).abs() <= 1.0,
        "sort caret painted height {height} matches reduced size {bounds:?}"
    );
    assert!(
        width <= 8 && height <= 5,
        "sort caret is reduced: {bounds:?}"
    );
}

fn caret_ink_rows(image: &(i32, i32, usize, Vec<u8>), rect: Rect) -> Vec<usize> {
    let bg_alpha = pixel(image, rect.x.floor() as i32, rect.y.floor() as i32).3;
    let mut rows = Vec::new();
    for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
        let count = (rect.x.floor() as i32..=rect.right().ceil() as i32)
            .filter(|x| pixel(image, *x, y).3 > bg_alpha.saturating_add(3))
            .count();
        rows.push(count);
    }
    while rows.first() == Some(&0) {
        rows.remove(0);
    }
    while rows.last() == Some(&0) {
        rows.pop();
    }
    rows
}

fn caret_ink_bounds(
    image: &(i32, i32, usize, Vec<u8>),
    rect: Rect,
) -> Option<(i32, i32, i32, i32)> {
    let bg_alpha = pixel(image, rect.x.floor() as i32, rect.y.floor() as i32).3;
    let mut bounds: Option<(i32, i32, i32, i32)> = None;
    for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
        for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
            let px = pixel(image, x, y);
            if px.3 > bg_alpha.saturating_add(3) {
                bounds = Some(match bounds {
                    Some((min_x, min_y, max_x, max_y)) => {
                        (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y))
                    }
                    None => (x, y, x, y),
                });
            }
        }
    }
    bounds
}

#[test]
fn column_headers_center_titles_and_keep_carets_right_of_titles() {
    let mut window = sample_window(false, 620.0, 390.0);
    let style = UiStyle::builtin();
    let cases = [
        (SortKey::Name, "name", true),
        (SortKey::Size, "size", false),
        (SortKey::Modified, "modified", false),
    ];
    let base = compute_layout(&window).columns.unwrap();
    for (key, title, first) in cases {
        for ascending in [true, false] {
            window.order.key = key;
            window.order.ascending = ascending;
            let layout = compute_layout(&window);
            let columns = layout.columns.as_ref().unwrap();
            let cell = match key {
                SortKey::Name => columns.name_header,
                SortKey::Size => columns.size_header.unwrap(),
                SortKey::Modified => columns.modified_header.unwrap(),
            };
            let title_width =
                text_width(&style, HEADER_TITLE_FONT_SIZE, title, TextStyleWeight::Bold);
            let x = column_title_x(cell, first, title_width);
            assert!(
                (x + title_width / 2.0 - (cell.x + cell.width / 2.0)).abs() <= 1.0,
                "{title} title centered in its column"
            );
            let indicator = match key {
                SortKey::Name => columns.name_indicator,
                SortKey::Size => columns.size_indicator.unwrap(),
                SortKey::Modified => columns.modified_indicator.unwrap(),
            };
            assert!(
                (indicator.x - (x + title_width + COLUMN_INDICATOR_GAP)).abs() <= 0.01,
                "{title} caret follows title right edge with fixed gap"
            );
            assert!(indicator.x >= cell.x && indicator.right() <= cell.right());
            assert_eq!(
                indicator,
                match key {
                    SortKey::Name => base.name_indicator,
                    SortKey::Size => base.size_indicator.unwrap(),
                    SortKey::Modified => base.modified_indicator.unwrap(),
                }
            );
        }
    }
    let name_indicator = base.name_indicator;
    let size_indicator = base.size_indicator.unwrap();
    let modified_indicator = base.modified_indicator.unwrap();
    window.order.key = SortKey::Name;
    window.order.ascending = true;
    let name_image = render_rgba(&window, 1.0);
    let name_active = caret_ink_bounds(&name_image, name_indicator).unwrap();
    assert_eq!(caret_ink_bounds(&name_image, size_indicator), None);
    assert_eq!(caret_ink_bounds(&name_image, modified_indicator), None);
    window.order.key = SortKey::Size;
    let size_image = render_rgba(&window, 1.0);
    let size_active = caret_ink_bounds(&size_image, size_indicator).unwrap();
    assert_eq!(caret_ink_bounds(&size_image, name_indicator), None);
    assert_eq!(caret_ink_bounds(&size_image, modified_indicator), None);
    window.order.key = SortKey::Modified;
    let modified_image = render_rgba(&window, 1.0);
    let modified_active = caret_ink_bounds(&modified_image, modified_indicator).unwrap();
    assert_eq!(caret_ink_bounds(&modified_image, name_indicator), None);
    assert_eq!(caret_ink_bounds(&modified_image, size_indicator), None);
    window.order.key = SortKey::Size;
    window.order.ascending = false;
    let size_desc = render_rgba(&window, 1.0);
    assert_ne!(size_image.3, size_desc.3);
    let size_desc_bounds = caret_ink_bounds(&size_desc, size_indicator).unwrap();
    assert_eq!(
        size_desc_bounds, size_active,
        "ascending and descending Size carets have equal painted bounds"
    );
    assert_eq!(caret_ink_bounds(&size_desc, name_indicator), None);
    assert_eq!(caret_ink_bounds(&size_desc, modified_indicator), None);
    for bounds in [name_active, size_active, modified_active, size_desc_bounds] {
        assert_reduced_sort_caret(bounds);
    }
}

#[test]
fn active_column_caret_moves_between_fixed_title_slots() {
    let mut window = sample_window(false, 620.0, 390.0);
    let base = compute_layout(&window).columns.unwrap();
    let slots = [
        base.name_indicator,
        base.size_indicator.unwrap(),
        base.modified_indicator.unwrap(),
    ];
    assert!(slots[0].x < slots[1].x && slots[1].x < slots[2].x);
    let neutral = (
        (FILES_CARET_INK.r * 255.0).round() as u8,
        (FILES_CARET_INK.g * 255.0).round() as u8,
        (FILES_CARET_INK.b * 255.0).round() as u8,
        255,
    );
    let caret_core_shape = |image: &(i32, i32, usize, Vec<u8>), rect: Rect| {
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        let mut count = 0usize;
        for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
            for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                if pixel(image, x, y) == neutral {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                    count += 1;
                }
            }
        }
        if count == 0 {
            return None;
        }
        Some(((max_x - min_x, max_y - min_y), count))
    };
    let states = [
        (SortKey::Name, true),
        (SortKey::Name, false),
        (SortKey::Size, true),
        (SortKey::Size, false),
        (SortKey::Modified, true),
        (SortKey::Modified, false),
    ];
    let mut slot_centers: [Option<f64>; 3] = [None; 3];
    let mut slot_shapes: [Option<((i32, i32), usize)>; 3] = [None; 3];
    for (key, ascending) in states {
        window.order.key = key;
        window.order.ascending = ascending;
        window.hover_column = None;
        let image = render_rgba(&window, 1.0);
        let active = match key {
            SortKey::Name => 0,
            SortKey::Size => 1,
            SortKey::Modified => 2,
        };
        for (index, slot) in slots.iter().enumerate() {
            let core = caret_core_shape(&image, *slot);
            if index == active {
                let shape =
                    core.unwrap_or_else(|| panic!("active {key:?} caret painted in slot {index}"));
                let bounds = caret_ink_bounds(&image, *slot).unwrap();
                assert_reduced_sort_caret(bounds);
                let center_x = (bounds.0 + bounds.2) as f64 / 2.0;
                let slot_center = slot.x + slot.width / 2.0;
                assert!(
                    (center_x - slot_center).abs() <= 1.5,
                    "active {key:?} caret center {center_x} near slot {slot_center}"
                );
                match slot_centers[index] {
                    None => slot_centers[index] = Some(center_x),
                    Some(reference) => assert!(
                        (center_x - reference).abs() <= 1.0,
                        "slot {index} active caret stayed fixed across directions"
                    ),
                }
                match slot_shapes[index] {
                    None => slot_shapes[index] = Some(shape),
                    Some(reference) => assert_eq!(
                        shape, reference,
                        "slot {index} caret size stayed fixed for {key:?} ascending={ascending}"
                    ),
                }
            } else {
                assert!(
                    core.is_none(),
                    "inactive slot {index} paints no caret for {key:?}"
                );
            }
        }
    }
    let centers = slot_centers.map(Option::unwrap);
    assert!(centers[0] < centers[1] && centers[1] < centers[2]);
    for hover in [
        Some(SortKey::Name),
        Some(SortKey::Size),
        Some(SortKey::Modified),
    ] {
        window.order.key = SortKey::Name;
        window.order.ascending = true;
        window.hover_column = hover;
        let columns = compute_layout(&window).columns.unwrap();
        assert_eq!(columns.name_indicator, slots[0]);
        assert_eq!(columns.size_indicator.unwrap(), slots[1]);
        assert_eq!(columns.modified_indicator.unwrap(), slots[2]);
        let image = render_rgba(&window, 1.0);
        for (index, slot) in slots.iter().enumerate() {
            let core = caret_core_shape(&image, *slot);
            if index == 0 {
                assert_eq!(
                    core.unwrap(),
                    slot_shapes[0].unwrap(),
                    "active Name caret keeps its size when hovering {hover:?}"
                );
            } else {
                assert!(
                    core.is_none(),
                    "inactive slot {index} paints no caret when hovering {hover:?}"
                );
            }
        }
    }
}

#[test]
fn sort_clicks_keep_all_caret_rects_fixed() {
    let mut window = sample_window(false, 620.0, 390.0);
    let base = compute_layout(&window).columns.unwrap();
    let slots = [
        base.name_indicator,
        base.size_indicator.unwrap(),
        base.modified_indicator.unwrap(),
    ];
    let assert_titles_centered = |columns: &ColumnLayout| {
        let cases = [
            (columns.name_header, columns.name_indicator, "name", true),
            (
                columns.size_header.unwrap(),
                columns.size_indicator.unwrap(),
                "size",
                false,
            ),
            (
                columns.modified_header.unwrap(),
                columns.modified_indicator.unwrap(),
                "modified",
                false,
            ),
        ];
        for (cell, indicator, title, first) in cases {
            let title_width = column_header_title_width(title);
            let title_x = column_title_x(cell, first, title_width);
            assert!(
                (title_x + title_width / 2.0 - (cell.x + cell.width / 2.0)).abs() <= 1.0,
                "{title} title stays centered"
            );
            assert!(
                (indicator.x - (title_x + title_width + COLUMN_INDICATOR_GAP)).abs() <= 0.01,
                "{title} caret slot stays fixed relative to its centered title"
            );
        }
    };
    assert_titles_centered(&base);
    let neutral = (
        (FILES_CARET_INK.r * 255.0).round() as u8,
        (FILES_CARET_INK.g * 255.0).round() as u8,
        (FILES_CARET_INK.b * 255.0).round() as u8,
        255,
    );
    let caret_core_bounds =
        |image: &(i32, i32, usize, Vec<u8>), rect: Rect| -> Option<(i32, i32, i32, i32)> {
            let mut bounds: Option<(i32, i32, i32, i32)> = None;
            for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
                for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                    if pixel(image, x, y) == neutral {
                        bounds = Some(match bounds {
                            Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                            None => (x, y, x, y),
                        });
                    }
                }
            }
            bounds
        };
    let initial_image = render_rgba(&window, 1.0);
    let initial_bounds = slots.map(|slot| caret_core_bounds(&initial_image, slot));
    assert!(initial_bounds[0].is_some());
    assert_eq!(initial_bounds[1], None);
    assert_eq!(initial_bounds[2], None);
    let mut ascending_bounds: [Option<(i32, i32, i32, i32)>; 3] = [None; 3];
    let mut descending_bounds: [Option<(i32, i32, i32, i32)>; 3] = [None; 3];
    ascending_bounds[0] = initial_bounds[0];
    let mut previous_bounds = initial_bounds;
    let mut previous_pixels = initial_image.3.clone();
    let clicks = [
        SortKey::Size,
        SortKey::Size,
        SortKey::Modified,
        SortKey::Modified,
        SortKey::Name,
        SortKey::Name,
    ];
    for (click_index, key) in clicks.into_iter().enumerate() {
        window.hover_column = Some(key);
        window.sort_by_column(key);
        let columns = compute_layout(&window).columns.unwrap();
        assert_titles_centered(&columns);
        assert_eq!(
            columns.name_indicator, slots[0],
            "Name caret slot fixed after click {click_index} {key:?}"
        );
        assert_eq!(
            columns.size_indicator.unwrap(),
            slots[1],
            "Size caret slot fixed after click {click_index} {key:?}"
        );
        assert_eq!(
            columns.modified_indicator.unwrap(),
            slots[2],
            "Modified caret slot fixed after click {click_index} {key:?}"
        );
        let active = match key {
            SortKey::Name => 0,
            SortKey::Size => 1,
            SortKey::Modified => 2,
        };
        let image = render_rgba(&window, 1.0);
        assert_ne!(
            image.3, previous_pixels,
            "sort click {click_index} visibly changes the rendered frame"
        );
        let bounds = slots.map(|slot| caret_core_bounds(&image, slot));
        for (index, bound) in bounds.iter().enumerate() {
            if index == active {
                let bound = bound.unwrap_or_else(|| {
                    panic!("active {key:?} caret painted after click {click_index}")
                });
                if window.order.ascending {
                    match ascending_bounds[index] {
                        Some(reference) => assert_eq!(
                            bound, reference,
                            "active {key:?} ascending caret after click {click_index}"
                        ),
                        None => ascending_bounds[index] = Some(bound),
                    }
                } else {
                    match descending_bounds[index] {
                        Some(reference) => assert_eq!(
                            bound, reference,
                            "active {key:?} descending caret after click {click_index}"
                        ),
                        None => descending_bounds[index] = Some(bound),
                    }
                }
            } else {
                assert_eq!(
                    *bound, None,
                    "inactive slot {index} paints no caret after click {click_index} {key:?}"
                );
            }
        }
        assert_ne!(
            bounds[active], previous_bounds[active],
            "clicked {key:?} column caret moves/toggles visibly after click {click_index}"
        );
        previous_bounds = bounds;
        previous_pixels = image.3.clone();
    }
    for index in 0..3 {
        assert_ne!(
            ascending_bounds[index].unwrap(),
            descending_bounds[index].unwrap(),
            "active ascending and descending caret glyphs differ for slot {index}"
        );
    }
}

#[test]
fn reduced_sort_carets_keep_direction_legible() {
    let mut window = sample_window(false, 620.0, 390.0);
    let slot = compute_layout(&window).columns.unwrap().name_indicator;
    window.order.key = SortKey::Name;
    window.order.ascending = true;
    let ascending = render_rgba(&window, 1.0);
    let ascending_bounds = caret_ink_bounds(&ascending, slot).unwrap();
    assert_reduced_sort_caret(ascending_bounds);
    let ascending_rows = caret_ink_rows(&ascending, slot);
    assert!(ascending_rows.len() >= 4);
    assert!(
        ascending_rows.first() < ascending_rows.last(),
        "ascending triangle widens downward: {ascending_rows:?}"
    );
    window.order.ascending = false;
    let descending = render_rgba(&window, 1.0);
    let descending_bounds = caret_ink_bounds(&descending, slot).unwrap();
    assert_eq!(ascending_bounds, descending_bounds);
    let descending_rows = caret_ink_rows(&descending, slot);
    assert_eq!(ascending_rows.len(), descending_rows.len());
    assert!(
        descending_rows.first() > descending_rows.last(),
        "descending triangle narrows downward: {descending_rows:?}"
    );
    assert_ne!(ascending.3, descending.3);
    let columns = compute_layout(&window).columns.unwrap();
    assert_eq!(
        caret_ink_bounds(&ascending, columns.size_indicator.unwrap()),
        None
    );
    assert_eq!(
        caret_ink_bounds(&descending, columns.size_indicator.unwrap()),
        None
    );
}

#[test]
fn column_carets_use_neutral_ink_without_accent_or_hover_colour() {
    assert!((FILES_CARET_INK.r - FILES_CARET_INK.g).abs() < f64::EPSILON);
    assert!((FILES_CARET_INK.g - FILES_CARET_INK.b).abs() < f64::EPSILON);
    assert!((FILES_CARET_INK.a - 1.0).abs() < f64::EPSILON);
    let expected = (
        (FILES_CARET_INK.r * 255.0).round() as u8,
        (FILES_CARET_INK.g * 255.0).round() as u8,
        (FILES_CARET_INK.b * 255.0).round() as u8,
        255,
    );
    let mut window = sample_window(false, 620.0, 390.0);
    let base_style = window.style;
    let base = compute_layout(&window).columns.unwrap();
    let slots = [
        base.name_indicator,
        base.size_indicator.unwrap(),
        base.modified_indicator.unwrap(),
    ];
    let states = [
        (SortKey::Name, true, None),
        (SortKey::Name, false, None),
        (SortKey::Size, true, None),
        (SortKey::Size, false, None),
        (SortKey::Modified, true, None),
        (SortKey::Modified, false, None),
        (SortKey::Name, true, Some(SortKey::Name)),
        (SortKey::Name, false, Some(SortKey::Name)),
        (SortKey::Size, true, Some(SortKey::Size)),
        (SortKey::Size, false, Some(SortKey::Size)),
        (SortKey::Modified, true, Some(SortKey::Modified)),
        (SortKey::Modified, false, Some(SortKey::Modified)),
    ];
    for (key, ascending, hover) in states {
        window.style = base_style;
        window.order.key = key;
        window.order.ascending = ascending;
        window.hover_column = hover;
        let active = match key {
            SortKey::Name => 0,
            SortKey::Size => 1,
            SortKey::Modified => 2,
        };
        let neutral = render_rgba(&window, 1.0);
        let tint = Paint::from_rgb8(255, 0, 0, 1.0);
        window.style.accent = tint;
        window.style.hover = tint;
        window.style.selection = tint;
        window.style.dim = tint;
        let tinted = render_rgba(&window, 1.0);
        for (index, slot) in slots.iter().enumerate() {
            let mut opaque = 0usize;
            let mut expected_pixels = 0usize;
            for y in slot.y.floor() as i32..=slot.bottom().ceil() as i32 {
                for x in slot.x.floor() as i32..=slot.right().ceil() as i32 {
                    let neutral_pixel = pixel(&neutral, x, y);
                    let tinted_pixel = pixel(&tinted, x, y);
                    assert_eq!(
                        neutral_pixel, tinted_pixel,
                        "column {index} caret area stays neutral in {key:?} ascending={ascending} hover={hover:?} at ({x}, {y})"
                    );
                    if neutral_pixel == expected {
                        expected_pixels += 1;
                    }
                    if neutral_pixel.3 == 255 {
                        opaque += 1;
                        assert_eq!(
                            neutral_pixel, expected,
                            "column {index} caret colour is constant in {key:?} ascending={ascending} hover={hover:?} at ({x}, {y})"
                        );
                    }
                }
            }
            if index == active {
                assert!(
                    opaque > 0 && expected_pixels > 0,
                    "active column {index} paints opaque neutral caret pixels in {key:?} ascending={ascending} hover={hover:?}"
                );
            } else {
                assert_eq!(
                    expected_pixels, 0,
                    "inactive column {index} paints no neutral caret pixels in {key:?} ascending={ascending} hover={hover:?}"
                );
                assert_eq!(
                    opaque, 0,
                    "inactive column {index} paints no opaque caret pixels in {key:?} ascending={ascending} hover={hover:?}"
                );
            }
        }
    }
}

#[test]
fn modified_column_values_right_align_like_size() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.selection = None;
    window.hover_row = None;
    window.rows[0].modified_ms = 1_796_126_400_000;
    let layout = compute_layout(&window);
    let list = layout.list.unwrap();
    let columns = layout.columns.unwrap();
    let row = row_rect(list, 0, window.scroll.offset);
    let image = render_rgba(&window, 1.0);
    let text = listing_modified_text(&window.rows[0]);
    let w = text_width(
        &UiStyle::builtin(),
        window.style.meta_size,
        &text,
        TextStyleWeight::Normal,
    );
    let cell_x = row.x + (columns.modified_column.unwrap().x - columns.name_column.x);
    let label = right_aligned_meta_label(
        cell_x,
        columns.modified_column.unwrap().width,
        row.y + CELL_PAD_Y,
        ROW_HEIGHT - 2.0 * CELL_PAD_Y,
        w,
    );
    assert_eq!(
        label.right(),
        cell_x + columns.modified_column.unwrap().width - META_CELL_PAD_RIGHT
    );
    let mut min_ink = i32::MAX;
    let mut max_ink = i32::MIN;
    for y in row.y as i32..row.bottom() as i32 {
        for x in
            (cell_x + 1.0) as i32..(cell_x + columns.modified_column.unwrap().width - 1.0) as i32
        {
            let px = pixel(&image, x, y);
            if px.3 > 170 {
                min_ink = min_ink.min(x);
                max_ink = max_ink.max(x);
            }
        }
    }
    assert!(min_ink <= max_ink);
    assert!(
        max_ink >= (label.right() - 4.0) as i32,
        "modified text reaches the right column edge: max={max_ink}, right={}",
        label.right()
    );
    let modified_column = columns.modified_column.unwrap();
    assert!(
        modified_column.right() - label.right() >= 8.0,
        "modified text keeps a clear right inset from the column edge"
    );
    assert!(
        modified_column.right() - (max_ink + 1) as f64 >= 8.0,
        "modified ink keeps a clear right inset from the column edge"
    );
    assert!(
        min_ink > (cell_x + META_CELL_PAD_LEFT).floor() as i32,
        "modified text is not left-aligned: min={min_ink}"
    );
}

#[test]
fn meta_cells_keep_right_inset_from_columns_and_listing_edges() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.selection = None;
    window.hover_row = None;
    let layout = compute_layout(&window);
    let list = layout.list.unwrap();
    let columns = layout.columns.unwrap();
    let row = row_rect(list, 0, window.scroll.offset);
    let image = render_rgba(&window, 1.0);
    let size_col = columns.size_column.unwrap();
    let modified_col = columns.modified_column.unwrap();
    for (kind, column, text) in [
        ("size", size_col, listing_size_text(&window.rows[0])),
        (
            "modified",
            modified_col,
            listing_modified_text(&window.rows[0]),
        ),
    ] {
        if text.is_empty() {
            continue;
        }
        let w = text_width(
            &UiStyle::builtin(),
            window.style.meta_size,
            &text,
            TextStyleWeight::Normal,
        );
        let cell_x = row.x + (column.x - columns.name_column.x);
        let label = right_aligned_meta_label(
            cell_x,
            column.width,
            row.y + CELL_PAD_Y,
            ROW_HEIGHT - 2.0 * CELL_PAD_Y,
            w,
        );
        assert_eq!(label.right(), cell_x + column.width - META_CELL_PAD_RIGHT);
        assert!(column.right() - label.right() >= 8.0, "{kind} label inset");
        assert!(list.right() - label.right() >= 8.0, "{kind} listing inset");
        let mut max_ink = i32::MIN;
        for y in row.y as i32..row.bottom() as i32 {
            for x in (column.x as i32)..(column.right() as i32) {
                if pixel(&image, x, y).3 > 170 {
                    max_ink = max_ink.max(x);
                }
            }
        }
        assert!(max_ink > i32::MIN, "{kind} value paints ink");
        assert!(
            column.right() - (max_ink + 1) as f64 >= 8.0,
            "{kind} ink gap from column edge"
        );
    }
    assert!(modified_col.right() <= list.right() + 0.001);
}

#[test]
fn row_content_left_and_right_padding_are_symmetric_across_states_and_widths() {
    let ui_style = UiStyle::builtin();
    let template = window_with_code_entry(true, 620.0, 390.0);
    let (cell_width, cell_height) =
        measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &template));
    let rows = template.rows.clone();
    for (label, index) in test_row_indices(&template) {
        if label == "hidden" {
            continue;
        }
        let entry = &rows[index];
        let (icon_layout, _) = icon_layout_for(&ui_style, &template, entry);
        let ink = icon_ink_bounds(&icon_layout);
        for (state, selection, hover) in [
            ("normal", None, None),
            ("hover", None, Some(index)),
            ("selected", Some(index), None),
            ("selected-hover", Some(index), Some(index)),
        ] {
            for width in [520.0, 900.0] {
                let mut window = window_with_code_entry(true, width, 390.0);
                window.selection = selection;
                window.hover_row = hover;
                let layout = compute_layout(&window);
                let list = layout.list.unwrap();
                let columns = layout.columns.unwrap();
                let row = row_rect(list, index, window.scroll.offset);
                let placement = row_icon_placement(row, ink, cell_width, cell_height);
                let split_x = placement.cell.right() + placement.visual_pad / 2.0;
                let image = render_rgba(&window, 1.0);
                let (left, _, _, _, name_left) =
                    rendered_row_ink_gaps(&image, row, 1.0, split_x, columns.name_column.right());
                assert!(
                    (left - (placement.ink_left - row.x)).abs() <= 1.0,
                    "{label} {state} {width} painted icon left {left} vs {}",
                    placement.ink_left - row.x
                );
                assert!(
                    (name_left - placement.name_ink_left).abs() <= 1.0,
                    "{label} {state} {width} painted name {name_left} vs fixed {}",
                    placement.name_ink_left
                );
                let modified_col = columns.modified_column.unwrap();
                let text = listing_modified_text(&window.rows[index]);
                let text_w = text_width(
                    &ui_style,
                    window.style.meta_size,
                    &text,
                    TextStyleWeight::Normal,
                );
                window.policy.show_size = false;
                window.policy.show_modified = false;
                let blank = render_rgba(&window, 1.0);
                assert_eq!((image.0, image.1, image.2), (blank.0, blank.1, blank.2));
                let mut max_ink = i32::MIN;
                for y in row.y as i32..(row.bottom() as i32).min(image.1) {
                    for x in modified_col.x as i32..(row.right() as i32).min(image.0) {
                        let after = pixel(&image, x, y);
                        let before = pixel(&blank, x, y);
                        if after != before && after.0 > 130 && after.1 > 130 && after.2 > 130 {
                            max_ink = max_ink.max(x);
                        }
                    }
                }
                assert!(
                    max_ink > i32::MIN,
                    "{label} {state} {width} modified ink painted"
                );
                let right = row.right() - (max_ink + 1) as f64;
                assert!(
                    modified_col.width >= text_w + META_CELL_PAD_LEFT + META_CELL_PAD_RIGHT - 0.01,
                    "{label} {state} {width} modified column fits full date"
                );
                assert!(
                    (right - (META_CELL_PAD_RIGHT - 2.0)).abs() <= 1.5,
                    "{label} {state} {width} right inset {right}"
                );
            }
        }
    }
}

#[test]
fn popup_frost_backdrop_cache_reuses_and_invalidates() {
    let mut window = sample_window(false, 620.0, 390.0);
    let layout = compute_layout(&window);
    let arrow_index = layout
        .segments
        .iter()
        .position(|segment| segment.target.is_empty())
        .unwrap();
    window.breadcrumb_menu = Some(BreadcrumbMenu {
        arrow_index,
        parent: "/".into(),
        entries: vec![crate::browser::BreadcrumbEntry {
            label: "tinoy".into(),
            path: "/tinoy".into(),
            current: true,
        }],
        scroll_offset: 0.0,
        horizontal_scroll_offset: 0.0,
    });
    let _ = render_rgba(&window, 1.0);
    let first = {
        let cache = window.menu_frost_cache.borrow();
        let entry = cache.as_ref().unwrap();
        (entry.key, entry.surface.clone())
    };
    window.hover_breadcrumb_menu_row = Some(0);
    let _ = render_rgba(&window, 1.0);
    let second = {
        let cache = window.menu_frost_cache.borrow();
        let entry = cache.as_ref().unwrap();
        (entry.key, entry.surface.clone())
    };
    assert_eq!(first.0, second.0);
    assert!(std::rc::Rc::ptr_eq(&first.1, &second.1));
    window.selection = Some(1);
    let _ = render_rgba(&window, 1.0);
    let third = {
        let cache = window.menu_frost_cache.borrow();
        let entry = cache.as_ref().unwrap();
        (entry.key, entry.surface.clone())
    };
    assert_ne!(first.0, third.0);
    assert!(!std::rc::Rc::ptr_eq(&first.1, &third.1));
    window.rows[0].name = "renamed".into();
    window.rows[0].display_name = "renamed".into();
    let _ = render_rgba(&window, 1.0);
    let fourth = {
        let cache = window.menu_frost_cache.borrow();
        let entry = cache.as_ref().unwrap();
        (entry.key, entry.surface.clone())
    };
    assert_ne!(third.0, fourth.0);
    assert!(!std::rc::Rc::ptr_eq(&third.1, &fourth.1));
}

#[test]
fn path_edit_draws_visible_focused_caret_and_selection() {
    let expected = (
        (FILES_CARET_INK.r * 255.0).round() as u8,
        (FILES_CARET_INK.g * 255.0).round() as u8,
        (FILES_CARET_INK.b * 255.0).round() as u8,
        255,
    );
    let mut window = sample_window(false, 620.0, 390.0);
    window.path = "/tmp/demo".into();
    window.path_bar.set_path("/tmp/demo");
    window.path_bar.begin_edit();
    window.path_bar.input_mut().set_cursor(4);
    let layout = compute_layout(&window);
    let outline = path_edit_box_rect(&layout);
    let content = path_edit_text_rect(&layout);
    let top = content.y - outline.y;
    let bottom = outline.bottom() - content.bottom();
    let left = content.x - outline.x;
    let right = outline.right() - content.right();
    assert!(top > 0.0);
    assert_eq!(top, bottom, "path input top and bottom padding match");
    assert_eq!(top, left, "path input left padding matches top padding");
    assert_eq!(left, right, "path input right padding matches left padding");
    let metrics = measure_canvas(|canvas| {
        text_layout(
            canvas,
            &UiStyle::builtin(),
            PATH_FONT_SIZE,
            window.style.ink,
            TextStyleWeight::Normal,
            window.path_bar.input().text(),
        )
        .1
    });
    let text_y = content.y + ((content.height - metrics.logical_height.ceil()) * 0.5).floor();
    let centered_y = content.y + (content.height - metrics.logical_height.ceil()) / 2.0;
    assert!(
        (text_y - centered_y).abs() <= 1.0,
        "path input text is vertically centered in its inner rect"
    );
    let border = pixel(
        &render_rgba(&window, 1.0),
        outline.x as i32,
        (outline.y + 1.0) as i32,
    );
    let inner = pixel(
        &render_rgba(&window, 1.0),
        (outline.x + 1.0) as i32,
        (outline.y + 1.0) as i32,
    );
    assert_eq!(border, inner, "path input is borderless");
    let caret_x = path_edit_caret_x(&window, &layout, 4).unwrap();
    let image = render_rgba(&window, 1.0);
    let y = (content.y + content.height / 2.0) as i32;
    let x = caret_x.round() as i32;
    let caret = pixel(&image, x, y);
    assert_eq!(caret, expected, "path caret uses constant neutral ink");
    let tint = Paint::from_rgb8(255, 0, 0, 1.0);
    window.style.accent = tint;
    window.style.hover = tint;
    window.style.selection = tint;
    let tinted = render_rgba(&window, 1.0);
    assert_eq!(
        pixel(&tinted, x, y),
        expected,
        "path caret keeps neutral ink when style accent and hover are tinted"
    );
    let end_cursor = window.path_bar.input().text().chars().count();
    window.path_bar.input_mut().set_cursor(end_cursor);
    let layout = compute_layout(&window);
    let end_caret_x =
        path_edit_caret_x(&window, &layout, window.path_bar.input().cursor()).unwrap();
    assert_ne!(end_caret_x, caret_x);
    let image = render_rgba(&window, 1.0);
    let end_caret = pixel(&image, end_caret_x.round() as i32, y);
    assert_eq!(
        end_caret, expected,
        "caret follows the cursor after editing with constant neutral ink"
    );
    assert_eq!(
        layout
            .hit_map(&window)
            .hit(point(layout.path_area.x + 10.0, 20.0)),
        Some(WidgetId(9))
    );
    window.path_bar.input_mut().select_all();
    let selected = render_rgba(&window, 1.0);
    assert_ne!(image.3, selected.3, "selection remains painted");
}

#[test]
fn path_edit_box_has_symmetric_padding_and_centered_text() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.path = "/home/tinoy".into();
    window.path_bar.set_path("/home/tinoy");
    window.path_bar.begin_edit();
    let layout = compute_layout(&window);
    let outline = path_edit_box_rect(&layout);
    let inner = path_edit_text_rect(&layout);
    let top = inner.y - outline.y;
    let bottom = outline.bottom() - inner.bottom();
    let left = inner.x - outline.x;
    let right = outline.right() - inner.right();
    assert!(top > 0.0);
    assert_eq!(top, bottom, "top and bottom padding match");
    assert_eq!(top, left, "left padding matches vertical padding");
    assert_eq!(left, right, "right padding matches left padding");
    let metrics = measure_canvas(|canvas| {
        text_layout(
            canvas,
            &UiStyle::builtin(),
            PATH_FONT_SIZE,
            window.style.ink,
            TextStyleWeight::Normal,
            window.path_bar.input().text(),
        )
        .1
    });
    let pixel_height = metrics.logical_height.ceil();
    let text_y = inner.y + ((inner.height - pixel_height) * 0.5).floor();
    let inner_center = inner.y + inner.height / 2.0;
    let text_center = text_y + pixel_height / 2.0;
    assert!(
        (inner_center - text_center).abs() <= 1.0,
        "text baseline is vertically centered in the inner rect"
    );
    let caret_x = path_edit_caret_x(&window, &layout, 0).unwrap();
    assert!(
        (caret_x - inner.x).abs() <= 0.01,
        "caret starts at the padded inner left edge"
    );
    assert_eq!(
        layout
            .hit_map(&window)
            .hit(point(outline.x + 1.0, outline.y + 1.0)),
        Some(WidgetId(9)),
        "padding stays inside the path input hit region"
    );
}

#[test]
fn status_rename_caret_uses_constant_neutral_ink() {
    let expected = (
        (FILES_CARET_INK.r * 255.0).round() as u8,
        (FILES_CARET_INK.g * 255.0).round() as u8,
        (FILES_CARET_INK.b * 255.0).round() as u8,
        255,
    );
    let mut window = sample_window(false, 620.0, 390.0);
    window.selection = Some(0);
    assert!(window.begin_status_rename());
    window.status_rename.as_mut().unwrap().input.set_cursor(2);
    let layout = compute_layout(&window);
    let area = status_rename_area(&layout);
    let image = render_rgba(&window, 1.0);
    let mut found = 0usize;
    for y in area.y.floor() as i32..=area.bottom().ceil() as i32 {
        for x in area.x.floor() as i32..=area.right().ceil() as i32 {
            if pixel(&image, x, y) == expected {
                found += 1;
            }
        }
    }
    assert!(found > 0, "rename caret paints constant neutral ink");
    let tint = Paint::from_rgb8(255, 0, 0, 1.0);
    window.style.accent = tint;
    window.style.hover = tint;
    window.style.selection = tint;
    let tinted = render_rgba(&window, 1.0);
    for y in area.y.floor() as i32..=area.bottom().ceil() as i32 {
        for x in area.x.floor() as i32..=area.right().ceil() as i32 {
            assert_eq!(
                pixel(&image, x, y),
                pixel(&tinted, x, y),
                "rename caret keeps neutral ink when style accent and hover are tinted at ({x}, {y})"
            );
        }
    }
}

fn generated_large_entries(count: usize) -> Vec<DirEntry> {
    (0..count)
        .map(|index| {
            let is_dir = index % 17 == 0;
            let name = format!(
                "{}entry-{index:05}-{}.{}",
                if index % 23 == 0 { "dir_" } else { "file_" },
                ["alpha", "beta", "gamma", "delta", "epsilon"][index % 5],
                ["txt", "rs", "png", "json", "md"][index % 5]
            );
            DirEntry {
                display_name: name.clone(),
                hidden: index % 31 == 0,
                path: format!("/tmp/generated-fixture/{name}"),
                name,
                kind: if is_dir {
                    crate::fs::EntryKind::Directory
                } else {
                    crate::fs::EntryKind::File
                },
                is_dir,
                is_symlink: false,
                is_executable: index % 13 == 0,
                size: if is_dir {
                    0
                } else {
                    (index as u64 * 7919) % 9_000_000
                },
                modified_ms: 1_700_000_000_000 + index as u64 * 37_000,
            }
        })
        .collect()
}

fn generated_large_window(count: usize) -> BrowserWindow {
    let mut options = sample_options();
    options.width = 900.0;
    options.height = 720.0;
    options.show_hidden = true;
    let mut window = BrowserWindow::new(1, "/tmp/generated-fixture", options);
    window.items = generated_large_entries(count);
    window.rerender();
    window
}

#[test]
fn scroll_frames_reuse_meta_widths_and_row_layouts_with_bounded_work() {
    let mut window = generated_large_window(3000);
    let layout = compute_layout(&window);
    let visible = layout.visible_row_range(&window).count();
    assert!(visible > 0 && visible < 40);
    assert_eq!(window.render_cache.borrow().meta_builds, 1);
    reset_text_layout_cache_stats();
    let map = layout.hit_map(&window);
    let row_regions = map
        .regions()
        .iter()
        .filter(|region| region.id.0 >= 1000 && region.id.0 < BREADCRUMB_ROW_HIT_BASE)
        .count();
    assert_eq!(row_regions, visible);

    let initial_bytes = render_rgba(&window, 1.0);
    assert_eq!(window.render_cache.borrow().meta_builds, 1);
    assert_eq!(window.render_cache.borrow().row_text_builds, visible as u64);
    let (_, first_misses) = text_layout_cache_stats();
    assert!(first_misses <= visible as u64 * 5 + 80);

    for _ in 0..20 {
        window.scroll.offset = 1500.0;
        let _ = compute_layout(&window);
    }
    assert_eq!(
        window.render_cache.borrow().meta_builds,
        1,
        "scroll layout reuses measured column widths"
    );

    window.scroll.offset = 0.0;
    let _ = render_rgba(&window, 1.0);
    window.scroll.offset = 4.0 * ROW_HEIGHT;
    let before = window.render_cache.borrow().row_text_builds;
    reset_text_layout_cache_stats();
    let _ = render_rgba(&window, 1.0);
    let after = window.render_cache.borrow().row_text_builds;
    assert_eq!(
        after - before,
        4,
        "scroll by four rows formats only new rows"
    );
    let (_, scroll_misses) = text_layout_cache_stats();
    assert!(
        scroll_misses <= 20,
        "scroll frame lays out only newly exposed rows: {scroll_misses}"
    );
    assert!(scroll_misses < visible as u64 * 4);

    window.scroll.offset = 200.0 * ROW_HEIGHT;
    let before = window.render_cache.borrow().row_text_builds;
    reset_text_layout_cache_stats();
    let _ = render_rgba(&window, 1.0);
    let after = window.render_cache.borrow().row_text_builds;
    assert_eq!(after - before, visible as u64);
    let (_, far_misses) = text_layout_cache_stats();
    assert!(
        far_misses <= visible as u64 * 4 + 20,
        "far scroll lays out visible rows only: {far_misses}"
    );

    window.scroll.offset = 0.0;
    let before = window.render_cache.borrow().row_text_builds;
    reset_text_layout_cache_stats();
    let back_bytes = render_rgba(&window, 1.0);
    let after = window.render_cache.borrow().row_text_builds;
    assert_eq!(after, before, "return scroll reuses cached row metadata");
    let (_, back_misses) = text_layout_cache_stats();
    assert_eq!(back_misses, 0, "return scroll reuses cached layouts");
    assert_eq!(
        initial_bytes.3, back_bytes.3,
        "cached scroll frame pixels stay stable"
    );
    assert!(window.render_cache.borrow().meta_builds == 1);
}

#[test]
fn row_metadata_cache_stays_bounded_and_invalidates_by_identity() {
    let window = generated_large_window(3000);
    let rows = window.rows.clone();
    {
        let mut cache = window.render_cache.borrow_mut();
        for entry in &rows {
            let _ = cache.row_texts_mut(entry);
        }
        assert_eq!(cache.row_texts.len(), ROW_TEXT_CACHE_CAP);
    }
    let entry = rows[0].clone();
    {
        let mut cache = window.render_cache.borrow_mut();
        let _ = cache.row_texts_mut(&entry);
    }
    let before = window.render_cache.borrow().row_text_builds;
    {
        let mut cache = window.render_cache.borrow_mut();
        let changed = DirEntry {
            size: entry.size + 1,
            ..entry.clone()
        };
        let texts = cache.row_texts_mut(&changed);
        assert_eq!(texts.size_text, listing_size_text(&changed));
    }
    assert_eq!(window.render_cache.borrow().row_text_builds, before + 1);
}

#[test]
fn blur_argb32_matches_reference_box_blur() {
    let mut buffer: Vec<u8> = (0..24).map(|index| (index * 37 % 251) as u8).collect();
    let mut reference = buffer.clone();
    let (width, height, radius) = (3usize, 2usize, 1usize);
    let kernel = 2 * radius + 1;
    let stride = width * 4;
    let mut tmp = vec![0u8; stride * height];
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0usize; 4];
            for i in 0..kernel {
                let sx = (x + i).saturating_sub(radius).min(width - 1);
                let offset = y * stride + sx * 4;
                for c in 0..4 {
                    sum[c] += usize::from(reference[offset + c]);
                }
            }
            for c in 0..4 {
                tmp[y * stride + x * 4 + c] = (sum[c] / kernel) as u8;
            }
        }
    }
    for x in 0..width {
        for y in 0..height {
            let mut sum = [0usize; 4];
            for i in 0..kernel {
                let sy = (y + i).saturating_sub(radius).min(height - 1);
                let offset = sy * stride + x * 4;
                for c in 0..4 {
                    sum[c] += usize::from(tmp[offset + c]);
                }
            }
            for c in 0..4 {
                reference[y * stride + x * 4 + c] = (sum[c] / kernel) as u8;
            }
        }
    }
    glow::blur_argb32(&mut buffer, width, height, radius, 1);
    assert_eq!(buffer, reference);
}

#[test]
fn popup_surface_cache_key_tracks_selection_and_rows_revisions() {
    let mut window = generated_large_window(120);
    let style = UiStyle::builtin();
    let rect = Rect::new(10.0, 10.0, 200.0, 160.0);
    let key = |window: &BrowserWindow| {
        let layout = compute_layout(window);
        popup_surface_cache_key(window, &layout, rect, &style, 1.0, 1.0)
    };
    let base = key(&window);
    assert!(window.select_all());
    let selected = key(&window);
    assert_ne!(selected, base, "selection revision invalidates popup cache");
    assert!(window.toggle_row(1));
    let toggled = key(&window);
    assert_ne!(
        toggled, selected,
        "picked row change invalidates popup cache"
    );
    window.rerender();
    assert_ne!(
        key(&window),
        toggled,
        "rows revision invalidates popup cache"
    );
}

#[test]
fn premultiplied_preview_surface_handles_opaque_translucent_and_transparent_pixels() {
    let rgba = vec![255, 0, 0, 128, 10, 20, 30, 255, 99, 88, 77, 0];
    let surface = premultiplied_preview_surface(3, 1, &rgba).unwrap();
    let stride = surface.stride() as usize;
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(&data[..stride]))
        .unwrap();
    let pixel = |x: usize| {
        let offset = x * 4;
        if cfg!(target_endian = "little") {
            (
                bytes[offset + 2],
                bytes[offset + 1],
                bytes[offset],
                bytes[offset + 3],
            )
        } else {
            (
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
                bytes[offset],
            )
        }
    };
    assert_eq!(pixel(0), (128, 0, 0, 128));
    assert_eq!(pixel(1), (10, 20, 30, 255));
    assert_eq!(pixel(2), (0, 0, 0, 0));
}

#[test]
fn drag_icon_surface_renders_emoji_and_count_badge_at_logical_size() {
    let single = render_drag_icon("📄", 1).unwrap();
    assert_eq!((single.width(), single.height()), (42, 42));
    let mut single_bytes = Vec::new();
    single
        .with_data(|data| single_bytes.extend_from_slice(data))
        .unwrap();
    assert_eq!(single_bytes[3], 0, "rounded icon corner stays transparent");
    assert!(
        single_bytes.chunks_exact(4).any(|pixel| pixel[3] > 0),
        "drag icon paints visible content"
    );
    let multi = render_drag_icon("📄", 3).unwrap();
    let mut multi_bytes = Vec::new();
    multi
        .with_data(|data| multi_bytes.extend_from_slice(data))
        .unwrap();
    assert_eq!((multi.width(), multi.height()), (42, 42));
    assert_ne!(single_bytes, multi_bytes, "count badge changes the icon");
}

#[test]
fn idle_advance_flicks_skips_layout_and_text_work() {
    let mut window = generated_large_window(3000);
    reset_text_layout_cache_stats();
    assert!(!window.advance_flicks(1_000));
    assert_eq!(window.render_cache.borrow().meta_builds, 0);
    assert_eq!(text_layout_cache_stats(), (0, 0));
}

#[test]
fn selected_and_hover_glow_frames_reuse_cached_layouts() {
    let mut window = generated_large_window(120);
    window.picked = window.rows[0..8]
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    window.selection = Some(0);
    window.hover_row = Some(10);
    let first = render_rgba(&window, 1.0);
    let bounds_builds = window.render_cache.borrow().icon_bounds_builds;
    reset_text_layout_cache_stats();
    let second = render_rgba(&window, 1.0);
    let (_, misses) = text_layout_cache_stats();
    assert_eq!(misses, 0, "glow frames must reuse cached text layouts");
    assert_eq!(
        window.render_cache.borrow().icon_bounds_builds,
        bounds_builds,
        "visible rows reuse cached icon ink bounds"
    );
    assert_eq!(first.3, second.3, "reused layouts paint identical pixels");
}
#[test]
fn footer_flash_and_pulsing_caret_use_shared_components() {
    let mut window = sample_window(false, 620.0, 390.0);
    window.now_ms = 100;
    window.footer_flash.set_flash("renamed", 100);
    assert_eq!(
        window.status_text(),
        format!("{}{STATUS_SEPARATOR}renamed", {
            match window.status_name_label() {
                Some(name) => {
                    format!("{name}{STATUS_SEPARATOR}{}", window.status_counts_text())
                }
                None => window.status_counts_text(),
            }
        })
    );
    assert!(
        window
            .footer_flash
            .tick(100 + tinshell_ui::FOOTER_FLASH_DURATION_MS)
    );
    assert!(!window.status_text().contains("renamed"));

    window.path = "/tmp/demo".into();
    window.path_bar.set_path("/tmp/demo");
    window.path_bar.begin_edit();
    window.path_bar.input_mut().set_cursor(4);
    window.caret_pulse.touch(0);
    window.now_ms = 0;
    let visible = render_rgba(&window, 1.0);
    window.now_ms = 1050;
    let half = render_rgba(&window, 1.0);
    assert_ne!(visible.3, half.3, "path caret fades at midpoint");
    window.now_ms = 1200;
    let hidden = render_rgba(&window, 1.0);
    assert_ne!(visible.3, hidden.3, "path caret uses shared pulse");
    window.now_ms = 1800;
    let back = render_rgba(&window, 1.0);
    assert_eq!(visible.3, back.3, "path caret returns on the blink cycle");
    assert_eq!(window.caret_pulse.opacity(1050), 0.5);
    assert_eq!(window.caret_pulse.next_deadline_ms(900), Some(916));
}
