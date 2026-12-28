use super::*;
use crate::effects::SideEffects;
use crate::state::AnnotateState;
use crate::test_support::scratch;
use std::cell::RefCell;
use std::rc::Rc;
use tinshell_ui::{HeadlessSurface, Paint, Rect, RenderTarget};

#[derive(Default)]
struct Recorded {
    notified: Vec<PathBuf>,
    copied_images: Vec<PathBuf>,
    copied_mimes: Vec<String>,
    copied_texts: Vec<String>,
}

struct FakeEffects(Rc<RefCell<Recorded>>);

impl SideEffects for FakeEffects {
    fn notify_saved(&self, path: &Path) {
        self.0.borrow_mut().notified.push(path.to_path_buf());
    }

    fn copy_image_file(&self, path: &Path) {
        self.0.borrow_mut().copied_images.push(path.to_path_buf());
    }

    fn copy_image_file_mime(&self, path: &Path, mime: &str) {
        self.0.borrow_mut().copied_mimes.push(mime.to_string());
        self.copy_image_file(path);
    }

    fn copy_text(&self, text: &str) {
        self.0.borrow_mut().copied_texts.push(text.to_string());
    }
}

fn env_paths(dir: &Path) -> Paths {
    let env = tinshell_paths::MapEnv::new()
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
    std::fs::create_dir_all(dir.join("runtime")).unwrap();
    Paths::resolve(&env).unwrap()
}

fn fixture_png(dir: &Path, name: &str, width: f64, height: f64) -> PathBuf {
    let bytes = HeadlessSurface::render_png(RenderTarget::new(width, height, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, width, height),
            Paint::from_rgb8(30, 60, 90, 1.0),
        );
    })
    .unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn fixture_gif(
    dir: &Path,
    name: &str,
    frames: &[([u8; 4], u32)],
    loop_count: Option<u16>,
) -> PathBuf {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        match loop_count {
            Some(0) => encoder
                .set_repeat(image::codecs::gif::Repeat::Infinite)
                .unwrap(),
            Some(count) => encoder
                .set_repeat(image::codecs::gif::Repeat::Finite(count))
                .unwrap(),
            None => {}
        }
        for (colour, delay_ms) in frames {
            let image = image::RgbaImage::from_pixel(4, 4, image::Rgba(*colour));
            encoder
                .encode_frame(image::Frame::from_parts(
                    image,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(*delay_ms, 1),
                ))
                .unwrap();
        }
    }
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn set_up(name: &str) -> (PathBuf, Paths, ConfigStore, AnnotateState) {
    let dir = scratch("editor", name);
    let paths = env_paths(&dir);
    let config = crate::config::open(&paths);
    let state = AnnotateState::for_paths(&paths);
    (dir, paths, config, state)
}

fn stroke_width_of(stroke: &Stroke) -> f64 {
    match stroke {
        Stroke::Freehand { width, .. }
        | Stroke::Arrow { width, .. }
        | Stroke::Rect { width, .. }
        | Stroke::Text { width, .. } => *width,
    }
}

fn drag_horizontal_line(editor: &mut EditorWindow, config: &ConfigStore) {
    editor.set_mode(ToolMode::Freehand);
    editor.set_colour("#ff0000");
    let body = editor.layout(630.0, 450.0).body;
    let (bx, by) = (body.x + body.width / 2.0, body.y + body.height / 2.0);
    editor.drag_begin(bx - 60.0, by, 630.0, 450.0, config);
    editor.drag_update(120.0, 0.0, 630.0, 450.0);
    editor.drag_end();
}

fn column_ink_coverage(surface: &ImageSurface, x: i32, y_start: i32, y_end: i32) -> f64 {
    let stride = surface.stride();
    let mut coverage = 0.0;
    let _ = surface.with_data(|data| {
        for y in y_start..y_end {
            let offset = (y * stride + x * 4) as usize;
            let red = f64::from(data[offset + 2]);
            coverage += ((red - 30.0) / 225.0).clamp(0.0, 1.0);
        }
    });
    coverage
}

fn draw_each_tool_width(
    image: &Path,
    config: &mut ConfigStore,
    state: &mut AnnotateState,
) -> Vec<f64> {
    let mut editor = EditorWindow::new(1, config, state);
    editor.load(Some(image));
    let body = editor.layout(630.0, 450.0).body;
    let (bx, by) = (body.x + body.width / 2.0, body.y + body.height / 2.0);
    let mut widths = Vec::new();
    for mode in [
        ToolMode::Freehand,
        ToolMode::Highlight,
        ToolMode::Arrow,
        ToolMode::Rect,
        ToolMode::Ellipse,
    ] {
        editor.set_mode(mode);
        editor.drag_begin(bx - 40.0, by, 630.0, 450.0, config);
        editor.drag_update(30.0, 10.0, 630.0, 450.0);
        editor.drag_end();
        widths.push(stroke_width_of(editor.strokes.last().unwrap()));
    }
    editor.set_mode(ToolMode::Freehand);
    editor.click_pressed();
    editor.click_released(bx + 10.0, by + 10.0, 630.0, 450.0, config);
    widths.push(stroke_width_of(editor.strokes.last().unwrap()));
    editor.set_mode(ToolMode::Text);
    editor.click_pressed();
    editor.click_released(bx, by, 630.0, 450.0, config);
    editor.text_push_str("x");
    editor.commit_text(config);
    widths.push(stroke_width_of(editor.strokes.last().unwrap()));
    widths
}

#[test]
fn load_reports_missing_and_corrupt_files_and_clears_on_none() {
    let (dir, _paths, config, mut state) = set_up("load");
    let mut editor = EditorWindow::new(1, &config, &mut state);
    let missing = dir.join("missing.png");
    editor.load(Some(&missing));
    assert_eq!(
        editor.status_text(),
        format!("error: file not found: {}", missing.display())
    );
    assert!(editor.image.is_none());
    let bad = dir.join("bad.png");
    std::fs::write(&bad, b"not a png").unwrap();
    editor.load(Some(&bad));
    assert!(
        editor
            .status_text()
            .starts_with("error: cannot load image:")
    );
    let good = fixture_png(&dir, "shot.png", 40.0, 20.0);
    editor.load(Some(&good));
    assert!(editor.image.is_some());
    assert_eq!(editor.title(), "shot.png");
    assert_eq!(editor.status_text(), "100%  ·  shot.png");
    editor.load(None);
    assert!(editor.image.is_none());
    assert_eq!(editor.title(), "annotate");
    assert_eq!(editor.status_text(), "no image");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn undo_redo_and_clear_follow_stack_semantics() {
    let (dir, _paths, config, mut state) = set_up("undo");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    assert!(!editor.can_undo());
    assert!(!editor.can_redo());
    editor.drag_begin(10.0, 60.0, 630.0, 450.0, &config);
    editor.drag_update(10.0, 4.0, 630.0, 450.0);
    editor.drag_end();
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    editor.undo();
    assert!(editor.strokes.is_empty());
    assert!(editor.redo_depth() == 1);
    assert!(!editor.dirty);
    editor.redo();
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    assert_eq!(editor.redo_depth(), 0);
    editor.clear_all();
    assert!(editor.strokes.is_empty());
    assert!(!editor.dirty);
    editor.clear_all();
    assert!(editor.strokes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn drag_builds_each_stroke_type_and_ignores_text_tool() {
    let (dir, _paths, config, mut state) = set_up("drag");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.set_mode(ToolMode::Freehand);
    editor.drag_begin(100.0, 100.0, 630.0, 450.0, &config);
    editor.drag_update(20.0, 10.0, 630.0, 450.0);
    editor.drag_end();
    match &editor.strokes[0] {
        Stroke::Freehand { points, .. } => assert_eq!(points.len(), 2),
        other => panic!("expected freehand, got {other:?}"),
    }
    editor.set_mode(ToolMode::Highlight);
    editor.drag_begin(100.0, 100.0, 630.0, 450.0, &config);
    editor.drag_end();
    match &editor.strokes[1] {
        Stroke::Freehand { highlighter, .. } => assert!(*highlighter),
        other => panic!("expected highlighter, got {other:?}"),
    }
    editor.set_mode(ToolMode::Arrow);
    editor.drag_begin(100.0, 100.0, 630.0, 450.0, &config);
    editor.drag_update(30.0, 0.0, 630.0, 450.0);
    editor.drag_end();
    assert!(matches!(editor.strokes[2], Stroke::Arrow { .. }));
    editor.set_mode(ToolMode::Ellipse);
    editor.drag_begin(120.0, 120.0, 630.0, 450.0, &config);
    editor.drag_update(30.0, 20.0, 630.0, 450.0);
    editor.drag_end();
    match &editor.strokes[3] {
        Stroke::Rect { ellipse, .. } => assert!(*ellipse),
        other => panic!("expected ellipse, got {other:?}"),
    }
    editor.set_mode(ToolMode::Text);
    let count = editor.strokes.len();
    editor.drag_begin(120.0, 120.0, 630.0, 450.0, &config);
    editor.drag_update(30.0, 20.0, 630.0, 450.0);
    assert_eq!(editor.strokes.len(), count);
    editor.drag_end();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn click_release_places_dots_and_opens_commits_and_cancels_text() {
    let (dir, _paths, mut config, mut state) = set_up("click");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.click_pressed();
    editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
    assert_eq!(editor.strokes.len(), 1);
    editor.set_mode(ToolMode::Text);
    editor.click_pressed();
    editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
    assert!(editor.text_popover.is_some());
    assert!(editor.is_typing());
    editor.text_push_char('h');
    editor.text_push_char('i');
    editor.text_backspace();
    editor.text_push_char('!');
    editor.key_down(Key::Character('p'), Modifiers::default(), &mut config);
    assert_eq!(editor.mode, ToolMode::Text);
    assert_eq!(editor.text_popover.as_ref().unwrap().input.text(), "h!p");
    editor.key_down(Key::Enter, Modifiers::default(), &mut config);
    assert!(editor.text_popover.is_none());
    match editor.strokes.last().unwrap() {
        Stroke::Text { text, .. } => assert_eq!(text, "h!p"),
        other => panic!("expected text, got {other:?}"),
    }
    editor.click_pressed();
    editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
    editor.key_down(Key::Escape, Modifiers::default(), &mut config);
    assert!(editor.text_popover.is_none());
    let count = editor.strokes.len();
    editor.click_pressed();
    editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
    editor.text_push_char(' ');
    editor.key_down(Key::Enter, Modifiers::default(), &mut config);
    assert_eq!(editor.strokes.len(), count);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn text_popover_word_editing_and_selection_handle_control_keys() {
    let (dir, _paths, mut config, mut state) = set_up("popover-word-edit");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.set_mode(ToolMode::Text);
    editor.click_pressed();
    editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
    assert!(editor.text_popover.is_some());
    for ch in "alpha beta".chars() {
        editor.key_down(Key::Character(ch), Modifiers::default(), &mut config);
    }
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    editor.key_down(Key::Backspace, ctrl, &mut config);
    assert_eq!(editor.text_popover.as_ref().unwrap().input.text(), "alpha ");
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    editor.key_down(Key::Left, shift, &mut config);
    assert_eq!(
        editor.text_popover.as_ref().unwrap().input.selection(),
        Some((5, 6))
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn key_bindings_run_shortcuts_and_tool_letters_only_without_modifiers() {
    let (dir, _paths, mut config, mut state) = set_up("keys");
    let mut editor = EditorWindow::new(1, &config, &mut state);
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    let _ = fixture_png(&dir, "shot.png", 40.0, 20.0);
    editor.set_mode(ToolMode::Arrow);
    editor.key_down(Key::Character('p'), Modifiers::default(), &mut config);
    assert_eq!(editor.mode, ToolMode::Freehand);
    editor.key_down(Key::Character('H'), Modifiers::default(), &mut config);
    assert_eq!(editor.mode, ToolMode::Freehand);
    editor.key_down(Key::Character('h'), Modifiers::default(), &mut config);
    assert_eq!(editor.mode, ToolMode::Highlight);
    editor.key_down(Key::Character('e'), Modifiers::default(), &mut config);
    assert_eq!(editor.mode, ToolMode::Ellipse);
    assert_eq!(
        editor.key_down(Key::Character('s'), ctrl, &mut config),
        KeyCommand::Save
    );
    assert_eq!(
        editor.key_down(Key::Character('S'), ctrl_shift, &mut config),
        KeyCommand::SaveAs
    );
    assert_eq!(
        editor.key_down(Key::Character('c'), ctrl, &mut config),
        KeyCommand::Copy
    );
    assert_eq!(
        editor.key_down(Key::Character('v'), ctrl, &mut config),
        KeyCommand::Paste
    );
    editor.push_stroke(Stroke::Arrow {
        colour: "#fff".into(),
        width: 1.0,
        from: [0.0, 0.0],
        to: [1.0, 1.0],
    });
    editor.key_down(Key::Character('z'), ctrl, &mut config);
    assert!(editor.strokes.is_empty());
    editor.key_down(Key::Character('Z'), ctrl_shift, &mut config);
    assert_eq!(editor.strokes.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pasted_image_surface_replaces_document_and_clears_history() {
    let (dir, _paths, config, mut state) = set_up("paste-memory");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.push_stroke(Stroke::Arrow {
        colour: "#fff".into(),
        width: 1.0,
        from: [0.0, 0.0],
        to: [1.0, 1.0],
    });
    let surface = HeadlessSurface::render(RenderTarget::new(12.0, 8.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 12.0, 8.0),
            Paint::from_rgb8(20, 40, 60, 1.0),
        );
    })
    .unwrap();
    editor.load_pasted_image(surface, "pasted-image.png");
    assert!(editor.in_memory);
    assert_eq!(editor.title(), "pasted-image.png");
    assert_eq!(editor.image.as_ref().unwrap().width(), 12.0);
    assert_eq!(editor.image.as_ref().unwrap().height(), 8.0);
    assert!(editor.source_path.is_none());
    assert!(editor.working_path.is_none());
    assert!(editor.strokes.is_empty());
    assert!(editor.redo_stack.is_empty());
    assert!(!editor.dirty);
    let payload = editor.snapshot_payload(&config);
    assert!(payload.source_path.is_none());
    assert!(payload.image_path.is_none());
    assert!(payload.working_path.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn text_popover_ctrl_v_stays_in_text_editing_not_image_paste() {
    let (dir, _paths, mut config, mut state) = set_up("paste-popover");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.set_mode(ToolMode::Text);
    editor.click_pressed();
    editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
    assert!(editor.text_popover.is_some());
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    assert_eq!(
        editor.key_down(Key::Character('v'), ctrl, &mut config),
        KeyCommand::None
    );
    assert!(editor.text_popover.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn colour_popover_selects_recent_chips_custom_and_records_state() {
    let (dir, _paths, mut config, mut state) = set_up("colour");
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.click_control(crate::layout::ids::COLOUR_WELL, &mut config, &mut state);
    assert!(editor.colour_popover_open);
    assert_eq!(editor.recent_chips.len(), 6);
    let action = editor.click_control(crate::layout::ids::chip(1), &mut config, &mut state);
    assert_eq!(action, EditorAction::ColourSelected(editor.colour.clone()));
    assert_eq!(editor.colour, "#ef5350");
    assert!(!editor.colour_popover_open);
    assert_eq!(
        state.stored_colours().first().map(String::as_str),
        Some("#ef5350")
    );
    editor.click_control(crate::layout::ids::COLOUR_WELL, &mut config, &mut state);
    assert_eq!(
        editor.click_control(crate::layout::ids::CUSTOM_COLOUR, &mut config, &mut state),
        EditorAction::PickCustomColour
    );
    assert!(!editor.colour_popover_open);
    editor.apply_custom_colour("#123456", &mut config, &mut state);
    assert_eq!(editor.colour, "#123456");
    assert_eq!(
        state.stored_colours().first().map(String::as_str),
        Some("#123456")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn width_popover_updates_live_config_and_persists_once_on_close() {
    let (dir, _paths, mut config, mut state) = set_up("width");
    let mut editor = EditorWindow::new(1, &config, &mut state);
    assert_eq!(editor.width_live, 9);
    editor.click_control(crate::layout::ids::WIDTH, &mut config, &mut state);
    assert!(editor.width_popover_open);
    editor.set_width_live(16, &mut config);
    assert_eq!(config.get("tools.lineWidth"), Some(&serde_json::json!(16)));
    assert!(!config.path().exists());
    let slider = editor.slider_x(630.0, 450.0).unwrap();
    editor.drag_width_slider(slider, 630.0, 450.0, &mut config);
    assert_eq!(editor.width_live, 16);
    editor.click_control(crate::layout::ids::WIDTH, &mut config, &mut state);
    assert!(!editor.width_popover_open);
    assert_eq!(config.get("tools.lineWidth"), Some(&serde_json::json!(16)));
    editor.set_width_live(20, &mut config);
    editor.teardown(&mut config);
    assert_eq!(config.get("tools.lineWidth"), Some(&serde_json::json!(20)));
    editor.teardown(&mut config);
    assert!(editor.is_torn_down());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_writes_png_notifies_and_copies_when_configured() {
    let (dir, paths, mut config, mut state) = set_up("save");
    config.set("export.copyToClipboard", json!(true)).unwrap();
    let image = fixture_png(&dir, "shot.png", 30.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.set_mode(ToolMode::Freehand);
    editor.drag_begin(10.0, 60.0, 630.0, 450.0, &config);
    editor.drag_update(20.0, 5.0, 630.0, 450.0);
    editor.drag_end();
    let recorded = Rc::new(RefCell::new(Recorded::default()));
    let effects = FakeEffects(Rc::clone(&recorded));
    let result = editor.save(&config, &effects);
    assert!(result.ok);
    let out = dir.join("shot-annotated.png");
    assert_eq!(result.path.as_deref(), Some(out.as_path()));
    assert!(out.exists());
    assert_eq!(editor.title(), "shot.png");
    assert!(!editor.dirty);
    assert_eq!(recorded.borrow().notified, vec![out.clone()]);
    assert_eq!(
        recorded.borrow().copied_texts,
        vec![out.to_string_lossy().into_owned()]
    );
    let copy = editor.copy_image(&paths, &effects);
    assert!(copy.ok);
    let scratch = paths.runtime_home.join("annotate-copy.png");
    assert!(scratch.exists());
    assert_eq!(recorded.borrow().copied_images, vec![scratch]);
    assert!(editor.status_text().contains("copied"));
    editor.clear_flash();
    assert!(!editor.status_text().contains("copied"));
    let save_as = editor.save_as(dir.join("custom.png"), &config, &effects);
    assert!(save_as.ok);
    assert!(dir.join("custom.png").exists());
    assert_eq!(editor.title(), "custom.png");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tool_scroll_clamps_and_flash_and_failed_save_keep_state() {
    let (dir, _paths, config, mut state) = set_up("scroll-flash-fail");
    let image = fixture_png(&dir, "shot.png", 30.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.scroll_tools(15.0, 520.0);
    assert_eq!(editor.tools_scroll, 0.0);
    editor.scroll_tools(15.0, 520.0);
    assert_eq!(editor.tools_scroll, 0.0);
    editor.scroll_tools(-30.0, 520.0);
    assert_eq!(editor.tools_scroll, 0.0);
    editor.scroll_tools(15.0, 630.0);
    assert_eq!(editor.tools_scroll, 0.0);

    editor.load(Some(&image));
    editor.set_flash("copied");
    assert!(editor.status_text().contains("copied"));
    editor.flash_until = Some(Instant::now() - std::time::Duration::from_millis(1));
    assert!(!editor.status_text().contains("copied"));
    editor.clear_flash();

    editor.drag_begin(10.0, 60.0, 630.0, 450.0, &config);
    editor.drag_end();
    assert!(editor.dirty);
    let recorded = Rc::new(RefCell::new(Recorded::default()));
    let effects = FakeEffects(Rc::clone(&recorded));
    let failed = editor.save_as(dir.join("missing/out.png"), &config, &effects);
    assert!(!failed.ok);
    assert!(failed.error.is_some());
    assert!(editor.dirty);
    assert!(editor.working_path.is_none());
    assert!(recorded.borrow().notified.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_without_image_and_missing_editor_errors_are_stable() {
    let (dir, paths, config, mut state) = set_up("save-errors");
    let mut editor = EditorWindow::new(1, &config, &mut state);
    let recorded = Rc::new(RefCell::new(Recorded::default()));
    let effects = FakeEffects(recorded);
    let result = editor.save(&config, &effects);
    assert!(!result.ok);
    assert_eq!(result.error.as_deref(), Some("no image loaded"));
    let copy = editor.copy_image(&paths, &effects);
    assert!(!copy.ok);
    assert_eq!(copy.error.as_deref(), Some("no image loaded"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn text_popover_clicks_place_caret_and_drag_selects() {
    let (dir, _paths, mut config, mut state) = set_up("text-click");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.set_mode(ToolMode::Text);
    editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
    let popover = editor.text_popover.as_mut().unwrap();
    popover.input.set_text("hello world");
    let len = popover.input.char_count();
    for target in [0usize, 4, len] {
        editor
            .text_popover
            .as_mut()
            .unwrap()
            .input
            .set_cursor(target);
        let caret = editor.text_popover_caret_x(630.0, 450.0, target).unwrap();
        let x = if target == 0 {
            caret + 0.5
        } else if target == len {
            caret - 0.5
        } else {
            caret + 0.5
        };
        assert!(editor.text_pointer_press(x, 630.0, 450.0));
        assert_eq!(editor.text_popover.as_ref().unwrap().input.cursor(), target);
    }
    editor.text_popover.as_mut().unwrap().input.set_cursor(0);
    let start = editor.text_popover_caret_x(630.0, 450.0, 1).unwrap() + 0.5;
    let end = editor.text_popover_caret_x(630.0, 450.0, 5).unwrap() + 0.5;
    editor.text_pointer_press(start, 630.0, 450.0);
    editor.text_pointer_drag(end, 630.0, 450.0);
    assert_eq!(
        editor.text_popover.as_ref().unwrap().input.selection(),
        Some((1, 5))
    );
    let _ = std::fs::remove_dir_all(dir);
}

fn arrow_stroke() -> Stroke {
    Stroke::Arrow {
        colour: "#ffffff".into(),
        width: 2.0,
        from: [0.0, 0.0],
        to: [4.0, 4.0],
    }
}

#[test]
fn image_replace_is_one_undoable_step_restoring_image_strokes_and_dirty() {
    let (dir, _paths, config, mut state) = set_up("drop-history");
    let first = fixture_png(&dir, "first.png", 40.0, 20.0);
    let second = fixture_png(&dir, "second.png", 24.0, 16.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&first));
    let saved = dir.join("first-annotated.png");
    editor.working_path = Some(saved.clone());
    editor.push_stroke(arrow_stroke());
    assert!(editor.dirty);
    assert_eq!(editor.strokes.len(), 1);
    assert_eq!(editor.redo_depth(), 0);

    editor
        .replace_image_from_paths(&[second.to_string_lossy().into_owned()])
        .unwrap();
    assert_eq!(editor.source_path.as_deref(), Some(second.as_path()));
    assert_eq!(editor.image.as_ref().unwrap().path, second);
    assert_eq!(editor.image.as_ref().unwrap().width(), 24.0);
    assert!(editor.working_path.is_none());
    assert!(!editor.in_memory);
    assert!(!editor.dirty);
    assert!(editor.strokes.is_empty());
    assert_eq!(editor.title(), "second.png");
    assert!(editor.can_undo());
    assert_eq!(editor.redo_depth(), 0);

    editor.undo();
    assert_eq!(editor.image.as_ref().unwrap().path, first);
    assert_eq!(editor.source_path.as_deref(), Some(first.as_path()));
    assert_eq!(editor.working_path.as_deref(), Some(saved.as_path()));
    assert_eq!(editor.title(), "first.png");
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    assert_eq!(editor.redo_depth(), 1);

    editor.undo();
    assert!(editor.strokes.is_empty());
    assert!(!editor.dirty);
    assert_eq!(editor.redo_depth(), 2);
    assert!(!editor.can_undo());

    editor.redo();
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    assert_eq!(editor.image.as_ref().unwrap().path, first);
    editor.redo();
    assert_eq!(editor.image.as_ref().unwrap().path, second);
    assert!(editor.working_path.is_none());
    assert!(editor.strokes.is_empty());
    assert!(!editor.dirty);
    assert_eq!(editor.title(), "second.png");
    assert_eq!(editor.redo_depth(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn image_replace_undo_restores_an_in_memory_pasted_document() {
    let (dir, _paths, config, mut state) = set_up("drop-from-memory");
    let image = fixture_png(&dir, "dropped.png", 24.0, 16.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    let surface = HeadlessSurface::render(RenderTarget::new(12.0, 8.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 12.0, 8.0),
            Paint::from_rgb8(20, 40, 60, 1.0),
        );
    })
    .unwrap();
    editor.load_pasted_image(surface, "pasted-image.png");
    editor.push_stroke(arrow_stroke());
    assert!(editor.in_memory);
    assert!(editor.dirty);

    editor
        .replace_image_from_paths(&[image.to_string_lossy().into_owned()])
        .unwrap();
    assert!(!editor.in_memory);
    assert_eq!(editor.source_path.as_deref(), Some(image.as_path()));
    assert!(!editor.dirty);
    assert!(editor.strokes.is_empty());

    editor.undo();
    assert!(editor.in_memory);
    assert!(editor.source_path.is_none());
    assert!(editor.working_path.is_none());
    assert_eq!(editor.title(), "pasted-image.png");
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    assert_eq!(editor.image.as_ref().unwrap().width(), 12.0);

    editor.redo();
    assert!(!editor.in_memory);
    assert_eq!(editor.source_path.as_deref(), Some(image.as_path()));
    assert!(!editor.dirty);
    assert!(editor.strokes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn non_image_and_missing_drops_are_refused_without_changing_the_document() {
    let (dir, _paths, config, mut state) = set_up("drop-refused");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let text = dir.join("note.txt");
    std::fs::write(&text, b"not an image").unwrap();
    let missing = dir.join("absent.png");
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.push_stroke(arrow_stroke());
    let before_strokes = editor.strokes.len();

    let refused = editor
        .replace_image_from_paths(&[text.to_string_lossy().into_owned()])
        .unwrap_err();
    assert!(refused.contains("not an image"), "{refused}");
    let missing_error = editor
        .replace_image_from_paths(&[missing.to_string_lossy().into_owned()])
        .unwrap_err();
    assert!(missing_error.contains("file not found"), "{missing_error}");
    let empty_error = editor.replace_image_from_paths(&[]).unwrap_err();
    assert!(empty_error.contains("not an image"), "{empty_error}");

    assert_eq!(editor.image.as_ref().unwrap().path, image);
    assert_eq!(editor.source_path.as_deref(), Some(image.as_path()));
    assert_eq!(editor.strokes.len(), before_strokes);
    assert!(editor.dirty);
    assert_eq!(editor.redo_depth(), 0);
    assert!(editor.can_undo());
    assert_eq!(editor.title(), "shot.png");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn drag_source_path_is_offered_only_for_file_backed_documents() {
    let (dir, _paths, config, mut state) = set_up("drag-source-path");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    assert!(editor.drag_source_path().is_none());
    editor.load(Some(&image));
    assert_eq!(editor.drag_source_path().as_deref(), Some(image.as_path()));
    let working = dir.join("shot-annotated.png");
    editor.working_path = Some(working.clone());
    assert_eq!(
        editor.drag_source_path().as_deref(),
        Some(working.as_path())
    );
    let icon = editor.drag_icon().unwrap();
    assert_eq!((icon.width(), icon.height()), (42, 42));
    let surface = HeadlessSurface::render(RenderTarget::new(10.0, 6.0, 1.0), |_| {}).unwrap();
    editor.load_pasted_image(surface, "pasted.png");
    assert!(editor.drag_source_path().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn snapshot_payload_roundtrips_image_replacement_history() {
    let (dir, _paths, config, mut state) = set_up("drop-payload");
    let first = fixture_png(&dir, "first.png", 40.0, 20.0);
    let second = fixture_png(&dir, "second.png", 24.0, 16.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&first));
    editor.push_stroke(arrow_stroke());
    editor
        .replace_image_from_paths(&[second.to_string_lossy().into_owned()])
        .unwrap();
    let payload = editor.snapshot_payload(&config);
    assert!(
        payload
            .undo_steps
            .iter()
            .any(|step| matches!(step, AnnotateHistoryEntry::Image { .. }))
    );
    let json = serde_json::to_value(payload.to_value()).unwrap();
    let loaded: AnnotateWindowPayload = serde_json::from_value(json).unwrap();
    assert!(loaded.is_valid());
    let mut restored = EditorWindow::new(2, &config, &mut state);
    restored.load(Some(&second));
    restored.restore_snapshot(&loaded, 630.0);
    assert_eq!(restored.strokes.len(), 0);
    assert!(!restored.dirty);
    assert!(restored.can_undo());
    restored.undo();
    assert_eq!(restored.image.as_ref().unwrap().path, first);
    assert_eq!(restored.strokes.len(), 1);
    assert!(restored.dirty);
    restored.redo();
    assert_eq!(restored.image.as_ref().unwrap().path, second);
    assert!(restored.strokes.is_empty());
    assert!(!restored.dirty);
    assert_eq!(restored.redo_depth(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn clicking_active_tool_and_escape_enter_cursor_mode_after_popovers() {
    use crate::layout::ids;

    let (dir, _paths, mut config, mut state) = set_up("cursor-mode");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    assert_eq!(editor.mode, ToolMode::Freehand);

    editor.click_control(ids::FREEHAND, &mut config, &mut state);
    assert_eq!(editor.mode, ToolMode::Cursor);
    editor.click_control(ids::FREEHAND, &mut config, &mut state);
    assert_eq!(editor.mode, ToolMode::Freehand);
    editor.click_control(ids::ARROW, &mut config, &mut state);
    assert_eq!(editor.mode, ToolMode::Arrow);
    editor.click_control(ids::ARROW, &mut config, &mut state);
    assert_eq!(editor.mode, ToolMode::Cursor);
    editor.click_control(ids::TEXT, &mut config, &mut state);
    assert_eq!(editor.mode, ToolMode::Text);
    editor.click_control(ids::TEXT, &mut config, &mut state);
    assert_eq!(editor.mode, ToolMode::Cursor);

    // Escape closes an open popover first and keeps the selected tool.
    editor.set_mode(ToolMode::Arrow);
    editor.click_control(ids::COLOUR_WELL, &mut config, &mut state);
    assert!(editor.colour_popover_open);
    editor.key_down(Key::Escape, Modifiers::default(), &mut config);
    assert!(!editor.colour_popover_open);
    assert_eq!(editor.mode, ToolMode::Arrow);
    editor.key_down(Key::Escape, Modifiers::default(), &mut config);
    assert_eq!(editor.mode, ToolMode::Cursor);

    // A text popover cancels first too; the next Escape enters cursor mode.
    editor.set_mode(ToolMode::Text);
    editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
    assert!(editor.text_popover.is_some());
    editor.key_down(Key::Escape, Modifiers::default(), &mut config);
    assert!(editor.text_popover.is_none());
    assert_eq!(editor.mode, ToolMode::Text);
    editor.key_down(Key::Escape, Modifiers::default(), &mut config);
    assert_eq!(editor.mode, ToolMode::Cursor);

    let payload = editor.snapshot_payload(&config);
    assert_eq!(payload.mode, "cursor");
    assert_eq!(ToolMode::parse(&payload.mode), Some(ToolMode::Cursor));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn status_segments_put_the_filename_first_then_zoom_and_state() {
    use crate::layout::ids;

    let (dir, _paths, mut config, mut state) = set_up("status-segments");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    let (name, details) = editor.status_segments();
    assert_eq!(name.as_deref(), Some("shot.png"));
    assert_eq!(details, vec!["100%".to_string()]);
    editor.push_stroke(arrow_stroke());
    let (_, details) = editor.status_segments();
    assert_eq!(details, vec!["100%".to_string(), "unsaved".to_string()]);
    editor.set_flash("copied");
    let (_, details) = editor.status_segments();
    assert_eq!(
        details,
        vec![
            "100%".to_string(),
            "unsaved".to_string(),
            "copied".to_string()
        ]
    );
    editor.clear_flash();

    let bar = editor.status_bar_layout(630.0, 450.0);
    let name_span = bar.name;
    assert_eq!(bar.label, "shot.png");
    assert_eq!(
        name_span,
        tinshell_draw::Rect::new(10.0, 428.0, name_span.width, 16.0)
    );
    assert_eq!(bar.separators[0].x, name_span.right());
    assert_eq!(bar.details[0].rect.x, bar.separators[0].right());
    assert_eq!(bar.details[0].text, "100%");

    let name_rect = editor.status_name_rect(630.0, 450.0).unwrap();
    let point = tinshell_draw::Point::new(name_rect.x + 1.0, name_rect.y + 2.0);
    let map = editor.hit_map(630.0, 450.0);
    assert_eq!(map.hit(point), Some(ids::STATUS_NAME));
    let status_point = tinshell_draw::Point::new(620.0, name_rect.y + 2.0);
    assert_eq!(map.hit(status_point), Some(ids::STATUS));
    editor.pointer_move(point.x, point.y, 630.0, 450.0);
    assert_eq!(editor.hovered, Some(ids::STATUS_NAME));
    assert_eq!(
        editor.click_control(ids::STATUS_NAME, &mut config, &mut state),
        EditorAction::PickFile
    );
    assert_eq!(
        editor.click_control(ids::STATUS, &mut config, &mut state),
        EditorAction::None
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cursor_mode_canvas_drag_draws_no_stroke() {
    let (dir, _paths, config, mut state) = set_up("cursor-draw");
    let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&image));
    editor.set_mode(ToolMode::Cursor);
    editor.drag_begin(300.0, 200.0, 630.0, 450.0, &config);
    editor.drag_update(30.0, 10.0, 630.0, 450.0);
    editor.drag_end();
    assert!(editor.strokes.is_empty());
    assert!(!editor.dirty);
    assert!(!editor.can_undo());
    let _ = std::fs::remove_dir_all(dir);
}

fn blue_arrow() -> Stroke {
    Stroke::Arrow {
        colour: "#0000ff".into(),
        width: 20.0,
        from: [0.0, 2.0],
        to: [4.0, 2.0],
    }
}

#[test]
fn gif_document_saves_animated_gif_with_strokes_on_every_frame() {
    let (dir, _paths, config, mut state) = set_up("gif-save");
    let gif = fixture_gif(
        &dir,
        "loop.gif",
        &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)],
        Some(0),
    );
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&gif));
    let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
    assert_eq!(animation.frames.len(), 2);
    assert_eq!(animation.loop_count, Some(0));
    assert_eq!(editor.title(), "loop.gif");
    editor.push_stroke(blue_arrow());
    assert!(editor.dirty);

    let recorded = Rc::new(RefCell::new(Recorded::default()));
    let effects = FakeEffects(Rc::clone(&recorded));
    let saved = editor.save(&config, &effects);
    assert!(saved.ok, "{:?}", saved.error);
    let out = dir.join("loop-annotated.gif");
    assert_eq!(saved.path.as_deref(), Some(out.as_path()));
    assert_eq!(editor.working_path.as_deref(), Some(out.as_path()));
    assert!(!editor.dirty);
    let bytes = std::fs::read(&out).unwrap();
    assert!(crate::animation::is_gif_bytes(&bytes));
    let decoded = tinshell_media::animated::decode_gif(&bytes).unwrap();
    assert_eq!(decoded.frames.len(), 2);
    assert_eq!(decoded.loop_count, Some(0));
    assert_eq!(decoded.frames[0].delay_ms, 100);
    assert_eq!(decoded.frames[1].delay_ms, 200);
    for frame in &decoded.frames {
        let [r, g, b, a] = frame.pixel(2, 2);
        assert!(b > 180 && r < 80 && g < 80 && a == 255, "{r},{g},{b},{a}");
    }
    assert_eq!(recorded.borrow().notified, vec![out.clone()]);

    // Save-as .png produces a static first-frame PNG.
    let png_path = dir.join("still.png");
    let saved_png = editor.save_as(png_path.clone(), &config, &effects);
    assert!(saved_png.ok, "{:?}", saved_png.error);
    let png = std::fs::read(&png_path).unwrap();
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    assert_eq!(editor.working_path.as_deref(), Some(png_path.as_path()));
    assert_eq!(editor.title(), "still.png");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gif_copy_writes_an_animated_gif_with_image_gif_mime() {
    let (dir, paths, config, mut state) = set_up("gif-copy");
    let gif = fixture_gif(
        &dir,
        "loop.gif",
        &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)],
        Some(0),
    );
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&gif));
    editor.push_stroke(blue_arrow());
    let recorded = Rc::new(RefCell::new(Recorded::default()));
    let effects = FakeEffects(Rc::clone(&recorded));
    let copied = editor.copy_image(&paths, &effects);
    assert!(copied.ok, "{:?}", copied.error);
    let scratch = paths.runtime_home.join("annotate-copy.gif");
    assert_eq!(recorded.borrow().copied_images, vec![scratch.clone()]);
    assert_eq!(recorded.borrow().copied_mimes, vec!["image/gif"]);
    let bytes = std::fs::read(&scratch).unwrap();
    let decoded = tinshell_media::animated::decode_gif(&bytes).unwrap();
    assert_eq!(decoded.frames.len(), 2);
    assert_eq!(decoded.loop_count, Some(0));
    for frame in &decoded.frames {
        let [r, g, b, _] = frame.pixel(2, 2);
        assert!(b > 180 && r < 80 && g < 80, "{r},{g},{b}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gif_drop_history_undo_redo_keeps_animation_with_the_image() {
    let (dir, _paths, config, mut state) = set_up("gif-drop");
    let png = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let gif = fixture_gif(
        &dir,
        "loop.gif",
        &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)],
        Some(0),
    );
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&png));
    editor.push_stroke(arrow_stroke());
    assert!(editor.image.as_ref().unwrap().animation.is_none());
    editor
        .replace_image_from_paths(&[gif.to_string_lossy().into_owned()])
        .unwrap();
    let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
    assert_eq!(animation.frames.len(), 2);
    assert_eq!(animation.loop_count, Some(0));
    editor.undo();
    assert_eq!(editor.image.as_ref().unwrap().path, png);
    assert!(editor.image.as_ref().unwrap().animation.is_none());
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    editor.redo();
    assert_eq!(editor.image.as_ref().unwrap().path, gif);
    let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
    assert_eq!(animation.frames.len(), 2);
    assert!(editor.strokes.is_empty());
    assert!(!editor.dirty);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_as_gif_from_a_still_source_writes_a_valid_single_frame_gif() {
    let (dir, _paths, config, mut state) = set_up("gif-from-png");
    let png = fixture_png(&dir, "shot.png", 40.0, 20.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&png));
    editor.push_stroke(arrow_stroke());
    let recorded = Rc::new(RefCell::new(Recorded::default()));
    let effects = FakeEffects(recorded);
    let out = dir.join("converted.gif");
    let saved = editor.save_as(out.clone(), &config, &effects);
    assert!(saved.ok, "{:?}", saved.error);
    let bytes = std::fs::read(&out).unwrap();
    assert!(crate::animation::is_gif_bytes(&bytes));
    let decoded = tinshell_media::animated::decode_gif(&bytes).unwrap();
    assert_eq!(decoded.frames.len(), 1);
    assert_eq!(decoded.loop_count, None);
    assert_eq!((decoded.width, decoded.height), (40, 20));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn chosen_tool_width_scales_with_image_dimensions_for_every_stroke_type() {
    let (dir, _paths, mut config, mut state) = set_up("relative-widths");
    let small = fixture_png(&dir, "small.png", 108.0, 108.0);
    let large = fixture_png(&dir, "large.png", 1080.0, 1080.0);
    let small_widths = draw_each_tool_width(&small, &mut config, &mut state);
    let large_widths = draw_each_tool_width(&large, &mut config, &mut state);
    assert_eq!(small_widths.len(), 7);
    assert_eq!(large_widths.len(), 7);
    for width in &small_widths {
        assert!(
            (width - 0.9).abs() < 1e-9,
            "108px image width {width} should be 0.9"
        );
    }
    for width in &large_widths {
        assert!(
            (width - 9.0).abs() < 1e-9,
            "1080px image width {width} should be 9.0"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restored_payload_keeps_scaled_and_legacy_stroke_widths_unchanged() {
    let (dir, _paths, config, mut state) = set_up("relative-roundtrip");
    let small = fixture_png(&dir, "small.png", 108.0, 108.0);
    let mut editor = EditorWindow::new(1, &config, &mut state);
    editor.load(Some(&small));
    drag_horizontal_line(&mut editor, &config);
    assert!((stroke_width_of(&editor.strokes[0]) - 0.9).abs() < 1e-9);
    let payload = editor.snapshot_payload(&config);
    assert!(payload.validate().is_ok());
    let encoded = serde_json::to_string(&payload).unwrap();
    let parsed: AnnotateWindowPayload = serde_json::from_str(&encoded).unwrap();
    assert_eq!(parsed.strokes, payload.strokes);
    let before = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
    let mut restored = EditorWindow::new(2, &config, &mut state);
    restored.load(Some(&small));
    restored.restore_snapshot(&parsed, 630.0);
    assert_eq!(restored.strokes, editor.strokes);
    assert!((stroke_width_of(&restored.strokes[0]) - 0.9).abs() < 1e-9);
    let after = restored.render_png(630.0, 450.0, 1.0, &config).unwrap();
    assert_eq!(before, after);

    let mut legacy = payload.clone();
    legacy.strokes = vec![Stroke::Freehand {
        colour: "#ff0000".into(),
        width: 9.0,
        points: vec![[10.0, 10.0], [80.0, 80.0]],
        highlighter: false,
    }];
    assert!(legacy.validate().is_ok());
    let mut legacy_editor = EditorWindow::new(3, &config, &mut state);
    legacy_editor.load(Some(&small));
    legacy_editor.restore_snapshot(&legacy, 630.0);
    assert!((stroke_width_of(&legacy_editor.strokes[0]) - 9.0).abs() < 1e-9);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn exported_and_copied_strokes_scale_thickness_with_image_size() {
    let (dir, paths, config, mut state) = set_up("relative-export");
    let small = fixture_png(&dir, "small.png", 108.0, 108.0);
    let large = fixture_png(&dir, "large.png", 1080.0, 1080.0);
    let recorded = Rc::new(RefCell::new(Recorded::default()));
    let effects = FakeEffects(Rc::clone(&recorded));
    let mut thicknesses = Vec::new();
    for (name, path, side) in [("small", &small, 108), ("large", &large, 1080)] {
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(path));
        drag_horizontal_line(&mut editor, &config);
        let saved = editor.save(&config, &effects);
        assert!(saved.ok, "{:?}", saved.error);
        let out = dir.join(format!("{name}-annotated.png"));
        assert_eq!(saved.path.as_deref(), Some(out.as_path()));
        let surface = crate::export::load_image(&out).unwrap();
        assert_eq!((surface.width(), surface.height()), (side, side));
        let saved_ink = column_ink_coverage(&surface, side / 2, 0, side);

        let copied = editor.copy_image(&paths, &effects);
        assert!(copied.ok, "{:?}", copied.error);
        let scratch = paths.runtime_home.join("annotate-copy.png");
        let copied_surface = crate::export::load_image(&scratch).unwrap();
        let copied_ink = column_ink_coverage(&copied_surface, side / 2, 0, side);
        assert!(
            (saved_ink - copied_ink).abs() < 0.05,
            "copy ink {copied_ink} should match saved ink {saved_ink}"
        );
        thicknesses.push(saved_ink);
    }
    assert!(
        (thicknesses[0] - 0.9).abs() < 0.15,
        "small export thickness {}",
        thicknesses[0]
    );
    assert!(
        (thicknesses[1] - 9.0).abs() < 0.5,
        "large export thickness {}",
        thicknesses[1]
    );
    assert!(
        (thicknesses[1] / thicknesses[0] - 10.0).abs() < 0.5,
        "export thickness ratio {}",
        thicknesses[1] / thicknesses[0]
    );
    let _ = std::fs::remove_dir_all(dir);
}
