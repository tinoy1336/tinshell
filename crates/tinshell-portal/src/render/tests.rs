#![allow(clippy::field_reassign_with_default)]
use super::*;
use crate::chooser::{ChooserMode, ChooserOptions};
use crate::config::PortalSettings;
use crate::pointer::{ChooserHit, PortalPointerState, handle_pointer, hit_test};
use crate::window::{ChooserWindow, Focus, Modal, PendingAccept};
use tinshell_app::{InputSource, PointerKind, WindowEvent, WindowId};
use tinshell_paths::Paths;
use tinshell_ui::HeadlessSurface;
use tinshell_ui::file_browser::{place_row_rect, places_content_height, places_max_scroll};
use tinshell_ui::path_navigator::breadcrumb_hit_boxes;
use tinshell_ui::preview_divider::{PANED_HANDLE_STRIP, PREVIEW_MIN_WIDTH};
use tinshell_ui::text::measure_canvas;

fn fixture(name: &str) -> (Paths, std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-portal-render-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(home.join("Documents")).unwrap();
    std::fs::write(home.join("alpha.txt"), b"hello").unwrap();
    std::fs::write(home.join("photo.png"), b"pngdata").unwrap();
    let paths = tinshell_test_support::paths_at(&dir);
    (paths, dir, home)
}

fn window_for(paths: &Paths, home: &std::path::Path) -> ChooserWindow {
    let mut options = crate::chooser::ChooserOptions::default();
    options.current_folder = Some(home.to_string_lossy().into_owned());
    options.title = "Pick".to_string();
    ChooserWindow::new(
        ChooserMode::OpenFile,
        options,
        PortalSettings::defaults(),
        paths,
    )
}

fn render_pixels(
    window: &ChooserWindow,
    hover: &ChooserHover,
    width: f64,
    height: f64,
) -> (usize, Vec<u8>) {
    let surface = HeadlessSurface::render(
        tinshell_ui::RenderTarget::new(width, height, 1.0),
        |canvas| draw_chooser(canvas, window, hover),
    )
    .unwrap();
    let stride = surface.stride() as usize;
    let height_px = surface.height() as usize;
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(&data[..stride * height_px]))
        .unwrap();
    (stride, bytes)
}

fn pixel(image: &(usize, Vec<u8>), x: usize, y: usize) -> (u8, u8, u8, u8) {
    let (stride, bytes) = image;
    let offset = y * stride + x * 4;
    (
        bytes[offset + 2],
        bytes[offset + 1],
        bytes[offset],
        bytes[offset + 3],
    )
}

#[test]
fn geometry_keeps_body_between_header_and_thin_status_footer() {
    let (paths, dir, home) = fixture("geometry");
    let window = window_for(&paths, &home);
    let layout = ChooserLayout::compute(&window);
    assert_eq!(layout.surface, Rect::new(0.0, 0.0, 630.0, 420.0));
    assert_eq!(layout.header.height, 45.0);
    assert_eq!(layout.body.y, 45.0);
    assert_eq!(layout.body.bottom() + 26.0, 420.0);
    assert_eq!(layout.status.height, 26.0);
    assert_eq!(layout.places.width, 150.0);
    assert!(layout.back_button.x < layout.forward_button.x);
    assert!(layout.forward_button.x < layout.up_button.x);
    assert!(layout.hidden_button.x < layout.preview_toggle.x);
    assert!(layout.preview_toggle.x < layout.reload_button.x);
    assert!(layout.cancel_button.right() < layout.accept_button.x);
    assert_eq!(layout.cancel_button.y, layout.status.y);
    assert_eq!(layout.accept_button.y, layout.status.y);
    assert!(layout.preview.is_none());
    assert_eq!(layout.columns.name_column.width, 315.0);
    assert_eq!(layout.columns.size_column.width, 64.0);
    assert_eq!(layout.columns.modified_column.width, 93.0);
    assert_eq!(layout.columns.size_header.width, 52.0);
    assert_eq!(layout.columns.modified_header.width, 81.0);
    let row = layout.row_rect(0, 0.0);
    assert_eq!(row.y, layout.listing.y + COLUMN_HEADER_HEIGHT);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn wider_columns_expand_and_header_clicks_toggle_the_sort_arrow() {
    let (paths, dir, home) = fixture("wide");
    let mut window = window_for(&paths, &home);
    window.settings.window.default_width = 900.0;
    let layout = ChooserLayout::compute(&window);
    assert_eq!(layout.columns.size_column.width, 64.0);
    assert_eq!(layout.columns.modified_column.width, 93.0);
    assert_eq!(
        layout.columns.name_column.width,
        900.0 - 8.0 - 150.0 - 64.0 - 93.0
    );
    assert_eq!(
        layout.columns.size_column.x,
        layout.listing.x + layout.columns.name_column.width
    );
    assert_eq!(
        layout.columns.modified_column.x,
        layout.columns.size_column.x + 64.0
    );
    let base = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
    let header = layout.columns.header_cell(SortKey::Modified);
    let mut pointer = crate::pointer::PortalPointerState::default();
    let click = |window: &mut ChooserWindow, pointer: &mut crate::pointer::PortalPointerState| {
        let event = tinshell_app::WindowEvent::Pointer {
            window: tinshell_app::WindowId(0),
            kind: tinshell_app::PointerKind::Press(0x110),
            source: tinshell_app::InputSource::Pointer,
            x: header.x + header.width / 2.0,
            y: header.y + header.height / 2.0,
            modifiers: Default::default(),
            serial: None,
        };
        crate::pointer::handle_pointer(window, pointer, &event);
    };
    click(&mut window, &mut pointer);
    assert_eq!(window.sort.key, SortKey::Modified);
    assert!(window.sort.ascending);
    let modified = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
    assert_ne!(base.1, modified.1, "sort arrow and order change the frame");
    click(&mut window, &mut pointer);
    assert!(!window.sort.ascending);
    let descending = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
    assert_ne!(modified.1, descending.1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preview_pane_takes_listing_space_across_modes_at_409() {
    let (paths, dir, home) = fixture("preview409");
    let png = tinshell_ui::HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(120.0, 80.0, 1.0),
        |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 120.0, 80.0),
                Paint::new(0.2, 0.5, 0.8, 1.0),
            );
        },
    )
    .unwrap();
    std::fs::write(home.join("photo.png"), png).unwrap();
    let folder = home.to_string_lossy().into_owned();
    let make = |mode: ChooserMode, options: crate::chooser::ChooserOptions| {
        let mut window = ChooserWindow::new(mode, options, PortalSettings::defaults(), &paths);
        window.preview_store.set_width(409);
        window.preview_settings = window.preview_store.settings();
        window.preview_session = tinshell_services::media_preview::PreviewSession { enabled: true };
        window
    };
    let base_options = || {
        let mut options = crate::chooser::ChooserOptions::default();
        options.current_folder = Some(folder.clone());
        options
    };
    let index_of = |window: &ChooserWindow, name: &str| {
        window
            .visible_entries()
            .iter()
            .position(|entry| entry.name == name)
            .unwrap()
    };

    let mut open = make(ChooserMode::OpenFile, base_options());
    let photo = index_of(&open, "photo.png");
    open.select_row(photo, false, false);
    assert!(matches!(
        open.preview.content,
        crate::preview::PreviewContent::Still {
            width: 120,
            height: 80,
            ..
        }
    ));
    assert!(!open.preview.openable);
    assert!(
        open.preview
            .details
            .iter()
            .any(|row| row.label == "dimensions" && row.value == "120 × 80")
    );
    assert!(
        open.preview
            .details
            .iter()
            .any(|row| row.label == "modified")
    );
    let layout = ChooserLayout::compute(&open);
    let pane = layout.preview.expect("preview pane visible");
    assert_eq!(pane, Rect::new(380.0, 46.0, 250.0, 348.0));
    assert_eq!(layout.listing.width, 220.0);
    assert_eq!(layout.listing.right(), pane.x - (PANED_HANDLE_STRIP + 1.0));
    assert_eq!(
        preview_detail_label_width(&preview_style(), 13.0, &open.preview.details),
        48.0
    );
    assert!(layout.listing.x + layout.listing.width <= pane.x);
    assert!(layout.columns.name_column.width > 0.0);
    assert!(preview_open_box(&open, pane).is_none());
    let image = render_pixels(&open, &ChooserHover::default(), 630.0, 420.0);
    let row = layout.row_rect(photo, 0.0);
    let pane_x = (pane.x + pane.width - 4.0) as usize;
    assert_eq!(
        pixel(&image, pane_x, (row.y + row.height / 2.0) as usize),
        pixel(&image, pane_x, (pane.y + 4.0) as usize),
        "selection fill stays inside the listing"
    );
    let plain = index_of(&open, "alpha.txt");
    open.select_row(plain, false, false);
    assert!(open.preview.openable);
    assert!(preview_open_box(&open, pane).is_some());
    let folder_index = index_of(&open, "Documents");
    open.select_row(folder_index, false, false);
    assert!(matches!(
        open.preview.content,
        crate::preview::PreviewContent::Placeholder {
            glyph: GLYPH_PREVIEW_FOLDER,
            note: "folder"
        }
    ));
    assert!(open.preview.openable);
    let other = render_pixels(&open, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(image.1, other.1);

    open.settings.window.default_width = 900.0;
    open.select_row(photo, false, false);
    let wide = ChooserLayout::compute(&open);
    let wide_pane = wide.preview.unwrap();
    assert_eq!(wide_pane.width, 417.0);
    assert_eq!(
        wide.listing.right(),
        wide_pane.x - (PANED_HANDLE_STRIP + 1.0)
    );
    let wide_image = render_pixels(&open, &ChooserHover::default(), 900.0, 420.0);
    assert_eq!(wide_image.1.len(), 900 * 420 * 4);

    let mut save_options = base_options();
    save_options.current_name = Some("photo.png".to_string());
    let mut save = make(ChooserMode::SaveFile, save_options);
    let photo_index = index_of(&save, "photo.png");
    save.select_row(photo_index, false, false);
    assert!(matches!(
        save.preview.content,
        crate::preview::PreviewContent::Still { .. }
    ));
    let save_layout = ChooserLayout::compute(&save);
    assert_eq!(
        save_layout.listing.right(),
        save_layout.preview.unwrap().x - (PANED_HANDLE_STRIP + 1.0)
    );
    let _ = render_pixels(&save, &ChooserHover::default(), 630.0, 420.0);

    let mut save_many_options = base_options();
    save_many_options.current_name = Some("photo.png".to_string());
    save_many_options.input_files = vec!["photo.png".to_string()];
    let mut save_many = make(ChooserMode::SaveFiles, save_many_options);
    let photo_index = index_of(&save_many, "photo.png");
    save_many.select_row(photo_index, false, false);
    assert!(matches!(
        save_many.preview.content,
        crate::preview::PreviewContent::Still { .. }
    ));
    let many_layout = ChooserLayout::compute(&save_many);
    assert_eq!(
        many_layout.listing.right(),
        many_layout.preview.unwrap().x - (PANED_HANDLE_STRIP + 1.0)
    );
    let _ = render_pixels(&save_many, &ChooserHover::default(), 630.0, 420.0);

    let mut multi_options = base_options();
    multi_options.multiple = true;
    let mut multi = make(ChooserMode::OpenFile, multi_options);
    let photo_index = index_of(&multi, "photo.png");
    multi.select_row(photo_index, true, false);
    assert!(matches!(
        multi.preview.content,
        crate::preview::PreviewContent::Still { .. }
    ));
    let multi_layout = ChooserLayout::compute(&multi);
    assert_eq!(
        multi_layout.listing.right(),
        multi_layout.preview.unwrap().x - (PANED_HANDLE_STRIP + 1.0)
    );
    let _ = render_pixels(&multi, &ChooserHover::default(), 630.0, 420.0);

    let mut dir_options = base_options();
    dir_options.directory = true;
    let mut dir_window = make(ChooserMode::OpenFile, dir_options);
    dir_window.select_row(0, false, false);
    assert!(matches!(
        dir_window.preview.content,
        crate::preview::PreviewContent::Empty
    ));
    let dir_layout = ChooserLayout::compute(&dir_window);
    assert_eq!(
        dir_layout.listing.right(),
        dir_layout.preview.unwrap().x - (PANED_HANDLE_STRIP + 1.0)
    );
    let _ = render_pixels(&dir_window, &ChooserHover::default(), 630.0, 420.0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn card_tokens_and_selection_land_on_expected_pixels() {
    let (paths, dir, home) = fixture("pixels");
    let mut window = window_for(&paths, &home);
    let layout = ChooserLayout::compute(&window);
    let image = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    // Body interior outside the places rows: card colour at 50% alpha.
    let (_, _, _, alpha) = pixel(&image, 2, 200);
    assert_eq!(alpha, 128, "card alpha 0.5 at scale 1");
    // Glyph-only accept action paints the selection-colour checkmark on
    // the thin footer strip with no rectangular fill.
    let accept = layout.accept_button;
    let (_, _, _, corner_alpha) =
        pixel(&image, (accept.x + 1.0) as usize, (accept.y + 1.0) as usize);
    assert_eq!(corner_alpha, 128, "accept action stays glyph-only");
    let mut accent_pixels = 0usize;
    for y in accept.y as usize..accept.bottom() as usize {
        for x in accept.x as usize..accept.right() as usize {
            let (r, g, b, _) = pixel(&image, x, y);
            if b > r.saturating_add(30) && b > g.saturating_add(10) {
                accent_pixels += 1;
            }
        }
    }
    assert!(accent_pixels > 0, "accept checkmark uses the accent ink");
    // Select a row and check the shared Files-style blue text glow paints
    // without a rectangular selection fill or accent edge.
    let index = window
        .visible_entries()
        .iter()
        .position(|entry| entry.name == "photo.png")
        .unwrap();
    window.select_row(index, false, false);
    let selected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    let row = layout.row_rect(index, 0.0);
    assert_eq!(row.x, layout.listing.x + 2.0);
    assert_eq!(row.right(), layout.listing.right() - 2.0);
    let (_, _, _, edge_alpha) = pixel(
        &selected,
        (row.x + 1.0) as usize,
        (row.y + row.height / 2.0) as usize,
    );
    assert_eq!(edge_alpha, 128, "no rectangular selection fill");
    let mut changed = 0usize;
    let mut blue = 0usize;
    for y in row.y as usize..row.bottom() as usize {
        for x in row.x as usize..row.right() as usize {
            if pixel(&image, x, y) != pixel(&selected, x, y) {
                changed += 1;
            }
            let (r, g, b, _) = pixel(&selected, x, y);
            if b > r.saturating_add(30) && b > g.saturating_add(10) {
                blue += 1;
            }
        }
    }
    assert!(changed > 0, "selected row paints blue text glow");
    assert!(blue > 0, "selected row uses Files selection blue ink");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn scrolled_listing_clips_rows_and_draws_scrollbar() {
    let (paths, dir, home) = fixture("scrolled");
    for index in 0..20 {
        std::fs::write(home.join(format!("scroll-{index:02}.txt")), b"row").unwrap();
    }
    let mut window = window_for(&paths, &home);
    let layout = ChooserLayout::compute(&window);
    let top = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    window.scroll_offset = 300.0;
    let scrolled = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    let header_x = (layout.listing.x + 40.0) as usize;
    let header_y = (layout.header.y + 15.0) as usize;
    assert_eq!(
        pixel(&scrolled, header_x, header_y),
        pixel(&top, header_x, header_y)
    );
    let status_x = (layout.listing.x + 10.0) as usize;
    let status_y = (layout.status.y + 6.0) as usize;
    assert_eq!(
        pixel(&scrolled, status_x, status_y),
        pixel(&top, status_x, status_y)
    );
    let scrollbar_x = (layout.listing.right() - 1.0) as usize;
    let mut max_alpha = 0;
    for y in (layout.listing.y + 28.0) as usize..layout.listing.bottom() as usize {
        max_alpha = max_alpha.max(pixel(&scrolled, scrollbar_x, y).3);
    }
    assert!(max_alpha > 150, "overlay scrollbar thumb is visible");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn chooser_states_render_deterministically() {
    let (paths, dir, home) = fixture("states");
    let mut window = window_for(&paths, &home);
    let first = HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
        |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
    )
    .unwrap();
    let second = HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
        |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
    )
    .unwrap();
    assert_eq!(first, second);
    assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));

    // Loading state renders blank listing area.
    window.begin_reload();
    let loading = HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
        |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
    )
    .unwrap();
    assert_ne!(first, loading);
    window.finish_reload();

    // Empty folder state.
    let empty_dir = home.join("empty");
    std::fs::create_dir_all(&empty_dir).unwrap();
    window.show_dir(&empty_dir.to_string_lossy());
    assert_eq!(window.visible_entries().len(), 0);
    let empty = HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
        |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
    )
    .unwrap();
    assert_ne!(empty, loading);

    // Error state.
    let missing = home.join("missing");
    window.show_dir(&missing.to_string_lossy());
    assert!(window.error.is_some());
    assert!(window.status_text().starts_with("error: "));
    let error = HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
        |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
    )
    .unwrap();
    assert_ne!(error, empty);

    // Path edit state.
    window.show_dir(&home.to_string_lossy());
    window.begin_path_edit();
    assert_eq!(window.focus, Focus::Path);
    let edit = HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
        |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
    )
    .unwrap();
    assert_ne!(edit, empty);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn path_edit_selects_text_and_fits_the_header_title_slot() {
    let (paths, dir, home) = fixture("path-edit");
    let mut window = window_for(&paths, &home);
    let layout = ChooserLayout::compute(&window);
    assert_eq!(layout.path_area, Rect::new(108.0, 6.0, 414.0, 34.0));
    assert!(layout.path_area.right() < layout.hidden_button.x);
    let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    window.begin_path_edit();
    assert_eq!(
        window.path_input.selection(),
        Some((0, window.path_input.char_count()))
    );
    let selected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    let mut path_changed = false;
    for y in (layout.path_area.y as usize)..(layout.path_area.bottom() as usize) {
        for x in (layout.path_area.x as usize)..(layout.path_area.right() as usize) {
            if pixel(&base, x, y) != pixel(&selected, x, y) {
                path_changed = true;
                break;
            }
        }
    }
    assert!(path_changed, "path editor replaces the breadcrumb strip");
    let (red, _, blue, _) = pixel(&selected, 125, 14);
    assert!(blue > red, "selected path text carries the selection fill");
    window.path_input.clear_selection();
    let unselected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(selected, unselected);
    assert_ne!(pixel(&selected, 125, 31), pixel(&unselected, 125, 31));
    window.focus = Focus::List;
    let unfocused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(unselected, unfocused, "unfocused path editor hides caret");
    window.focus = Focus::Path;
    assert_eq!(
        unselected,
        render_pixels(&window, &ChooserHover::default(), 630.0, 420.0)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_name_entry_paints_focused_caret_and_selection() {
    let (paths, dir, home) = fixture("save-name-caret");
    let mut options = crate::chooser::ChooserOptions::default();
    options.current_folder = Some(home.to_string_lossy().into_owned());
    options.current_name = Some("alpha.txt".to_string());
    let mut window = ChooserWindow::new(
        ChooserMode::SaveFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    window.focus = Focus::Name;
    window.name_input.set_cursor(3);
    window.name_input.clear_selection();
    let focused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    window.focus = Focus::List;
    let unfocused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(focused, unfocused, "focused save name paints caret");
    window.focus = Focus::Name;
    window.name_input.set_selection(0, 3);
    let selected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(focused, selected, "selection paints in save name");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn hover_filter_preview_and_modal_states_render() {
    let (paths, dir, home) = fixture("hover");
    let mut window = window_for(&paths, &home);
    let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    let hovered_row = render_pixels(
        &window,
        &ChooserHover {
            row: Some(0),
            ..ChooserHover::default()
        },
        630.0,
        420.0,
    );
    assert_ne!(
        pixel(&base, 200, 100),
        pixel(&hovered_row, 200, 100),
        "row hover changes the row fill"
    );
    let cancel_hover = render_pixels(
        &window,
        &ChooserHover {
            cancel: true,
            ..ChooserHover::default()
        },
        630.0,
        420.0,
    );
    let layout = ChooserLayout::compute(&window);
    let sample_x = (layout.cancel_button.x + 2.0) as usize;
    let sample_y = (layout.cancel_button.y + 2.0) as usize;
    assert_ne!(
        pixel(&base, sample_x, sample_y),
        pixel(&cancel_hover, sample_x, sample_y)
    );

    // Filter dropdown.
    let mut filter_options = crate::chooser::ChooserOptions::default();
    filter_options.current_folder = Some(home.to_string_lossy().into_owned());
    filter_options.filters = vec![
        crate::chooser::Filter {
            name: "All files".to_string(),
            rules: Vec::new(),
        },
        crate::chooser::Filter {
            name: "PNG".to_string(),
            rules: vec![crate::chooser::FilterRule {
                kind: crate::chooser::FilterRuleKind::Glob,
                pattern: "*.png".to_string(),
            }],
        },
    ];
    let mut filtered = ChooserWindow::new(
        ChooserMode::OpenFile,
        filter_options,
        PortalSettings::defaults(),
        &paths,
    );
    let layout = ChooserLayout::compute(&filtered);
    assert!(layout.name_entry.is_none());
    assert!(layout.preview.is_none());
    assert_eq!(filtered.visible_entries().len(), 3);
    filtered.set_filter(1);
    assert_eq!(filtered.visible_entries().len(), 2);
    let _ = render_pixels(&filtered, &ChooserHover::default(), 630.0, 420.0);

    // Preview pane displaces the listing.
    window.toggle_preview();
    let layout = ChooserLayout::compute(&window);
    let pane = layout.preview.unwrap();
    assert_eq!(pane.width, 250.0);
    assert!(layout.listing.width < 630.0 - 150.0);
    let _ = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);

    // Save dialog name entry and overwrite modal.
    std::fs::write(home.join("exists.txt"), b"old").unwrap();
    let mut save_options = crate::chooser::ChooserOptions::default();
    save_options.current_folder = Some(home.to_string_lossy().into_owned());
    save_options.current_name = Some("exists.txt".to_string());
    let mut save = ChooserWindow::new(
        ChooserMode::SaveFile,
        save_options,
        PortalSettings::defaults(),
        &paths,
    );
    let layout = ChooserLayout::compute(&save);
    assert!(layout.name_entry.is_some());
    assert!(save.try_accept());
    assert!(save.modal.is_some());
    save.advance_flicks(140);
    let modal = render_pixels(&save, &ChooserHover::default(), 630.0, 420.0);
    let (_, _, _, corner_alpha) = pixel(&modal, 10, 10);
    assert_eq!(corner_alpha, 128, "no dark modal scrim; shared popup only");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn places_rail_clips_rows_and_scrolls_with_pointer_wheel() {
    let (paths, dir, home) = fixture("places-overflow");
    for name in [
        "Desktop",
        "Downloads",
        "Music",
        "Pictures",
        "Videos",
        "Public",
        "Templates",
    ] {
        std::fs::create_dir_all(home.join(name)).unwrap();
    }
    for index in 0..20 {
        std::fs::write(home.join(format!("entry-{index:02}.txt")), b"row").unwrap();
    }
    let bookmarks = paths.config_home.join("gtk-3.0/bookmarks");
    std::fs::create_dir_all(bookmarks.parent().unwrap()).unwrap();
    let mut bookmark_body = String::new();
    for index in 0..8 {
        let dir = home.join(format!("Bookmark{index}"));
        std::fs::create_dir_all(&dir).unwrap();
        bookmark_body.push_str(&format!(
            "file://{} Bookmark{index}\n",
            dir.to_string_lossy()
        ));
    }
    std::fs::write(&bookmarks, bookmark_body).unwrap();
    let mut window = window_for(&paths, &home);
    window.settings.window.default_height = 360.0;
    assert!(
        window.places.len() >= 12,
        "fixture exposes a long places rail"
    );
    let layout = ChooserLayout::compute(&window);
    let max_scroll = places_max_scroll(window.places.len(), layout.places.height);
    assert!(max_scroll > 0.0);
    let top = render_pixels(&window, &ChooserHover::default(), 630.0, 360.0);
    let saved_places = std::mem::take(&mut window.places);
    let blank = render_pixels(&window, &ChooserHover::default(), 630.0, 360.0);
    window.places = saved_places;
    assert_eq!(
        pixel(&top, 50, (layout.status.y + 8.0) as usize),
        pixel(&blank, 50, (layout.status.y + 8.0) as usize),
        "rail rows never paint over the status line"
    );
    assert!(
        !matches!(
            hit_test(&window, false, 50.0, layout.status.y + 12.0),
            ChooserHit::Place(_)
        ),
        "off-rail rows are not hit targets"
    );

    let mut pointer = PortalPointerState::default();
    let step = max_scroll.min(10.0);
    let event = WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Axis { dx: 0.0, dy: step },
        source: InputSource::Pointer,
        x: 40.0,
        y: layout.places.y + 40.0,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(&mut window, &mut pointer, &event));
    assert_eq!(window.places_scroll, step);
    let event = WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Axis {
            dx: 0.0,
            dy: max_scroll * 2.0,
        },
        source: InputSource::Pointer,
        x: 40.0,
        y: layout.places.y + 40.0,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(&mut window, &mut pointer, &event));
    assert_eq!(window.places_scroll, max_scroll);
    let event = WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Axis { dx: 0.0, dy: 10.0 },
        source: InputSource::Pointer,
        x: layout.listing.x + 20.0,
        y: layout.listing.y + 40.0,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(&mut window, &mut pointer, &event));
    assert_eq!(window.scroll_offset, 10.0);
    let scrolled = render_pixels(&window, &ChooserHover::default(), 630.0, 360.0);
    assert_ne!(top.1, scrolled.1);
    let last = window.places.len() - 1;
    let row = place_row_rect(layout.places, last, window.places_scroll);
    assert!(row.y >= layout.places.y && row.bottom() <= layout.places.bottom());
    assert_eq!(
        hit_test(&window, false, row.x + 20.0, row.y + 15.0),
        ChooserHit::Place(last)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn modal_wraps_long_message_and_detail_with_natural_buttons() {
    let (paths, dir, home) = fixture("modal-wrap");
    let mut window = window_for(&paths, &home);
    let layout = ChooserLayout::compute(&window);
    let long_name = format!("{}.txt", "very-long-file-name-".repeat(8));
    let confirm = Modal::ConfirmOverwrite {
        target: format!("/tmp/{long_name}"),
        detail: "do you want to replace it".to_string(),
        pending: PendingAccept::Save,
    };
    let long_detail = Modal::ConfirmOverwrite {
        target: format!("/tmp/{long_name}"),
        detail: "3 of the 4 files already exist because another application wrote them in this folder. Replace them?".to_string(),
        pending: PendingAccept::SaveMany,
    };
    let confirm_geo = modal_geometry(&layout, &confirm);
    let long_geo = modal_geometry(&layout, &long_detail);
    assert!(confirm_geo.secondary.is_some(), "house glyph cancel action");
    let detail = confirm_geo
        .detail
        .expect("overwrite detail line is laid out");
    assert!(detail.y > confirm_geo.message.bottom());
    assert_eq!(
        (confirm_geo.primary.width, confirm_geo.primary.height),
        (24.0, 24.0),
        "shared glyph action boxes keep the house size"
    );
    assert!(
        long_geo.detail.unwrap().height > detail.height,
        "long detail wraps onto extra lines"
    );
    assert!(long_geo.panel.height > confirm_geo.panel.height);
    assert!(long_geo.panel.x >= layout.surface.x);
    assert!(long_geo.panel.right() <= layout.surface.right());
    assert_eq!(
        modal_button_boxes(&layout, &confirm),
        (confirm_geo.primary, confirm_geo.secondary)
    );

    window.modal = Some(confirm.clone());
    let short = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    window.modal = Some(long_detail);
    let wrapped = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(short.1, wrapped.1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deep_breadcrumbs_clip_to_path_slot_and_scroll_to_tail() {
    let (paths, dir, home) = fixture("deep-path");
    let deep = home.join("alpha/bravo/charlie/delta/echo/foxtrot/golf");
    std::fs::create_dir_all(&deep).unwrap();
    let deep_text = deep.to_string_lossy().into_owned();
    let mut options = ChooserOptions::default();
    options.current_folder = Some(deep_text.clone());
    let mut window = ChooserWindow::new(
        ChooserMode::OpenFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    window.display_path = None;
    let layout = ChooserLayout::compute(&window);
    let boxes = breadcrumb_hit_boxes(&layout.path_nav);
    assert!(!boxes.is_empty());
    for (rect, _) in &boxes {
        assert!(rect.x >= layout.path_area.x - 0.01);
        assert!(rect.right() <= layout.path_area.right() + 0.01);
    }
    let (last, last_index) = boxes.last().unwrap();
    assert_eq!(
        layout.path_nav.segments[*last_index].target.as_ref(),
        deep_text.as_str()
    );
    assert!((last.right() - layout.path_area.right()).abs() < 0.01);
    let deep_px = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);

    window.show_dir(&home.to_string_lossy());
    let short_px = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(deep_px.1, short_px.1);
    for button in [layout.hidden_button, layout.reload_button] {
        for y in (button.y as usize)..(button.bottom() as usize) {
            for x in (button.x as usize)..(button.right() as usize) {
                assert_eq!(
                    pixel(&deep_px, x, y),
                    pixel(&short_px, x, y),
                    "breadcrumbs never paint over header buttons at ({x}, {y})"
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn status_text_uses_the_full_surface_width() {
    let (paths, dir, home) = fixture("status-wide");
    let long_name = format!("{}.txt", "status-wide-selection-".repeat(9));
    std::fs::write(home.join(&long_name), b"x").unwrap();
    let mut options = ChooserOptions::default();
    options.current_folder = Some(home.to_string_lossy().into_owned());
    let mut settings = PortalSettings::defaults();
    settings.window.default_width = 900.0;
    let mut window = ChooserWindow::new(ChooserMode::OpenFile, options, settings, &paths);
    let index = window
        .visible_entries()
        .iter()
        .position(|entry| entry.name == long_name)
        .unwrap();
    window.select_row(index, false, false);
    let selected = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
    window.cursor = None;
    window.picked.clear();
    let cleared = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
    let layout = ChooserLayout::compute(&window);
    let mut extends_past_610 = false;
    for y in (layout.status.y as usize)..(layout.status.bottom() as usize) {
        for x in 625..890 {
            if pixel(&selected, x, y) != pixel(&cleared, x, y) {
                extends_past_610 = true;
                break;
            }
        }
        if extends_past_610 {
            break;
        }
    }
    assert!(extends_past_610, "status text is not clipped at 610 px");
    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn chooser_text_width_measurements_reuse_cached_entries() {
    TEXT_WIDTH_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.buckets.clear();
        cache.count = 0;
    });
    let mut plain = UiStyle::builtin();
    plain.font_family = FONT_FAMILY.to_string();
    let style = style_text(
        &plain,
        DEFAULT_FONT_SIZE,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Bold,
    );
    let first = measure_text_width("Open", &style);
    assert_eq!(text_width_cache_len(), 1);
    let second = measure_text_width("Open", &style);
    assert_eq!(first, second);
    assert_eq!(text_width_cache_len(), 1);
    let other = measure_text_width("Cancel", &style);
    assert!(other > 0.0);
    assert_eq!(text_width_cache_len(), 2);
}

#[test]
fn live_96dpi_places_chrome_and_save_entry_metrics() {
    assert_eq!(DEFAULT_FONT_SIZE, LIVE_INHERITED_FONT_SIZE);
    assert_eq!(HEADER_FONT_SIZE, LIVE_INHERITED_FONT_SIZE * 0.9);
    let (paths, dir, home) = fixture("live-chrome");
    for name in [
        "Desktop",
        "Documents",
        "Downloads",
        "Music",
        "Pictures",
        "Videos",
        "Public",
        "Templates",
    ] {
        std::fs::create_dir_all(home.join(name)).unwrap();
    }
    let bookmark_dir = home.join("BookmarkDir");
    std::fs::create_dir_all(&bookmark_dir).unwrap();
    let bookmarks = paths.config_home.join("gtk-3.0/bookmarks");
    std::fs::create_dir_all(bookmarks.parent().unwrap()).unwrap();
    std::fs::write(
        &bookmarks,
        format!("file://{} Bookmark\n", bookmark_dir.to_string_lossy()),
    )
    .unwrap();
    let open = window_for(&paths, &home);
    assert_eq!(open.places.len(), 10);
    let layout = ChooserLayout::compute(&open);
    assert_eq!(layout.body.y, 45.0);
    assert_eq!(layout.body.height, 349.0);
    assert_eq!(layout.status.height, 26.0);
    assert_eq!(layout.places.height, 348.0);
    assert_eq!(places_content_height(10), 280.0);
    assert_eq!(places_max_scroll(10, layout.places.height), 0.0);
    let last_place = place_row_rect(layout.places, 9, 0.0);
    assert!(last_place.bottom() <= layout.places.bottom());
    assert_eq!(PLACE_ROW_STRIDE, 28.0);
    assert_eq!(PLACE_ROW_HEIGHT, 26.0);
    assert_eq!(layout.columns.header.height, COLUMN_HEADER_HEIGHT);
    assert_eq!(
        layout.row_rect(0, 0.0).y,
        layout.listing.y + COLUMN_HEADER_HEIGHT
    );
    assert_eq!(
        (layout.accept_button.width, layout.accept_button.height),
        (28.0, 26.0)
    );
    assert_eq!(
        (layout.cancel_button.width, layout.cancel_button.height),
        (28.0, 26.0)
    );
    assert_eq!(layout.preview_toggle.x, 558.0);
    assert_eq!(
        (layout.preview_toggle.width, layout.preview_toggle.height),
        (32.0, 34.0)
    );
    assert_eq!(layout.accept_button.x, 598.0);
    assert_eq!(layout.cancel_button.x, 568.0);

    let mut save_options = crate::chooser::ChooserOptions::default();
    save_options.current_folder = Some(home.to_string_lossy().into_owned());
    save_options.input_files = vec!["fixture-output.txt".into()];
    let save_files = ChooserWindow::new(
        ChooserMode::SaveFiles,
        save_options,
        PortalSettings::defaults(),
        &paths,
    );
    let save_layout = ChooserLayout::compute(&save_files);
    let entry = save_layout.name_entry.unwrap();
    assert_eq!(entry, Rect::new(224.0, 395.0, 336.0, 24.0));
    assert_eq!(save_layout.preview_toggle.x, 558.0);
    assert_eq!(save_layout.cancel_button.x, 568.0);

    let mut name_options = crate::chooser::ChooserOptions::default();
    name_options.current_folder = Some(home.to_string_lossy().into_owned());
    name_options.current_name = Some("new-output-document.txt".into());
    let mut named = ChooserWindow::new(
        ChooserMode::SaveFile,
        name_options,
        PortalSettings::defaults(),
        &paths,
    );
    let name_layout = ChooserLayout::compute(&named);
    let entry = name_layout.name_entry.unwrap();
    assert_eq!(entry, Rect::new(224.0, 395.0, 336.0, 24.0));
    assert_eq!(named.name_input.selection(), Some((0, 23)));
    let selected = render_pixels(&named, &ChooserHover::default(), 630.0, 420.0);
    let mut selected_max = 0u8;
    for x in 400..550 {
        for y in 398..414 {
            selected_max = selected_max.max(pixel(&selected, x, y).0);
        }
    }
    assert!(
        selected_max <= 205,
        "selection tints the selected save name like Gtk ({selected_max})"
    );
    named.name_input.clear_selection();
    let plain = render_pixels(&named, &ChooserHover::default(), 630.0, 420.0);
    let mut plain_max = 0u8;
    for x in 400..550 {
        for y in 398..414 {
            plain_max = plain_max.max(pixel(&plain, x, y).0);
        }
    }
    assert!(plain_max >= 225);
    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn thin_footer_replaces_bottom_action_bar_and_places_glyph_actions_at_right() {
    let (paths, _dir, home) = fixture("thin-footer");
    let window = window_for(&paths, &home);
    let layout = ChooserLayout::compute(&window);
    assert_eq!(layout.header.height, 45.0);
    assert_eq!(layout.status.height, 26.0);
    assert_eq!(layout.status.bottom(), 420.0);
    assert_eq!(layout.cancel_button.y, layout.status.y);
    assert_eq!(layout.accept_button.y, layout.status.y);
    assert_eq!(layout.accept_button.right(), 630.0 - 4.0);
    assert_eq!(layout.cancel_button.right(), layout.accept_button.x - 2.0);
    assert!(layout.preview_toggle.y < layout.header.bottom());
    assert!(layout.preview_toggle.x > layout.hidden_button.x);
    assert!(layout.preview_toggle.right() < layout.reload_button.x);
    let image = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    let accept = layout.accept_button;
    let (_, _, _, alpha) = pixel(&image, (accept.x + 1.0) as usize, (accept.y + 1.0) as usize);
    assert_eq!(alpha, 128, "footer actions are glyph-only with no fill");
    let mut accent = 0usize;
    for y in accept.y as usize..accept.bottom() as usize {
        for x in accept.x as usize..accept.right() as usize {
            let (r, g, b, _) = pixel(&image, x, y);
            if b > r.saturating_add(30) && b > g.saturating_add(10) {
                accent += 1;
            }
        }
    }
    assert!(accent > 0, "accept checkmark uses accent ink");
    let hovered = render_pixels(
        &window,
        &ChooserHover {
            accept: true,
            cancel: true,
            preview: true,
            ..ChooserHover::default()
        },
        630.0,
        420.0,
    );
    assert_ne!(image.1, hovered.1);
}

#[test]
fn portal_navigator_scrolls_clicks_edits_and_glows_like_files() {
    let (paths, dir, home) = fixture("nav-shared");
    let deep = home.join("alpha/bravo/charlie/delta/echo/foxtrot/golf");
    std::fs::create_dir_all(&deep).unwrap();
    let mut options = ChooserOptions::default();
    options.current_folder = Some(deep.to_string_lossy().into_owned());
    let mut window = ChooserWindow::new(
        ChooserMode::OpenFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    let layout = ChooserLayout::compute(&window);
    assert!(layout.path_nav.path_scroll.max_offset > 0.0);
    assert_eq!(
        layout.path_nav.path_scroll.offset,
        layout.path_nav.path_scroll.max_offset
    );
    assert!(layout.path_nav.path_scroll.left_indicator.is_some());
    let last = layout.path_nav.segments.last().unwrap();
    assert!((last.rect.right() - layout.path_area.right()).abs() < 0.01);
    let boxes = breadcrumb_hit_boxes(&layout.path_nav);
    assert!(!boxes.is_empty());
    let (rect, index) = boxes
        .iter()
        .find(|(_, index)| !layout.path_nav.segments[*index].target.is_empty())
        .copied()
        .unwrap();
    let target = layout.path_nav.segments[index].target.to_string();
    let mut pointer = PortalPointerState::default();
    let motion = WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Motion,
        source: InputSource::Pointer,
        x: rect.x + 4.0,
        y: rect.y + rect.height / 2.0,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(&mut window, &mut pointer, &motion));
    assert!(window.hover_segment.is_some());
    let hovered = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    window.hover_segment = None;
    let plain = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(hovered.1, plain.1, "hovered breadcrumb paints glow");
    let press = WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Press(0x110),
        source: InputSource::Pointer,
        x: rect.x + 4.0,
        y: rect.y + rect.height / 2.0,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(&mut window, &mut pointer, &press));
    assert_eq!(window.path, target);
    window.navigate("/", true);
    let layout = ChooserLayout::compute(&window);
    let tail = tinshell_ui::path_navigator::breadcrumb_tail_rect(&layout.path_nav)
        .expect("short path leaves tail space");
    let tail_press = WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Press(0x110),
        source: InputSource::Pointer,
        x: tail.x + 4.0,
        y: tail.y + tail.height / 2.0,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(&mut window, &mut pointer, &tail_press));
    assert!(window.path_editing, "tail click opens the path editor");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn places_rail_active_entry_is_blue_and_hover_glows_without_fill() {
    let (paths, dir, home) = fixture("places-glow");
    std::fs::create_dir_all(home.join("Downloads")).unwrap();
    let mut window = window_for(&paths, &home);
    let documents = home.join("Documents");
    window.show_dir(&documents.to_string_lossy());
    let layout = ChooserLayout::compute(&window);
    let active_index = window
        .places
        .iter()
        .position(|place| place.path == documents.to_string_lossy())
        .expect("documents place");
    let hover_index = window
        .places
        .iter()
        .position(|place| place.label == "downloads")
        .expect("downloads place");
    let active_row = place_row_rect(layout.places, active_index, 0.0);
    let hover_row = place_row_rect(layout.places, hover_index, 0.0);
    let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    let hovered = render_pixels(
        &window,
        &ChooserHover {
            place: Some(hover_index),
            ..ChooserHover::default()
        },
        630.0,
        420.0,
    );
    let mut active_blue = 0usize;
    for y in active_row.y as usize..active_row.bottom() as usize {
        for x in active_row.x as usize..active_row.right() as usize {
            let (r, g, b, _) = pixel(&base, x, y);
            if b > r.saturating_add(30) && b > g.saturating_add(10) {
                active_blue += 1;
            }
        }
    }
    assert!(
        active_blue > 0,
        "current place uses selection blue ink/glow"
    );
    let (_, _, _, base_corner) = pixel(
        &base,
        (active_row.x + 2.0) as usize,
        (active_row.y + 2.0) as usize,
    );
    assert!(
        (128..=130).contains(&base_corner),
        "active place paints no rectangular fill: {base_corner}"
    );
    let (_, _, _, hover_corner) = pixel(
        &hovered,
        (hover_row.x + 2.0) as usize,
        (hover_row.y + 2.0) as usize,
    );
    let (_, _, _, plain_hover_corner) = pixel(
        &base,
        (hover_row.x + 2.0) as usize,
        (hover_row.y + 2.0) as usize,
    );
    assert_eq!(hover_corner, plain_hover_corner, "hover paints no fill");
    let mut changed = 0usize;
    for y in hover_row.y as usize..hover_row.bottom() as usize {
        for x in hover_row.x as usize..hover_row.right() as usize {
            if pixel(&base, x, y) != pixel(&hovered, x, y) {
                changed += 1;
            }
        }
    }
    assert!(changed > 0, "hovered place paints white glow");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tooltips_render_lowercase_from_shared_delay_state() {
    let (paths, dir, home) = fixture("tooltips");
    let mut window = window_for(&paths, &home);
    let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    window.tooltip_state.hover(Some(TOOLTIP_BACK), 0);
    assert_eq!(window.tooltip_state.visible(), None);
    window.tooltip_state.tick(350);
    assert_eq!(window.tooltip_state.visible(), Some(TOOLTIP_BACK));
    let control_tip = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(base.1, control_tip.1);
    window.tooltip_state.clear();
    window.tooltip_state.hover(Some(tooltip_place_id(0)), 0);
    window.tooltip_state.tick(350);
    let place_tip = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(base.1, place_tip.1);
    window.tooltip_state.clear();
    window.tooltip_state.hover(Some(TOOLTIP_ACCEPT), 0);
    window.tooltip_state.tick(350);
    let accept_tip = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(base.1, accept_tip.1);
    assert_eq!(
        tinshell_ui::tooltip::tooltip_label(&window.accept_text()),
        window.accept_text().to_lowercase()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn shared_divider_width_folds_and_reopens_while_held() {
    let (paths, dir, home) = fixture("divider-fold");
    let mut window = window_for(&paths, &home);
    window.preview_session.enabled = true;
    let layout = ChooserLayout::compute(&window);
    let pane = layout.preview.expect("preview pane");
    let divider_x = pane.x - 2.0;
    let y = pane.y + pane.height / 2.0;
    let start_width = window.preview_width().min(preview_max_width(&window));
    let mut pointer = PortalPointerState::default();
    let event = |kind| WindowEvent::Pointer {
        window: WindowId(0),
        kind,
        source: InputSource::Pointer,
        x: divider_x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Press(0x110))
    ));
    let fold_x = divider_x + start_width - 40.0;
    let fold = WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Motion,
        source: InputSource::Pointer,
        x: fold_x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(&mut window, &mut pointer, &fold));
    assert!(
        !window.preview_session.enabled,
        "dragging back folds pane shut"
    );
    let reopen_x = divider_x + start_width - (PREVIEW_MIN_WIDTH + 40.0);
    let reopen = WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Motion,
        source: InputSource::Pointer,
        x: reopen_x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(handle_pointer(&mut window, &mut pointer, &reopen));
    assert!(
        window.preview_session.enabled,
        "dragging back across the threshold reopens the pane"
    );
    let _ = std::fs::remove_dir_all(dir);
}
fn popup_arrow_index(window: &ChooserWindow, target: &str) -> (usize, Rect) {
    let layout = ChooserLayout::compute(window);
    layout
        .path_nav
        .segments
        .iter()
        .enumerate()
        .find_map(|(index, segment)| {
            (segment.target.is_empty()
                && layout
                    .path_nav
                    .segments
                    .get(index + 1)
                    .is_some_and(|next| next.target.as_ref() == target))
            .then_some((index, segment.rect))
        })
        .expect("separator arrow before target")
}

fn pointer_press(x: f64, y: f64) -> WindowEvent {
    WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Press(0x110),
        source: InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    }
}

fn pointer_motion(x: f64, y: f64) -> WindowEvent {
    WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Motion,
        source: InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    }
}

fn popup_fixture(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("ts-pp-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    for sibling in ["alpha", "beta", "zeta"] {
        std::fs::create_dir_all(root.join(sibling)).unwrap();
    }
    (root, work)
}

#[test]
fn portal_breadcrumb_separator_hover_glows_white_without_rectangular_fill() {
    let (paths, dir, _home) = fixture("separator-hover");
    let (root, work) = popup_fixture("separator-hover");
    let work_text = work.to_string_lossy().into_owned();
    let mut options = ChooserOptions::default();
    options.current_folder = Some(work_text.clone());
    let mut window = ChooserWindow::new(
        ChooserMode::OpenFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    window.settings.window.default_width = 1200.0;
    let (arrow_index, arrow_rect) = popup_arrow_index(&window, &work_text);
    let layout = ChooserLayout::compute(&window);
    let center_x = arrow_rect.x + arrow_rect.width / 2.0;
    let center_y = arrow_rect.y + arrow_rect.height / 2.0;
    assert_eq!(
        hit_test(&window, false, center_x, center_y),
        ChooserHit::CrumbArrow(arrow_index)
    );
    let base = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
    let mut pointer = PortalPointerState::default();
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &pointer_motion(center_x, center_y)
    ));
    assert_eq!(window.hover_segment, Some(arrow_index));
    let hovered = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
    let area = layout.path_area;
    let mut sums = (0i64, 0i64, 0i64);
    for y in area.y as usize..area.bottom() as usize {
        for x in area.x as usize..area.right() as usize {
            let before = pixel(&base, x, y);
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
    assert!(max - min <= max / 4, "separator glow is neutral white");
    let corner = ((arrow_rect.x + 1.0) as usize, (arrow_rect.y + 1.0) as usize);
    assert_eq!(
        pixel(&hovered, corner.0, corner.1),
        pixel(&base, corner.0, corner.1),
        "separator hover paints no rectangular fill"
    );
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &pointer_motion(2.0, 400.0)
    ));
    assert_eq!(window.hover_segment, None);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn portal_breadcrumb_arrow_opens_sibling_popup_glows_and_selects() {
    let (paths, dir, _home) = fixture("popup-select");
    let (root, work) = popup_fixture("select");
    let work_text = work.to_string_lossy().into_owned();
    let mut options = ChooserOptions::default();
    options.current_folder = Some(work_text.clone());
    let mut window = ChooserWindow::new(
        ChooserMode::OpenFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    window.settings.window.default_width = 1200.0;
    let base = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
    let (arrow_index, arrow_rect) = popup_arrow_index(&window, &work_text);
    let mut pointer = PortalPointerState::default();
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &pointer_press(arrow_rect.x + 4.0, arrow_rect.y + arrow_rect.height / 2.0)
    ));
    let menu = window.breadcrumb_popup.as_ref().expect("popup opened");
    assert_eq!(menu.arrow_index, arrow_index);
    assert_eq!(menu.parent, root.to_string_lossy());
    let labels: Vec<&str> = menu
        .entries
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    assert_eq!(labels, vec!["alpha", "beta", "work", "zeta"]);
    assert!(
        menu.entries
            .iter()
            .any(|entry| entry.label == "work" && entry.current)
    );
    assert!(window.breadcrumb_fade.is_some());
    window.advance_flicks(140);
    let full = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
    assert_ne!(base.1, full.1, "open popup paints over the chooser");

    let layout = ChooserLayout::compute(&window);
    let popup = layout.breadcrumb_popup.as_ref().expect("popup layout");
    let alpha_row = popup
        .rows
        .iter()
        .find(|row| window.breadcrumb_popup.as_ref().unwrap().entries[row.index].label == "alpha")
        .copied()
        .expect("alpha row visible");
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &pointer_motion(alpha_row.rect.x + 4.0, alpha_row.rect.y + 8.0)
    ));
    assert_eq!(window.hover_breadcrumb_row, Some(alpha_row.index));
    let hovered = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
    assert_ne!(full.1, hovered.1, "hover glow repaints the row");

    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &pointer_press(alpha_row.rect.x + 4.0, alpha_row.rect.y + 8.0)
    ));
    assert!(window.breadcrumb_popup.is_none());
    assert_eq!(window.path, root.join("alpha").to_string_lossy());
    assert!(window.closing_breadcrumb_popup.is_some());
    window.advance_flicks(280);
    assert!(window.closing_breadcrumb_popup.is_none());
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn portal_breadcrumb_popup_closes_on_escape_outside_and_navigation() {
    let (paths, dir, _home) = fixture("popup-close");
    let (root, work) = popup_fixture("close");
    let work_text = work.to_string_lossy().into_owned();
    let mut options = ChooserOptions::default();
    options.current_folder = Some(work_text.clone());
    let mut window = ChooserWindow::new(
        ChooserMode::OpenFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    window.settings.window.default_width = 1200.0;
    let (_arrow_index, arrow_rect) = popup_arrow_index(&window, &work_text);
    let mut pointer = PortalPointerState::default();
    let open = |window: &mut ChooserWindow, pointer: &mut PortalPointerState| {
        assert!(handle_pointer(
            window,
            pointer,
            &pointer_press(arrow_rect.x + 4.0, arrow_rect.y + arrow_rect.height / 2.0)
        ));
        assert!(window.breadcrumb_popup.is_some());
        window.advance_flicks(140);
    };

    open(&mut window, &mut pointer);
    assert!(matches!(
        window.handle_key(tinshell_ui::Key::Escape, tinshell_ui::Modifiers::default()),
        crate::window::KeyOutcome::Handled
    ));
    assert!(window.breadcrumb_popup.is_none());
    assert!(window.closing_breadcrumb_popup.is_some());

    window.advance_flicks(140);
    open(&mut window, &mut pointer);
    let layout = ChooserLayout::compute(&window);
    let outside_x = layout.listing.x + 20.0;
    let outside_y = layout.listing.y + 80.0;
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &pointer_press(outside_x, outside_y)
    ));
    assert!(window.breadcrumb_popup.is_none());

    open(&mut window, &mut pointer);
    window.navigate(&root.to_string_lossy(), true);
    assert!(window.breadcrumb_popup.is_none());

    window.navigate(&work_text, true);
    let (_arrow_index2, arrow_rect2) = popup_arrow_index(&window, &work_text);
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &pointer_press(
            arrow_rect2.x + 4.0,
            arrow_rect2.y + arrow_rect2.height / 2.0
        )
    ));
    window.advance_flicks(140);
    assert!(window.breadcrumb_popup.is_some());
    assert_eq!(
        window.handle_key(tinshell_ui::Key::Down, tinshell_ui::Modifiers::default()),
        crate::window::KeyOutcome::Handled
    );
    let hovered = window.hover_breadcrumb_row.expect("Down hovers a row");
    let target = window
        .breadcrumb_popup
        .as_ref()
        .unwrap()
        .entries
        .get(hovered)
        .map(|entry| entry.path.clone())
        .unwrap();
    assert_eq!(
        window.handle_key(tinshell_ui::Key::Enter, tinshell_ui::Modifiers::default()),
        crate::window::KeyOutcome::Handled
    );
    assert!(window.breadcrumb_popup.is_none());
    assert_eq!(window.path, target);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn portal_breadcrumb_popup_wheel_routes_to_shared_vertical_and_horizontal_scroll() {
    let (paths, dir, _home) = fixture("popup-wheel");
    let (root, work) = popup_fixture("wheel");
    for index in 0..20 {
        std::fs::create_dir_all(root.join(format!("dir-{index:02}"))).unwrap();
    }
    std::fs::create_dir_all(root.join(
        "a-very-long-sibling-directory-name-that-overflows-the-breadcrumb-popup-width-0123456789abcdefghijklmnopqrstuvwxyz",
    ))
    .unwrap();
    let work_text = work.to_string_lossy().into_owned();
    let mut options = ChooserOptions::default();
    options.current_folder = Some(work_text.clone());
    let mut window = ChooserWindow::new(
        ChooserMode::OpenFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    window.settings.window.default_width = 1200.0;
    let (_, arrow_rect) = popup_arrow_index(&window, &work_text);
    let mut pointer = PortalPointerState::default();
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &pointer_press(arrow_rect.x + 4.0, arrow_rect.y + arrow_rect.height / 2.0)
    ));
    window.advance_flicks(140);
    let layout = ChooserLayout::compute(&window);
    let popup = layout.breadcrumb_popup.as_ref().unwrap();
    assert!(popup.max_scroll > 0.0);
    assert!(popup.max_horizontal_scroll > 0.0);
    let x = popup.rect.x + 20.0;
    let y = popup.rect.y + 20.0;
    let axis = |dx: f64, dy: f64| WindowEvent::Pointer {
        window: WindowId(0),
        kind: PointerKind::Axis { dx, dy },
        source: InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    let initial_scroll = window.breadcrumb_popup.as_ref().unwrap().scroll_offset;
    assert!(initial_scroll > 0.0, "current row revealed on open");
    assert!(handle_pointer(&mut window, &mut pointer, &axis(10.0, 0.0)));
    let menu = window.breadcrumb_popup.as_ref().unwrap();
    assert!(menu.horizontal_scroll_offset > 0.0);
    assert_eq!(menu.scroll_offset, initial_scroll);
    assert!(handle_pointer(&mut window, &mut pointer, &axis(0.0, -20.0)));
    assert!(window.breadcrumb_popup.as_ref().unwrap().scroll_offset < initial_scroll);
    assert!(handle_pointer(
        &mut window,
        &mut pointer,
        &axis(10_000.0, 10_000.0)
    ));
    let menu = window.breadcrumb_popup.as_ref().unwrap();
    assert_eq!(menu.horizontal_scroll_offset, popup.max_horizontal_scroll);
    assert_eq!(menu.scroll_offset, popup.max_scroll);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}
#[test]
fn portal_modal_uses_shared_frosted_confirm_popup_with_glyphs_and_fade() {
    let (paths, dir, home) = fixture("modal-house");
    std::fs::write(home.join("exists.txt"), b"old").unwrap();
    let mut options = crate::chooser::ChooserOptions::default();
    options.current_folder = Some(home.to_string_lossy().into_owned());
    options.current_name = Some("exists.txt".to_string());
    let mut window = ChooserWindow::new(
        ChooserMode::SaveFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert!(window.try_accept());
    assert!(window.modal.is_some(), "overwrite confirmation stays modal");
    assert!(window.modal_fade.is_some());
    window.advance_flicks(140);
    let layout = ChooserLayout::compute(&window);
    let popup = layout.modal_popup.expect("shared modal layout");
    assert_eq!(
        (popup.confirm.width, popup.confirm.height),
        (24.0, 24.0),
        "modal actions use the shared glyph boxes"
    );
    assert_eq!((popup.cancel.width, popup.cancel.height), (24.0, 24.0));
    let shown = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(base.1, shown.1, "modal paints the frosted confirm popup");
    let (_, _, _, corner_alpha) = pixel(
        &shown,
        (popup.panel.x + 2.0) as usize,
        (popup.panel.y + 2.0) as usize,
    );
    assert!(corner_alpha < 255, "popup glass stays translucent");
    let glyph = render_pixels(
        &window,
        &ChooserHover {
            modal_primary: true,
            ..ChooserHover::default()
        },
        630.0,
        420.0,
    );
    assert_ne!(shown.1, glyph.1, "confirm glyph glows on hover");
    window.modal_cancel();
    assert!(window.modal.is_none());
    assert!(window.closing_modal.is_some());
    window.advance_flicks(280);
    assert!(window.closing_modal.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_name_entry_owns_up_down_and_keeps_footer_semantics() {
    use tinshell_ui::{Key, Modifiers};
    let (paths, dir, home) = fixture("save-name-keys");
    let mut options = crate::chooser::ChooserOptions::default();
    options.current_folder = Some(home.to_string_lossy().into_owned());
    let mut window = ChooserWindow::new(
        ChooserMode::SaveFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    assert_eq!(window.focus, Focus::Name);
    let layout = ChooserLayout::compute(&window);
    let entry = layout.name_entry.expect("save name field");
    assert_eq!(entry.width, 336.0, "double the earlier 168 px field");
    assert_eq!(entry.right() + 8.0, layout.cancel_button.x);
    assert!(entry.y >= layout.status.y);
    window.name_input.set_text("long file name.txt");
    window.name_input.set_cursor(4);
    window.cursor = Some(home.join("alpha.txt").to_string_lossy().into_owned());
    let listed_cursor = window.cursor.clone();
    assert_eq!(
        window.handle_key(Key::Down, Modifiers::default()),
        crate::window::KeyOutcome::Handled
    );
    assert_eq!(
        window.name_input.cursor(),
        window.name_input.char_count(),
        "Down moves the shared input caret to the end"
    );
    assert_eq!(
        window.cursor, listed_cursor,
        "listing selection does not move"
    );
    assert_eq!(
        window.handle_key(Key::Up, Modifiers::default()),
        crate::window::KeyOutcome::Handled
    );
    assert_eq!(window.name_input.cursor(), 0, "Up moves caret to start");
    assert_eq!(window.cursor, listed_cursor);
    assert_eq!(
        window.handle_key(Key::Tab, Modifiers::default()),
        crate::window::KeyOutcome::Handled
    );
    let name = window.name_input.text().to_string();
    window.name_input.set_text("fresh.txt");
    assert_eq!(
        window.handle_key(Key::Enter, Modifiers::default()),
        crate::window::KeyOutcome::Handled
    );
    assert!(window.response().is_some(), "Enter accepts the save name");
    assert_ne!(name, "fresh.txt");
    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn portal_validation_errors_show_in_footer_without_a_modal() {
    let (paths, dir, home) = fixture("footer-error");
    let mut window = window_for(&paths, &home);
    let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert!(!window.try_accept());
    assert!(window.modal.is_none());
    assert!(window.footer_flash.message(window.now_ms).is_some());
    assert!(window.status_text().contains("please select a file"));
    let layout = ChooserLayout::compute(&window);
    assert!(layout.modal_popup.is_none());
    let shown = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(base.1, shown.1, "footer flash repaints the status strip");
    window.advance_flicks(1500);
    assert!(window.footer_flash.message(window.now_ms).is_none());
    let cleared = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_eq!(base.1, cleared.1, "flash clears after its deadline");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn portal_overwrite_modal_closes_when_trigger_dies_or_window_closes() {
    let (paths, dir, home) = fixture("modal-cause");
    let target = home.join("exists.txt");
    std::fs::write(&target, b"old").unwrap();
    let mut options = crate::chooser::ChooserOptions::default();
    options.current_folder = Some(home.to_string_lossy().into_owned());
    options.current_name = Some("exists.txt".to_string());
    let mut window = ChooserWindow::new(
        ChooserMode::SaveFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    assert!(window.try_accept());
    window.advance_flicks(140);
    assert!(window.modal.is_some());
    assert_eq!(window.flick_deadline_ms(140), Some(240));
    std::fs::remove_file(&target).unwrap();
    window.advance_flicks(141);
    assert!(
        window.modal.is_none(),
        "modal closes when target disappears"
    );
    assert!(window.closing_modal.is_some());
    window.advance_flicks(281);
    assert!(window.closing_modal.is_none());

    std::fs::write(&target, b"old").unwrap();
    window.advance_flicks(300);
    assert!(window.try_accept());
    assert!(window.modal.is_some());
    window.close();
    assert!(window.modal.is_none(), "chooser close clears its modal");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn portal_save_name_is_borderless_and_caret_pulses_with_shared_state() {
    use tinshell_ui::TextCaretPulse;
    let (paths, dir, home) = fixture("save-borderless");
    let mut options = crate::chooser::ChooserOptions::default();
    options.current_folder = Some(home.to_string_lossy().into_owned());
    options.current_name = Some("alpha.txt".to_string());
    let mut window = ChooserWindow::new(
        ChooserMode::SaveFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    window.name_input.clear_selection();
    window.name_input.set_cursor(3);
    window.caret_pulse.touch(0);
    window.now_ms = 0;
    let focused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    let layout = ChooserLayout::compute(&window);
    let entry = layout.name_entry.unwrap();
    let inside = pixel(&focused, entry.x as usize + 1, entry.y as usize + 1);
    let outside = pixel(&focused, entry.x as usize - 2, entry.y as usize + 1);
    assert_eq!(inside.3, outside.3, "save name has no boxed outline");
    window.now_ms = 1050;
    let pulse_half = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(focused.1, pulse_half.1, "shared caret fades at midpoint");
    window.now_ms = 1200;
    let pulse_off = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_ne!(focused.1, pulse_off.1, "shared caret pulses to zero");
    window.now_ms = 1800;
    let pulse_back = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_eq!(
        focused.1, pulse_back.1,
        "caret returns after the blink cycle"
    );
    window.focus = Focus::List;
    let unfocused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    assert_eq!(pulse_off.1, unfocused.1, "zero pulse hides the caret");
    let mut pulse = TextCaretPulse::default();
    pulse.touch(0);
    assert_eq!(pulse.opacity(0), 1.0);
    assert_eq!(pulse.opacity(1050), 0.5);
    assert_eq!(pulse.opacity(1200), 0.0);
    assert_eq!(pulse.opacity(1800), 1.0);
    assert_eq!(pulse.next_deadline_ms(0), Some(900));
    assert_eq!(pulse.next_deadline_ms(900), Some(916));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn portal_save_name_clicks_hit_rendered_glyph_boundaries_at_both_scales() {
    use tinshell_app::{InputSource, PointerKind, WindowEvent, WindowId};
    use tinshell_draw::{Paint, TextStyle, TextStyleWeight};
    use tinshell_ui::text_input::layout_caret_x;
    let (paths, dir, home) = fixture("save-click-rendered");
    let mut options = crate::chooser::ChooserOptions::default();
    options.current_folder = Some(home.to_string_lossy().into_owned());
    options.current_name =
        Some("a-very-long-save-as-filename-that-scrolls-past-the-entry-width.png".to_string());
    let mut window = ChooserWindow::new(
        ChooserMode::SaveFile,
        options,
        PortalSettings::defaults(),
        &paths,
    );
    window.name_input.clear_selection();
    window.name_input.set_cursor(window.name_input.char_count());
    window.caret_pulse.touch(0);
    window.now_ms = 0;
    let layout = ChooserLayout::compute(&window);
    let inner = name_entry_inner_rect(layout.name_entry.unwrap());
    let mut draw_style = TextStyle::new(DEFAULT_FONT_SIZE, Paint::new(1.0, 1.0, 1.0, 1.0));
    draw_style.family = FONT_FAMILY.to_string();
    draw_style.weight = TextStyleWeight::Normal;
    let style = name_entry_text_style(&window);
    assert_eq!(style.size_px, draw_style.size_px);
    assert_eq!(style.family, draw_style.family);
    let display = window.name_input.visible_text();
    let (scroll, boundaries) = measure_canvas(|canvas| {
        let text_layout = canvas.pango_layout_logical(&display, &draw_style);
        let scroll = window
            .name_input
            .scroll_offset(canvas, inner.width, &draw_style);
        let boundaries: Vec<f64> = (0..=display.chars().count())
            .map(|index| inner.x + layout_caret_x(&text_layout, &display, index) - scroll)
            .collect();
        (scroll, boundaries)
    });
    assert!(scroll > 0.0, "long save name scrolls to its tail");
    let len = window.name_input.char_count();
    let visible: Vec<usize> = (0..=len)
        .filter(|index| {
            let x = boundaries[*index];
            x >= inner.x && x <= inner.right() - 1.0
        })
        .collect();
    assert!(visible.len() > 8);
    let mut pointer = crate::pointer::PortalPointerState::default();
    let y_points = [
        inner.y + 2.0,
        inner.y + inner.height / 2.0,
        inner.bottom() - 2.0,
    ];
    for (slot, &target) in visible.iter().take(6).enumerate() {
        let boundary = boundaries[target];
        let x = if target == len {
            boundary - 0.5
        } else {
            boundary + 0.5
        };
        let y = y_points[slot % y_points.len()];
        let press = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Press(0x110),
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &press
        ));
        assert_eq!(window.name_input.cursor(), target, "click at {x},{y}");
        assert!(window.name_input.selection().is_none());
        assert!(
            (name_entry_caret_x(&window, &layout, target).unwrap() - boundary).abs() < 0.01,
            "caret helper matches rendered draw metrics"
        );
        let release = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Release(0x110),
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        crate::pointer::handle_pointer(&mut window, &mut pointer, &release);
        for scale in [1.0, 2.0] {
            let surface = render_chooser_surface(&window, &ChooserHover::default(), scale)
                .expect("chooser renders");
            surface.flush();
            let stride = surface.stride() as usize;
            let width_px = surface.width() as usize;
            let height_px = surface.height() as usize;
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(&data[..stride * height_px]))
                .unwrap();
            let image = (stride, bytes);
            let mut min_accent = usize::MAX;
            for py in ((inner.y * scale) as usize)..((inner.bottom() * scale).ceil() as usize) {
                for px in ((inner.x * scale) as usize)..((inner.right() * scale).ceil() as usize) {
                    if px >= width_px || py >= height_px {
                        continue;
                    }
                    let (r, g, b, a) = pixel(&image, px, py);
                    if b > 180 && r > 80 && g > 100 && b > r.saturating_add(30) && a > 120 {
                        min_accent = min_accent.min(px);
                    }
                }
            }
            assert!(
                min_accent != usize::MAX,
                "rendered caret paints at {scale}x"
            );
            let expected = boundary * scale;
            assert!(
                (min_accent as f64 - expected).abs() <= 2.0 * scale + 2.0,
                "{scale}x click {x} caret at {min_accent} expected {expected}"
            );
        }
    }
    let start = visible[1];
    let end = visible[4];
    let start_x = boundaries[start] + 0.5;
    let end_x = boundaries[end] + 0.5;
    let y = inner.y + inner.height / 2.0;
    let event = |kind, x: f64| WindowEvent::Pointer {
        window: WindowId(0),
        kind,
        source: InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Press(0x110), start_x),
    );
    crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Motion, end_x),
    );
    assert_eq!(window.name_input.selection(), Some((start, end)));
    assert_eq!(window.name_input.cursor(), end);
    crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Release(0x110), end_x),
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn portal_column_separators_drag_with_ew_cursor_and_shared_minimums() {
    use tinshell_app::{InputSource, PointerKind, WindowEvent, WindowId};
    use tinshell_ui::CursorRole;
    use tinshell_ui::file_browser::{column_min_widths, column_separator_hits};
    let (paths, dir, home) = fixture("column-resize");
    std::fs::write(home.join("alpha.txt"), b"a").unwrap();
    let mut window = window_for(&paths, &home);
    let layout = ChooserLayout::compute(&window);
    let size_x = layout.columns.size_column.x;
    let y = layout.columns.header.y + 12.0;
    let mut pointer = crate::pointer::PortalPointerState::default();
    assert_eq!(
        crate::pointer::cursor_role(&window, &pointer, size_x, y),
        CursorRole::EwResize
    );
    assert_eq!(
        crate::pointer::hit_test(&window, false, size_x, y),
        crate::pointer::ChooserHit::ColumnSeparator(
            tinshell_ui::file_browser::ColumnResizeBoundary::NameSize
        )
    );
    let event = |kind, x: f64| WindowEvent::Pointer {
        window: WindowId(0),
        kind,
        source: InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Press(0x110), size_x)
    ));
    assert!(crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Motion, size_x - 40.0)
    ));
    let resized = window.column_widths.size.expect("size width saved");
    assert!((resized - (layout.columns.size_column.width + 40.0)).abs() < 0.01);
    crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Release(0x110), size_x - 40.0),
    );
    assert!(pointer.column_resize.is_none());
    let moved = ChooserLayout::compute(&window);
    assert_eq!(moved.columns.size_column.width, resized);
    let hits = column_separator_hits(
        moved.columns.header,
        moved.columns.name_column.height,
        Some(moved.columns.size_column.x),
        Some(moved.columns.modified_column.x),
    );
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].0, 500);

    let layout = ChooserLayout::compute(&window);
    let size_x = layout.columns.size_column.x;
    assert!(crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Press(0x110), size_x)
    ));
    crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Motion, size_x + 2000.0),
    );
    crate::pointer::handle_pointer(
        &mut window,
        &mut pointer,
        &event(PointerKind::Release(0x110), size_x + 2000.0),
    );
    let min_size = column_min_widths(true, true).1;
    assert!(window.column_widths.size.unwrap() >= min_size - 0.01);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn portal_path_editor_is_borderless_like_the_save_name_entry() {
    let (paths, dir, home) = fixture("path-borderless");
    let mut window = window_for(&paths, &home);
    window.begin_path_edit();
    let layout = ChooserLayout::compute(&window);
    let area = layout.path_area;
    let image = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
    let inside_top = pixel(&image, (area.x + 20.0) as usize, (area.y + 1.0) as usize);
    let outside_top = pixel(&image, (area.x + 20.0) as usize, (area.y - 2.0) as usize);
    assert_eq!(
        inside_top.3, outside_top.3,
        "path edit has no boxed outline"
    );
    let _ = std::fs::remove_dir_all(dir);
}
