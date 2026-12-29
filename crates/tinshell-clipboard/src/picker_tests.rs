use super::*;
use crate::config;
use crate::store::{ClipboardEntry, EntryMime, ImageExt, content_hash};
use crate::test_support::{paths, scratch};
use tinshell_app::localtime::now_ms;
use tinshell_ui::input::{InputEvent, InputSource, PointerButton};

struct StubWriter {
    texts: Vec<String>,
    files: Vec<Vec<String>>,
    images: Vec<(ImageExt, Vec<u8>)>,
    refusal: Option<ClipboardWriteError>,
}

impl StubWriter {
    fn new() -> Self {
        Self {
            texts: Vec::new(),
            files: Vec::new(),
            images: Vec::new(),
            refusal: None,
        }
    }

    fn refusing(error: ClipboardWriteError) -> Self {
        Self {
            refusal: Some(error),
            ..Self::new()
        }
    }
}

impl ClipboardWriter for StubWriter {
    fn copy_text(&mut self, text: &str) -> Result<(), ClipboardWriteError> {
        if let Some(error) = self.refusal {
            return Err(error);
        }
        self.texts.push(text.to_string());
        Ok(())
    }

    fn copy_files(&mut self, paths: &[String]) -> Result<(), ClipboardWriteError> {
        if let Some(error) = self.refusal {
            return Err(error);
        }
        self.files.push(paths.to_vec());
        Ok(())
    }

    fn copy_image(&mut self, bytes: &[u8], ext: ImageExt) -> Result<(), ClipboardWriteError> {
        if let Some(error) = self.refusal {
            return Err(error);
        }
        self.images.push((ext, bytes.to_vec()));
        Ok(())
    }
}

struct StubPreviewHost {
    sent: Vec<Vec<String>>,
    hides: usize,
    logs: Vec<String>,
}

impl PreviewHost for StubPreviewHost {
    fn dispatch(&mut self, tokens: &[String]) -> String {
        self.sent.push(tokens.to_vec());
        "ok".to_string()
    }

    fn log(&mut self, message: &str) {
        self.logs.push(message.to_string());
    }

    fn hide(&mut self) {
        self.hides += 1;
    }
}

fn entries() -> Vec<ClipboardEntry> {
    vec![
        ClipboardEntry::text("short", 1_700_000_000_000, "fixture text one"),
        ClipboardEntry::text(
            "long",
            1_699_999_910_000,
            "fixture text two\nsecond line for preview wrapping",
        ),
        ClipboardEntry::image(
            "image",
            1_699_999_400_000,
            ImageExt::Png,
            Some(content_hash(b"pngbytes")),
        ),
    ]
}

fn pinned_long() -> BTreeSet<String> {
    ["long"].into_iter().map(ToString::to_string).collect()
}

#[test]
fn compute_rows_filters_pins_first_and_matches_image_keyword() {
    let entries = entries();
    let pinned = pinned_long();
    let rows = compute_rows("", &entries, &pinned);
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["long", "short", "image"]
    );
    let rows = compute_rows("  FIXTURE ", &entries, &pinned);
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["long", "short"]
    );
    let rows = compute_rows("image", &entries, &pinned);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "image");
    let rows = compute_rows("no-match", &entries, &pinned);
    assert!(rows.is_empty());
    // Pinned order stays stable.
    assert_eq!(pinned.len(), 1);
}

#[test]
fn layout_and_render_measure_cache_reuses_text_metrics() {
    MEASURE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.buckets.clear();
        cache.count = 0;
    });
    let dir = scratch("picker", "measure-cache");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries = entries();
    let pinned = pinned_long();
    let mut state = render_state(&style, &entries, &pinned);
    let _ = compute_layout(&state);
    let after_layout = measure_cache_len();
    assert!(after_layout > 0, "layout measured timestamp labels");
    let _ = compute_layout(&state);
    assert_eq!(
        measure_cache_len(),
        after_layout,
        "repeated layout must reuse cached natural widths"
    );
    let _ = render_picker_surface(&mut state, 1.0).unwrap();
    let after_first = measure_cache_len();
    let _ = render_picker_surface(&mut state, 1.0).unwrap();
    assert_eq!(
        measure_cache_len(),
        after_first,
        "repeated render must reuse cached label and glyph metrics"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn snippet_collapses_whitespace_and_truncates() {
    assert_eq!(snippet("  a\n b\tc  ", 120), "a b c");
    let long = "x".repeat(130);
    let cut = snippet(&long, 120);
    assert_eq!(cut.chars().count(), 120);
    assert!(cut.ends_with('…'));
    assert_eq!(snippet(&"y".repeat(120), 120), "y".repeat(120));
    let giant = "z".repeat(10 * 1024 * 1024);
    let cut = snippet(&giant, 120);
    assert_eq!(cut.chars().count(), 120);
    assert!(cut.ends_with('…'));
}

#[test]
fn refresh_rows_clamps_selection_and_follows_entry_id() {
    let dir = scratch("picker", "refresh");
    let store = ClipboardStore::new(dir.join("data/clipboard"));
    store.append(ClipboardEntry::text("a", 1, "alpha"), 10);
    store.append(ClipboardEntry::text("b", 2, "beta"), 10);
    store.append(ClipboardEntry::text("c", 3, "gamma"), 10);
    let mut picker = PickerState::new();
    picker.show(&store);
    assert!(picker.visible);
    assert_eq!(picker.query(), "");
    assert_eq!(picker.selected, Some(0));
    assert_eq!(picker.selected_id.as_deref(), Some("c"));
    picker.move_selection(1);
    assert_eq!(picker.selected_id.as_deref(), Some("b"));
    picker.move_selection(1);
    assert_eq!(picker.selected_id.as_deref(), Some("a"));
    picker.move_selection(1);
    assert_eq!(picker.selected_id.as_deref(), Some("c"));
    picker.move_selection(-1);
    assert_eq!(picker.selected_id.as_deref(), Some("a"));
    assert!(picker.delete_selected(&store));
    assert_eq!(picker.selected_id.as_deref(), Some("b"));
    picker.hide();
    assert!(!picker.visible);
    assert!(!picker.search_focused);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn query_filtering_and_empty_selection() {
    let dir = scratch("picker", "filter");
    let store = ClipboardStore::new(dir.join("data/clipboard"));
    store.append(ClipboardEntry::text("a", 1, "alpha"), 10);
    store.append(
        ClipboardEntry::image("img", 2, ImageExt::Png, Some("h".into())),
        10,
    );
    let mut picker = PickerState::new();
    picker.show(&store);
    picker.set_query(&store, "no-match");
    assert!(picker.rows.is_empty());
    assert_eq!(picker.selected, None);
    assert_eq!(picker.selected_id, None);
    picker.set_query(&store, "image");
    assert_eq!(picker.rows.len(), 1);
    assert_eq!(picker.selected_id.as_deref(), Some("img"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn key_bindings_cover_enter_escape_navigation_delete_and_pin() {
    let dir = scratch("picker", "keys");
    let store = ClipboardStore::new(dir.join("data/clipboard"));
    store.append(ClipboardEntry::text("a", 1, "alpha"), 10);
    store.append(ClipboardEntry::text("b", 2, "beta"), 10);
    let mut picker = PickerState::new();
    picker.show(&store);
    let mut writer = StubWriter::new();

    // Typing lower-case p inserts the letter; Ctrl+P toggles pin.
    assert!(!picker.handle_key(
        &Key::Character('p'),
        &Modifiers::default(),
        &store,
        &mut writer
    ));
    assert_eq!(picker.query(), "p");
    picker.set_query(&store, "");
    assert!(picker.handle_key(
        &Key::Character('p'),
        &Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        &store,
        &mut writer
    ));
    assert!(store.pinned().contains("b"));
    assert!(picker.handle_key(&Key::Down, &Modifiers::default(), &store, &mut writer));
    assert!(picker.handle_key(
        &Key::Tab,
        &Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        &store,
        &mut writer
    ));
    // Delete removes the selected row; Enter copies selected text and hides.
    assert!(picker.handle_key(&Key::Delete, &Modifiers::default(), &store, &mut writer));
    assert_eq!(store.all().len(), 1);
    assert!(picker.handle_key(&Key::Enter, &Modifiers::default(), &store, &mut writer));
    assert_eq!(writer.texts, vec!["alpha"]);
    assert!(!picker.visible);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn search_entry_word_editing_deletes_previous_word() {
    let dir = scratch("picker", "search-word");
    let store = ClipboardStore::new(dir.join("data/clipboard"));
    store.append(ClipboardEntry::text("a", 1, "alpha beta"), 10);
    let mut picker = PickerState::new();
    picker.show(&store);
    let mut writer = StubWriter::new();
    picker.set_query(&store, "alpha beta");
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    picker.handle_key(&Key::Backspace, &ctrl, &store, &mut writer);
    assert_eq!(picker.query(), "alpha ");
    picker.handle_key(&Key::Left, &ctrl, &store, &mut writer);
    assert_eq!(picker.input.cursor(), 0);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    picker.handle_key(&Key::Right, &shift, &store, &mut writer);
    assert_eq!(picker.input.selection(), Some((0, 1)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn activation_copies_text_image_and_missing_blob_keeps_picker() {
    let dir = scratch("picker", "activate");
    let store = ClipboardStore::new(dir.join("data/clipboard"));
    store.append(ClipboardEntry::text("t", 1, "hello"), 10);
    assert!(store.save_image("i", b"png-bytes", ImageExt::Png));
    store.append(
        ClipboardEntry::image("i", 2, ImageExt::Png, Some(content_hash(b"png-bytes"))),
        10,
    );
    let mut picker = PickerState::new();
    picker.show(&store);
    let mut writer = StubWriter::new();
    let image = picker.rows[0].clone();
    assert_eq!(image.mime, EntryMime::Image);
    assert!(picker.activate_entry(&image, &store, &mut writer));
    assert_eq!(writer.images, vec![(ImageExt::Png, b"png-bytes".to_vec())]);
    assert!(!picker.visible);
    let text = ClipboardEntry::text("t", 1, "hello");
    picker.show(&store);
    assert!(picker.activate_entry(&text, &store, &mut writer));
    assert_eq!(writer.texts, vec!["hello"]);

    let missing = ClipboardEntry::image("gone", 3, ImageExt::Png, None);
    picker.show(&store);
    let visible_before = picker.visible;
    assert!(!picker.activate_entry(&missing, &store, &mut writer));
    assert!(visible_before);
    assert!(picker.visible);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn refused_activation_keeps_picker_visible_without_copy() {
    let dir = scratch("picker", "refuse");
    let store = ClipboardStore::new(dir.join("data/clipboard"));
    let text = ClipboardEntry::text("t", 1, "hello");
    assert!(store.save_image("i", b"png-bytes", ImageExt::Png));
    store.append(text.clone(), 10);
    store.append(
        ClipboardEntry::image("i", 2, ImageExt::Png, Some(content_hash(b"png-bytes"))),
        10,
    );
    let mut picker = PickerState::new();
    let mut writer = StubWriter::refusing(ClipboardWriteError::DevelopmentIsolation);
    picker.show(&store);
    assert!(!picker.activate_entry(&text, &store, &mut writer));
    assert!(picker.visible);
    assert!(picker.handle_key(&Key::Enter, &Modifiers::default(), &store, &mut writer));
    assert!(picker.visible);
    assert!(picker.selected_entry().is_some());
    let image_index = picker.rows.iter().position(|row| row.id == "i").unwrap();
    picker.select_row(image_index);
    assert!(!picker.activate_selected(&store, &mut writer));
    assert!(picker.visible);
    assert!(writer.texts.is_empty());
    assert!(writer.images.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preview_route_uses_media_new_and_absolute_path() {
    let dir = scratch("picker", "preview");
    let store = ClipboardStore::new(dir.join("data/clipboard"));
    assert!(store.save_image("i", b"png-bytes", ImageExt::Png));
    store.append(
        ClipboardEntry::image("i", 2, ImageExt::Png, Some("hash".into())),
        10,
    );
    let mut picker = PickerState::new();
    picker.show(&store);
    let mut host = StubPreviewHost {
        sent: Vec::new(),
        hides: 0,
        logs: Vec::new(),
    };
    let tokens = picker.preview_row(&store, 0, &mut host).unwrap();
    assert_eq!(tokens[0], "media");
    assert_eq!(tokens[1], "new");
    assert_eq!(tokens[2], store.image_path("i").to_string_lossy());
    assert_eq!(host.hides, 1);
    assert!(!picker.visible);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn annotate_route_uses_exact_stored_image_path_and_hides_picker() {
    let dir = scratch("picker", "annotate");
    let store = ClipboardStore::new(dir.join("data/clipboard"));
    assert!(store.save_image("i", b"png-bytes", ImageExt::Png));
    store.append(
        ClipboardEntry::image("i", 2, ImageExt::Png, Some("hash".into())),
        10,
    );
    store.append(ClipboardEntry::text("t", 3, "plain text"), 10);
    let mut picker = PickerState::new();
    picker.show(&store);
    let image_index = picker.rows.iter().position(|row| row.id == "i").unwrap();
    let mut host = StubPreviewHost {
        sent: Vec::new(),
        hides: 0,
        logs: Vec::new(),
    };
    let expected = store.image_path("i").to_string_lossy().into_owned();
    let tokens = picker.annotate_row(&store, image_index, &mut host).unwrap();
    assert_eq!(
        tokens,
        vec!["annotate".to_string(), "open".to_string(), expected.clone()]
    );
    assert_eq!(host.sent, vec![tokens]);
    assert_eq!(host.hides, 1);
    assert!(!picker.visible);

    picker.show(&store);
    let text_index = picker.rows.iter().position(|row| row.id == "t").unwrap();
    assert!(picker.annotate_row(&store, text_index, &mut host).is_none());
    assert_eq!(host.sent.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn paintbrush_control_is_between_trash_and_eye_for_images_only() {
    let dir = scratch("picker", "paintbrush-layout");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries = entries();
    let pinned = pinned_long();
    let state = render_state(&style, &entries, &pinned);
    let layout = compute_layout(&state);
    let short_row = layout.rows.iter().find(|row| row.index == 1).unwrap();
    let image_row = layout.rows.iter().find(|row| row.index == 2).unwrap();
    assert!(short_row.annotate_rect.is_none());
    assert!(short_row.preview_rect.is_none());
    let delete = image_row.delete_rect;
    let annotate = image_row.annotate_rect.expect("image row paintbrush");
    let preview = image_row.preview_rect.expect("image row eye");
    assert!(delete.right() < annotate.x);
    assert!(annotate.right() < preview.x);
    assert_eq!(
        (annotate.width, annotate.height),
        (CONTROL_SIZE, CONTROL_SIZE)
    );
    assert_eq!(
        (preview.width, preview.height),
        (CONTROL_SIZE, CONTROL_SIZE)
    );
    let annotate_center_x = annotate.x + annotate.width / 2.0;
    let annotate_center_y = annotate.y + annotate.height / 2.0;
    assert_eq!(
        hit_test(&layout, annotate_center_x, annotate_center_y),
        Some(PickerHit {
            row: Some(2),
            control: Some(RowControl::Annotate),
        })
    );
    assert_eq!(
        hit_test(
            &layout,
            delete.x + delete.width / 2.0,
            delete.y + delete.height / 2.0
        ),
        Some(PickerHit {
            row: Some(2),
            control: Some(RowControl::Delete),
        })
    );
    assert_eq!(
        hit_test(
            &layout,
            preview.x + preview.width / 2.0,
            preview.y + preview.height / 2.0
        ),
        Some(PickerHit {
            row: Some(2),
            control: Some(RowControl::Preview),
        })
    );
    let short_center_y = short_row.rect.y + short_row.rect.height / 2.0;
    assert_eq!(
        hit_test(&layout, annotate_center_x, short_center_y),
        Some(PickerHit {
            row: Some(1),
            control: None,
        })
    );
    assert_eq!(PAINTBRUSH_GLYPH, "\u{f00e3}");
    let _ = std::fs::remove_dir_all(dir);
}

fn render_state<'a>(
    style: &'a ClipboardStyle,
    entries: &'a [ClipboardEntry],
    pinned: &'a BTreeSet<String>,
) -> PickerRenderState<'a> {
    PickerRenderState {
        style,
        entries,
        pinned,
        query: "",
        query_cursor: 0,
        query_selection: None,
        search_focused: true,
        selected: Some(0),
        hovered_row: None,
        hovered_control: None,
        focused_control: None,
        scroll_offset: 0.0,
        monitor_width: 1280.0,
        monitor_height: 900.0,
        now_ms: 1_700_000_000_000,
        tz_offset_seconds: 0,
        thumbs: None,
        gifs: None,
        scrollbar: None,
    }
}

#[test]
fn picker_layout_geometry_matches_tokens_and_scroll_offsets() {
    let dir = scratch("picker", "layout");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries = entries();
    let pinned = pinned_long();
    let mut state = render_state(&style, &entries, &pinned);
    let layout = compute_layout(&state);
    assert_eq!(layout.card.width, 652.0);
    assert_eq!(layout.scale_x, 1.0);
    assert_eq!(layout.scale_y, 1.0);
    assert_eq!(layout.entry_rect.height, ENTRY_HEIGHT);
    assert_eq!(layout.rows.len(), 3);
    assert_eq!(layout.rows[0].index, 0);
    // Pinned long row is first; image row is third.
    assert_eq!(layout.row_heights[0], approx_row_height(false));
    assert_eq!(layout.row_heights[2], approx_row_height(true));
    assert!(layout.rows[2].thumb_rect.is_some());
    assert!(layout.rows[2].preview_rect.is_some());
    assert!(layout.rows[1].preview_rect.is_none());
    assert!(layout.rows[0].pin_rect.is_some());
    assert!(layout.content_height > 0.0);

    // Hit test finds row controls and rows.
    let delete = layout.rows[0].delete_rect;
    assert_eq!(
        hit_test(
            &layout,
            delete.x + delete.width / 2.0,
            delete.y + delete.height / 2.0
        ),
        Some(PickerHit {
            row: Some(0),
            control: Some(RowControl::Delete)
        })
    );
    let preview = layout.rows[2].preview_rect.unwrap();
    assert_eq!(
        hit_test(
            &layout,
            preview.x + preview.width / 2.0,
            preview.y + preview.height / 2.0
        ),
        Some(PickerHit {
            row: Some(2),
            control: Some(RowControl::Preview)
        })
    );

    // Scrolling moves rows up and drops the first row out of hit testing
    // once it leaves the viewport.
    let max_height = style.max_card_height(900.0);
    assert!(layout.card.height <= max_height);
    state.monitor_height = 100.0;
    let repeated = [entries.clone(), entries.clone(), entries.clone()].concat();
    state.entries = &repeated;
    state.scroll_offset = 60.0;
    let scrolled = compute_layout(&state);
    assert!(scrolled.scroll.offset > 0.0);
    assert!(scrolled.rows[0].rect.y < layout.rows[0].rect.y);
    assert!(!scrolled.rows[0].visible);
    assert!(
        hit_test(
            &scrolled,
            scrolled.rows[0].delete_rect.x + 2.0,
            scrolled.rows[0].delete_rect.y + 2.0
        )
        .is_none_or(|hit| hit.row != Some(0))
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_picker_surface_uses_the_natural_card_size_without_scaling() {
    let dir = scratch("picker", "live-size");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries = entries();
    let pinned = BTreeSet::new();
    let mut state = render_state(&style, &entries, &pinned);
    state.monitor_width = 1000.0;
    state.monitor_height = 768.0;
    let layout = compute_layout(&state);
    assert_eq!(layout.scale_x, 1.0);
    assert_eq!(layout.scale_y, 1.0);
    assert_eq!(layout.card, Rect::new(0.0, 0.0, 512.0, 200.0));
    assert_eq!(layout.entry_rect, Rect::new(6.0, 6.0, 500.0, 34.0));
    assert_eq!(
        (layout.rows_viewport.x, layout.rows_viewport.y),
        (6.0, 40.0)
    );
    let png = render_picker_png(&mut state, 2.0).unwrap();
    let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&png)).unwrap();
    assert_eq!((surface.width(), surface.height()), (1024, 400));
    let row = &layout.rows[0];
    assert_eq!(
        hit_test(
            &layout,
            row.rect.x + row.rect.width / 2.0,
            row.rect.y + row.rect.height / 2.0
        ),
        Some(PickerHit {
            row: Some(0),
            control: None
        })
    );
    let delete = row.delete_rect;
    assert_eq!(
        hit_test(
            &layout,
            delete.x + delete.width / 2.0,
            delete.y + delete.height / 2.0
        ),
        Some(PickerHit {
            row: Some(0),
            control: Some(RowControl::Delete)
        })
    );
    let _ = std::fs::remove_dir_all(dir);
}

fn assert_symmetric_search_padding(
    surface: &cairo::ImageSurface,
    layout: &PickerLayout,
    corner: i32,
) {
    let top = layout.entry_rect.y - layout.card.y;
    let bottom = layout.card.bottom() - layout.entry_rect.bottom();
    assert_eq!(top, CARD_PADDING);
    assert_eq!(
        top, bottom,
        "search entry padding must match top and bottom"
    );
    assert_eq!(surface.height(), layout.card.height.round() as i32);
    let pad = top.round() as i32;
    // Compare straight padding spans, skipping antialiased edges and corners.
    for y in 1..pad {
        for x in corner..surface.width() - corner {
            let top_pixel = surface_pixel(surface, x, y);
            let bottom_pixel = surface_pixel(surface, x, surface.height() - 1 - y);
            assert_eq!(
                top_pixel, bottom_pixel,
                "card padding differs at x={x}, y={y}"
            );
        }
    }
}

#[test]
fn empty_picker_layout_has_symmetric_search_padding() {
    let dir = scratch("picker", "empty");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries: Vec<ClipboardEntry> = Vec::new();
    let pinned = BTreeSet::new();
    let mut state = render_state(&style, &entries, &pinned);
    state.selected = None;
    let layout = compute_layout(&state);
    assert!(layout.rows.is_empty());
    assert_eq!(layout.card.width, 652.0);
    assert_eq!(layout.card.height, ENTRY_HEIGHT + 2.0 * CARD_PADDING);
    assert_eq!(layout.rows_viewport.height, 0.0);
    let surface = render_picker_surface(&mut state, 1.0).unwrap();
    assert_symmetric_search_padding(&surface, &layout, style.radius.ceil() as i32);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn empty_search_results_keep_symmetric_padding_and_render_card() {
    let dir = scratch("picker", "empty-search-padding");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries = entries();
    let pinned = pinned_long();
    let mut state = render_state(&style, &entries, &pinned);
    state.query = "no-such-entry";
    state.query_cursor = state.query.len();
    state.selected = None;
    let layout = compute_layout(&state);
    assert!(layout.rows.is_empty());
    assert_eq!(layout.rows_viewport.height, 0.0);

    let surface = render_picker_surface(&mut state, 1.0).unwrap();
    assert_eq!(
        (surface.width(), surface.height()),
        (
            layout.card.width.round() as i32,
            layout.card.height.round() as i32
        )
    );
    assert_symmetric_search_padding(&surface, &layout, style.radius.ceil() as i32);
    let cx = surface.width() / 2;
    let pad_y = layout.card.bottom().round() as i32 - 2;
    let pad_pixel = surface_pixel(&surface, cx, pad_y);
    assert!(
        pad_pixel[3] > 0,
        "bottom padding paints card background: {pad_pixel:?}"
    );
    let entry_pixel = surface_pixel(&surface, cx, layout.entry_rect.bottom().round() as i32 - 2);
    assert_ne!(pad_pixel, entry_pixel);

    let first = render_picker_png(&mut state, 2.0).unwrap();
    let second = render_picker_png(&mut state, 2.0).unwrap();
    assert_eq!(first, second);
    let png = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&first)).unwrap();
    assert_eq!(
        (png.width(), png.height()),
        (
            (layout.card.width * 2.0).round() as i32,
            (layout.card.height * 2.0).round() as i32
        )
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn query_results_keep_list_spacing_below_search_entry() {
    let dir = scratch("picker", "query-results-spacing");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries = entries();
    let pinned = pinned_long();
    let mut state = render_state(&style, &entries, &pinned);
    state.query = "fixture";
    state.query_cursor = state.query.len();
    let layout = compute_layout(&state);
    assert!(!layout.rows.is_empty());
    assert_eq!(
        layout.rows[0].rect.y - layout.entry_rect.bottom(),
        ROW_MARGIN_TOP
    );
    assert_eq!(
        layout.card.bottom() - layout.rows.last().unwrap().rect.bottom(),
        CARD_PADDING
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn render_picker_png_is_deterministic_for_every_state() {
    let dir = scratch("picker", "render");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries = entries();
    let pinned = pinned_long();
    let empty_entries: [ClipboardEntry; 0] = [];
    let empty_pinned = BTreeSet::new();
    let many: Vec<ClipboardEntry> = (0..16)
        .map(|index| {
            ClipboardEntry::text(
                format!("row{index}"),
                1_700_000_000_000 - i64::from(index) * 1000,
                format!("fixture text row {index}"),
            )
        })
        .collect();
    let mut states: Vec<(&str, PickerRenderState<'_>)> = Vec::new();
    states.push(("history", render_state(&style, &entries, &pinned)));
    let mut empty = render_state(&style, &empty_entries, &empty_pinned);
    empty.selected = None;
    states.push(("empty", empty));
    let mut selected = render_state(&style, &entries, &pinned);
    selected.selected = Some(1);
    states.push(("selected", selected));
    let mut hover = render_state(&style, &entries, &pinned);
    hover.hovered_row = Some(0);
    hover.hovered_control = Some((0, RowControl::Delete));
    states.push(("hover", hover));
    let mut focus = render_state(&style, &entries, &pinned);
    focus.focused_control = Some((2, RowControl::Preview));
    states.push(("focus", focus));
    let mut hover_annotate = render_state(&style, &entries, &pinned);
    hover_annotate.hovered_control = Some((2, RowControl::Annotate));
    states.push(("hover-annotate", hover_annotate));
    let mut focus_annotate = render_state(&style, &entries, &pinned);
    focus_annotate.focused_control = Some((2, RowControl::Annotate));
    states.push(("focus-annotate", focus_annotate));
    let mut scrolled = render_state(&style, &many, &empty_pinned);
    scrolled.monitor_height = 260.0;
    scrolled.scroll_offset = 100.0;
    states.push(("scrolled", scrolled));
    let mut baseline = None;
    for (name, mut state) in states {
        let first = render_picker_png(&mut state, 2.0).unwrap();
        let second = render_picker_png(&mut state, 2.0).unwrap();
        assert_eq!(first, second, "render not deterministic for {name}");
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
        if name == "history" {
            baseline = Some(first);
        } else {
            assert_ne!(first, baseline.clone().unwrap(), "{name} matches history");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn render_picker_draws_image_thumbnail_and_changes_selected_pixels() {
    let dir = scratch("picker", "render-thumb");
    let p = paths(&dir);
    let config_store = config::open(&p);
    let style = ClipboardStyle::from_config(&config_store);
    let data_store = ClipboardStore::new(dir.join("data/clipboard"));
    // Generated fixture PNG and its cached thumbnail.
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 120, 60).unwrap();
    {
        let cr = cairo::Context::new(&surface).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 120.0, 60.0),
            Paint::from_rgb8(0, 255, 0, 1.0),
        );
    }
    let mut bytes = Vec::new();
    surface.write_to_png(&mut bytes).unwrap();
    assert!(data_store.save_image("img", &bytes, ImageExt::Png));
    let mut thumbs = ThumbnailStore::new(data_store.clone());
    assert!(thumbs.ensure_thumb("img", ImageExt::Png));
    let image_entry =
        ClipboardEntry::image("img", 1_700_000_000_000, ImageExt::Png, Some("h".into()));
    let entries = vec![
        ClipboardEntry::text("t", 1_699_999_000_000, "fixture text"),
        image_entry,
    ];
    let pinned = BTreeSet::new();
    let mut state = render_state(&style, &entries, &pinned);
    state.thumbs = Some(&mut thumbs);
    let png = render_picker_png(&mut state, 1.0).unwrap();
    let mut cursor = std::io::Cursor::new(&png);
    let rendered = cairo::ImageSurface::create_from_png(&mut cursor).unwrap();
    assert_eq!(rendered.width(), 652);
    assert!(rendered.height() > 48);
    // A cached thumbnail changes the image row pixels.
    let no_thumbs_png = {
        let mut plain = render_state(&style, &entries, &pinned);
        render_picker_png(&mut plain, 1.0).unwrap()
    };
    assert_ne!(png, no_thumbs_png);
    // Selection changes the rendered pixels.
    let other_pinned = BTreeSet::new();
    let mut second = render_state(&style, &entries, &other_pinned);
    second.selected = Some(1);
    let selected_png = render_picker_png(&mut second, 1.0).unwrap();
    assert_ne!(png, selected_png);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn transparent_thumbnail_area_shows_row_background_instead_of_black() {
    let dir = scratch("picker", "render-transparent-thumb");
    let p = paths(&dir);
    let config_store = config::open(&p);
    let style = ClipboardStyle::from_config(&config_store);
    let data_store = ClipboardStore::new(dir.join("data/clipboard"));
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 400, 200).unwrap();
    {
        let cr = cairo::Context::new(&surface).unwrap();
        cr.set_source_rgba(1.0, 0.0, 0.0, 1.0);
        cr.rectangle(0.0, 0.0, 200.0, 200.0);
        cr.fill().unwrap();
    }
    let mut bytes = Vec::new();
    surface.write_to_png(&mut bytes).unwrap();
    assert!(data_store.save_image("img", &bytes, ImageExt::Png));
    let mut thumbs = ThumbnailStore::new(data_store.clone());
    assert!(thumbs.ensure_thumb("img", ImageExt::Png));
    let entries = vec![ClipboardEntry::image(
        "img",
        1_700_000_000_000,
        ImageExt::Png,
        Some("h".into()),
    )];
    let pinned = BTreeSet::new();
    let mut state = render_state(&style, &entries, &pinned);
    let layout = compute_layout(&state);
    let thumb_rect = layout.rows[0].thumb_rect.unwrap();
    state.thumbs = Some(&mut thumbs);
    let png = render_picker_png(&mut state, 1.0).unwrap();
    let rendered = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&png)).unwrap();
    let plain_png = {
        let mut plain = render_state(&style, &entries, &pinned);
        render_picker_png(&mut plain, 1.0).unwrap()
    };
    let plain =
        cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&plain_png)).unwrap();
    let y = (thumb_rect.y + thumb_rect.height / 2.0) as i32;
    let opaque_x = (thumb_rect.x + 10.0) as i32;
    let clear_x = (thumb_rect.x + thumb_rect.width - 10.0) as i32;
    let opaque = surface_pixel(&rendered, opaque_x, y);
    assert!(
        opaque[0] > opaque[1] && opaque[0] > opaque[2],
        "fixture left half paints red: {opaque:?}"
    );
    assert_ne!(opaque, surface_pixel(&plain, opaque_x, y));
    assert_eq!(
        surface_pixel(&rendered, clear_x, y),
        surface_pixel(&plain, clear_x, y),
        "transparent thumbnail pixels leave the backdrop untouched"
    );
    let _ = std::fs::remove_dir_all(dir);
}

fn logical_pixel(surface: &cairo::ImageSurface, x: f64, y: f64, scale: f64) -> [u8; 4] {
    surface_pixel(
        surface,
        (x * scale).floor() as i32,
        (y * scale).floor() as i32,
    )
}

#[test]
fn wide_screenshot_thumbnail_keeps_aspect_and_does_not_pad_edges() {
    let dir = scratch("picker", "wide-aspect");
    let p = paths(&dir);
    let config_store = config::open(&p);
    let style = ClipboardStyle::from_config(&config_store);
    let data_store = ClipboardStore::new(dir.join("data/clipboard"));
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 978, 92).unwrap();
    {
        let cr = cairo::Context::new(&surface).unwrap();
        cr.set_source_rgb(0.9, 0.15, 0.1);
        cr.rectangle(0.0, 0.0, 800.0, 30.0);
        cr.fill().unwrap();
        cr.set_source_rgb(0.1, 0.8, 0.2);
        cr.rectangle(0.0, 30.0, 800.0, 32.0);
        cr.fill().unwrap();
        cr.set_source_rgb(0.15, 0.25, 0.9);
        cr.rectangle(0.0, 62.0, 800.0, 30.0);
        cr.fill().unwrap();
    }
    let mut bytes = Vec::new();
    surface.write_to_png(&mut bytes).unwrap();
    assert!(data_store.save_image("wide", &bytes, ImageExt::Png));
    let mut thumbs = ThumbnailStore::new(data_store.clone());
    assert!(thumbs.ensure_thumb("wide", ImageExt::Png));
    {
        let texture = thumbs.texture("wide").unwrap();
        assert_eq!((texture.width(), texture.height()), (96, 9));
    }
    let entries = vec![ClipboardEntry::image(
        "wide",
        1_700_000_000_000,
        ImageExt::Png,
        Some("h".into()),
    )];
    let pinned = BTreeSet::new();
    let mut state = render_state(&style, &entries, &pinned);
    let layout = compute_layout(&state);
    let thumb_rect = layout.rows[0].thumb_rect.unwrap();
    let render_scale = 2.0;
    state.thumbs = Some(&mut thumbs);
    let rendered_png = render_picker_png(&mut state, render_scale).unwrap();
    let rendered =
        cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&rendered_png)).unwrap();
    let plain_png = {
        let mut plain = render_state(&style, &entries, &pinned);
        render_picker_png(&mut plain, render_scale).unwrap()
    };
    let plain =
        cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&plain_png)).unwrap();
    let sw = 96.0;
    let sh = 9.0;
    let fit = (thumb_rect.width / sw).min(thumb_rect.height / sh);
    let image_w = sw * fit;
    let image_h = sh * fit;
    let image_x = thumb_rect.x + (thumb_rect.width - image_w) / 2.0;
    let image_y = thumb_rect.y + (thumb_rect.height - image_h) / 2.0;
    assert!(
        image_h < thumb_rect.height * 0.25,
        "wide thumbnail occupies a letterboxed strip: {image_h} of {}",
        thumb_rect.height
    );
    let opaque_x = image_x + 10.0;
    let red = logical_pixel(&rendered, opaque_x, image_y + 1.5, render_scale);
    let green = logical_pixel(&rendered, opaque_x, image_y + 4.5, render_scale);
    let blue = logical_pixel(&rendered, opaque_x, image_y + 7.5, render_scale);
    assert!(red[0] > 180 && red[1] < 100, "top band red: {red:?}");
    assert!(
        green[1] > 150 && green[0] < 100,
        "middle band green: {green:?}"
    );
    assert!(blue[2] > 180 && blue[0] < 100, "bottom band blue: {blue:?}");
    for y in [image_y - 5.0, image_y + image_h + 5.0] {
        assert_eq!(
            logical_pixel(&rendered, opaque_x, y, render_scale),
            logical_pixel(&plain, opaque_x, y, render_scale),
            "letterbox row {y} stays transparent to the backdrop"
        );
    }
    let clear_x = image_x + image_w - 4.0;
    assert_eq!(
        logical_pixel(&rendered, clear_x, image_y + image_h / 2.0, render_scale),
        logical_pixel(&plain, clear_x, image_y + image_h / 2.0, render_scale),
        "transparent right part stays see-through"
    );
    let box_x0 = (thumb_rect.x * render_scale).floor() as i32;
    let box_y0 = (thumb_rect.y * render_scale).floor() as i32;
    let box_x1 = (thumb_rect.right() * render_scale).ceil() as i32;
    let box_y1 = (thumb_rect.bottom() * render_scale).ceil() as i32;
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (i32::MAX, -1, i32::MAX, -1);
    for y in box_y0..box_y1 {
        for x in box_x0..box_x1 {
            if surface_pixel(&rendered, x, y) != surface_pixel(&plain, x, y) {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    assert!(max_y >= 0, "thumbnail changed pixels inside the row box");
    let changed_h = max_y - min_y + 1;
    assert!(
        changed_h <= (image_h * render_scale).ceil() as i32 + 2,
        "changed pixels stay in the fitted strip, got height {changed_h}"
    );
    assert!(
        max_y < (thumb_rect.bottom() * render_scale) as i32 && min_y > box_y0,
        "no edge pixels padded above or below the strip"
    );
    assert!(
        min_x >= (image_x * render_scale).floor() as i32 - 1
            && max_x <= ((image_x + image_w) * render_scale).ceil() as i32,
        "changed pixels stay inside the fitted strip horizontally"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tall_screenshot_thumbnail_keeps_aspect_and_does_not_pad_edges() {
    let dir = scratch("picker", "tall-aspect");
    let p = paths(&dir);
    let config_store = config::open(&p);
    let style = ClipboardStyle::from_config(&config_store);
    let data_store = ClipboardStore::new(dir.join("data/clipboard"));
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 462, 1010).unwrap();
    {
        let cr = cairo::Context::new(&surface).unwrap();
        cr.set_source_rgb(0.9, 0.15, 0.1);
        cr.rectangle(0.0, 0.0, 154.0, 1010.0);
        cr.fill().unwrap();
        cr.set_source_rgb(0.1, 0.8, 0.2);
        cr.rectangle(154.0, 0.0, 154.0, 1010.0);
        cr.fill().unwrap();
        cr.set_source_rgb(0.15, 0.25, 0.9);
        cr.rectangle(308.0, 0.0, 154.0, 1010.0);
        cr.fill().unwrap();
    }
    let mut bytes = Vec::new();
    surface.write_to_png(&mut bytes).unwrap();
    assert!(data_store.save_image("tall", &bytes, ImageExt::Png));
    let mut thumbs = ThumbnailStore::new(data_store.clone());
    assert!(thumbs.ensure_thumb("tall", ImageExt::Png));
    {
        let texture = thumbs.texture("tall").unwrap();
        assert_eq!((texture.width(), texture.height()), (44, 96));
    }
    let entries = vec![ClipboardEntry::image(
        "tall",
        1_700_000_000_000,
        ImageExt::Png,
        Some("h".into()),
    )];
    let pinned = BTreeSet::new();
    let mut state = render_state(&style, &entries, &pinned);
    let layout = compute_layout(&state);
    let thumb_rect = layout.rows[0].thumb_rect.unwrap();
    let render_scale = 2.0;
    state.thumbs = Some(&mut thumbs);
    let rendered_png = render_picker_png(&mut state, render_scale).unwrap();
    let rendered =
        cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&rendered_png)).unwrap();
    let plain_png = {
        let mut plain = render_state(&style, &entries, &pinned);
        render_picker_png(&mut plain, render_scale).unwrap()
    };
    let plain =
        cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&plain_png)).unwrap();
    let sw = 44.0;
    let sh = 96.0;
    let fit = (thumb_rect.width / sw).min(thumb_rect.height / sh);
    let image_w = sw * fit;
    let image_h = sh * fit;
    let image_x = thumb_rect.x + (thumb_rect.width - image_w) / 2.0;
    let image_y = thumb_rect.y + (thumb_rect.height - image_h) / 2.0;
    assert!(
        image_w < thumb_rect.width * 0.5,
        "tall thumbnail occupies a narrow centred strip: {image_w} of {}",
        thumb_rect.width
    );
    let mid_y = image_y + image_h / 2.0;
    for x in [image_x - 5.0, image_x + image_w + 5.0] {
        assert_eq!(
            logical_pixel(&rendered, x, mid_y, render_scale),
            logical_pixel(&plain, x, mid_y, render_scale),
            "side letterbox column {x} stays transparent to the backdrop"
        );
    }
    let left = logical_pixel(&rendered, image_x + 3.0, mid_y, render_scale);
    let middle = logical_pixel(&rendered, image_x + image_w / 2.0, mid_y, render_scale);
    let right = logical_pixel(&rendered, image_x + image_w - 3.0, mid_y, render_scale);
    assert!(left[0] > 180 && left[1] < 100, "left band red: {left:?}");
    assert!(
        middle[1] > 150 && middle[0] < 100,
        "middle band green: {middle:?}"
    );
    assert!(
        right[2] > 180 && right[0] < 100,
        "right band blue: {right:?}"
    );
    let box_x0 = (thumb_rect.x * render_scale).floor() as i32;
    let box_y0 = (thumb_rect.y * render_scale).floor() as i32;
    let box_x1 = (thumb_rect.right() * render_scale).ceil() as i32;
    let box_y1 = (thumb_rect.bottom() * render_scale).ceil() as i32;
    let (mut min_x, mut max_x) = (i32::MAX, -1);
    for y in box_y0..box_y1 {
        for x in box_x0..box_x1 {
            if surface_pixel(&rendered, x, y) != surface_pixel(&plain, x, y) {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
            }
        }
    }
    assert!(max_x >= 0, "thumbnail changed pixels inside the row box");
    let changed_w = max_x - min_x + 1;
    assert!(
        changed_w <= (image_w * render_scale).ceil() as i32 + 2,
        "changed pixels stay in the fitted strip, got width {changed_w}"
    );
    assert!(
        min_x > box_x0 && max_x < box_x1 - 1,
        "no edge pixels padded left or right of the strip"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn render_rejects_invalid_scale() {
    let dir = scratch("picker", "bad-scale");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let empty: Vec<ClipboardEntry> = Vec::new();
    let pinned = BTreeSet::new();
    let mut state = render_state(&style, &empty, &pinned);
    assert!(matches!(
        render_picker_png(&mut state, 0.0),
        Err(PickerRenderError::Ui(_))
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pointer_event_stubs_select_row_and_ignore_touch_hover() {
    let dir = scratch("picker", "pointer");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let entries = entries();
    let pinned = pinned_long();
    let state = render_state(&style, &entries, &pinned);
    let layout = compute_layout(&state);
    let row = &layout.rows[0];
    let hit = hit_test(
        &layout,
        row.rect.x + row.rect.width / 2.0,
        row.rect.y + row.rect.height / 2.0,
    );
    assert_eq!(hit.unwrap().row, Some(0));
    let event = InputEvent::PointerMove {
        point: tinshell_draw::Point::new(row.rect.x + 4.0, row.rect.y + 4.0),
        source: InputSource::Touch,
    };
    let mut input = tinshell_ui::UiInput::new();
    let effect = input.dispatch(&event, &tinshell_ui::HitMap::new());
    assert_eq!(effect, tinshell_ui::InputEffect::None);
    let _ = (PointerButton::Left, now_ms());
    let _ = std::fs::remove_dir_all(dir);
}

fn surface_pixel(surface: &cairo::ImageSurface, x: i32, y: i32) -> [u8; 4] {
    let offset = (y * surface.stride() + x * 4) as usize;
    let mut out = [0u8; 4];
    let _ = surface.with_data(|data| {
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

fn surface_bytes(surface: &cairo::ImageSurface) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = surface.with_data(|data| out.extend_from_slice(data));
    out
}

fn accent_columns(surface: &cairo::ImageSurface, field: Rect) -> Vec<i32> {
    let mut columns = Vec::new();
    for y in field.y.ceil() as i32..field.bottom().floor() as i32 {
        for x in field.x.ceil() as i32..field.right().floor() as i32 {
            let [r, g, b, a] = surface_pixel(surface, x, y);
            if a > 150
                && b > 110
                && i32::from(b) > i32::from(r) + 30
                && i32::from(g) > i32::from(r) + 10
            {
                columns.push(x);
            }
        }
    }
    columns.sort_unstable();
    columns.dedup();
    columns
}

#[test]
fn search_entry_paints_caret_at_cursor_hides_unfocused_and_shows_selection() {
    let dir = scratch("picker", "search-caret");
    let p = paths(&dir);
    let store = config::open(&p);
    let style = ClipboardStyle::from_config(&store);
    let empty: [ClipboardEntry; 0] = [];
    let pinned = BTreeSet::new();
    let mut state = render_state(&style, &empty, &pinned);
    state.query = "alpha beta";
    state.query_cursor = 5;
    state.search_focused = true;
    let layout = compute_layout(&state);
    let field = entry_field_rect(&layout);
    let focused = render_picker_surface(&mut state, 1.0).unwrap();
    let columns = accent_columns(&focused, field);
    assert!(!columns.is_empty(), "focused search entry paints caret");
    let mut input = TextInput::with_text("alpha beta");
    input.set_cursor(5);
    let expected = entry_caret_x(&input, &style, &layout, 5);
    let mid = (*columns.first().unwrap() + *columns.last().unwrap()) as f64 / 2.0;
    assert!(
        (mid - expected).abs() <= 3.0,
        "caret at {mid}, expected middle {expected}"
    );
    assert!(expected < field.right() - 20.0);
    state.search_focused = false;
    let unfocused = render_picker_surface(&mut state, 1.0).unwrap();
    assert!(accent_columns(&unfocused, field).is_empty());
    state.search_focused = true;
    state.query_selection = Some((0, 5));
    let selected = render_picker_surface(&mut state, 1.0).unwrap();
    let selected_bytes = surface_bytes(&selected);
    assert_ne!(selected_bytes, surface_bytes(&focused));
    let mut selection_diff = 0usize;
    let unfocused_bytes = surface_bytes(&unfocused);
    for y in field.y.ceil() as i32..field.bottom().floor() as i32 {
        for x in field.x.ceil() as i32..field.right().floor() as i32 {
            let offset = (y * selected.stride() + x * 4) as usize;
            if selected_bytes[offset..offset + 4] != unfocused_bytes[offset..offset + 4] {
                selection_diff += 1;
            }
        }
    }
    assert!(
        selection_diff > 0,
        "selection highlight paints in search field"
    );
    let long = "a very long clipboard search query that scrolls the entry past its viewport";
    state.query = long;
    state.query_cursor = long.chars().count();
    state.query_selection = None;
    let layout = compute_layout(&state);
    let field = entry_field_rect(&layout);
    let scrolled = render_picker_surface(&mut state, 1.0).unwrap();
    let columns = accent_columns(&scrolled, field);
    assert!(!columns.is_empty());
    assert!(*columns.last().unwrap() <= field.right().ceil() as i32);
    assert!(*columns.last().unwrap() >= field.right().floor() as i32 - 4);
    let _ = std::fs::remove_dir_all(dir);
}
