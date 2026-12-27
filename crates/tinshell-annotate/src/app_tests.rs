use super::*;
use crate::clipboard::{FakeImageClipboard, PastedImage};
use crate::test_support::scratch;
use crate::tools::Stroke;
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

struct FakeHypr {
    monitors: Option<String>,
    eval_error: Option<String>,
    codes: RefCell<Vec<String>>,
}

impl HyprSource for FakeHypr {
    fn monitors_json(&self) -> Option<String> {
        self.monitors.clone()
    }

    fn eval_rule(&self, code: &str) -> Result<(), String> {
        self.codes.borrow_mut().push(code.to_string());
        match &self.eval_error {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }
}

#[derive(Default)]
struct Recorded {
    notified: Vec<PathBuf>,
    copied_images: Vec<PathBuf>,
    copied_texts: Vec<String>,
}

struct FakeEffects(Arc<Mutex<Recorded>>);

impl SideEffects for FakeEffects {
    fn notify_saved(&self, path: &Path) {
        self.0.lock().unwrap().notified.push(path.to_path_buf());
    }

    fn copy_image_file(&self, path: &Path) {
        self.0
            .lock()
            .unwrap()
            .copied_images
            .push(path.to_path_buf());
    }

    fn copy_text(&self, text: &str) {
        self.0.lock().unwrap().copied_texts.push(text.to_string());
    }
}

fn env(dir: &Path) -> AppEnv {
    std::fs::create_dir_all(dir.join("runtime")).unwrap();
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
        );
    AppEnv {
        identity: tinshell_app::AppIdentity::development("annotate", "annotate"),
        paths: Paths::resolve(&map).unwrap(),
    }
}

fn fixture(dir: &Path, name: &str) -> PathBuf {
    let bytes = tinshell_ui::HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(24.0, 12.0, 1.0),
        |canvas| {
            canvas.fill_rect(
                tinshell_draw::Rect::new(0.0, 0.0, 24.0, 12.0),
                tinshell_draw::Paint::from_rgb8(10, 20, 30, 1.0),
            );
        },
    )
    .unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn gif_bytes_with(width: u32, height: u32, frames: &[([u8; 4], u32)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        for (colour, delay_ms) in frames {
            let image = image::RgbaImage::from_pixel(width, height, image::Rgba(*colour));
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
    bytes
}

fn fixture_gif(dir: &Path, name: &str) -> PathBuf {
    let bytes = gif_bytes_with(4, 4, &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)]);
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn monitor_json() -> String {
    r#"[{"x":0,"y":0,"width":1920,"height":1080,"scale":1,"transform":0,"focused":true}]"#
        .to_string()
}

#[test]
fn open_queues_placement_and_presents_with_cascade_rule() {
    let dir = scratch("app", "placement");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    assert_eq!(app.pending_placements(), 1);
    assert!(!app.editor(id).unwrap().is_presented());
    let hypr = FakeHypr {
        monitors: Some(monitor_json()),
        eval_error: None,
        codes: RefCell::new(Vec::new()),
    };
    app.place_pending(&hypr);
    assert_eq!(app.pending_placements(), 0);
    assert!(app.editor(id).unwrap().is_presented());
    let codes = hypr.codes.borrow();
    assert_eq!(codes.len(), 1);
    assert!(codes[0].contains("annotate-cascade-0-"));
    assert!(codes[0].contains("class = [[^(io\\.Astal\\.annotate\\.v2dev\\.annotate)$]]"));
    assert!(codes[0].contains("size = { 630, 450 }"));
    assert!(codes[0].contains("move = { 645, 315 }"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closed_editor_is_skipped_before_presentation() {
    let dir = scratch("app", "race");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let image = fixture(&dir, "shot.png");
    let first = app.open_resolved(&image);
    assert!(app.close_editor(first));
    assert_eq!(app.editor_count(), 0);
    assert_eq!(app.pending_placements(), 0);
    let hypr = FakeHypr {
        monitors: Some(monitor_json()),
        eval_error: None,
        codes: RefCell::new(Vec::new()),
    };
    app.place_pending(&hypr);
    assert!(hypr.codes.borrow().is_empty());

    let one = app.open_resolved(&image);
    let two = app.open_resolved(&image);
    assert_eq!(app.pending_placements(), 2);
    assert!(!app.close_editor(one));
    app.place_pending(&hypr);
    assert_eq!(hypr.codes.borrow().len(), 1);
    assert!(hypr.codes.borrow()[0].contains("annotate-cascade-1-"));
    assert!(!app.editor(one).is_some_and(|editor| editor.is_presented()));
    assert!(app.editor(two).unwrap().is_presented());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn placement_fallbacks_present_without_monitors_and_log_rule_failure() {
    let dir = scratch("app", "fallback");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let no_monitors = FakeHypr {
        monitors: None,
        eval_error: None,
        codes: RefCell::new(Vec::new()),
    };
    app.place_pending(&no_monitors);
    assert!(app.editor(id).unwrap().is_presented());
    assert!(no_monitors.codes.borrow().is_empty());

    let rejected = app.open_resolved(&image);
    let failing = FakeHypr {
        monitors: Some(monitor_json()),
        eval_error: Some("rule rejected".to_string()),
        codes: RefCell::new(Vec::new()),
    };
    app.place_pending(&failing);
    assert!(app.editor(rejected).unwrap().is_presented());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closing_the_last_editor_resets_the_cascade_origin_and_unmount_clears_state() {
    let dir = scratch("app", "reset");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let image = fixture(&dir, "shot.png");
    let first = app.open_resolved(&image);
    let _ = first;
    app.close_editors();
    let second = app.open_resolved(&image);
    let hypr = FakeHypr {
        monitors: Some(monitor_json()),
        eval_error: None,
        codes: RefCell::new(Vec::new()),
    };
    app.place_pending(&hypr);
    assert!(hypr.codes.borrow()[0].contains("annotate-cascade-0-"));
    assert!(app.editor(second).is_some());
    app.mount_lazy().unwrap();
    settle_loading(&mut app);
    app.unmount_lazy();
    assert_eq!(app.editor_count(), 0);
    assert_eq!(app.pending_placements(), 0);
    let spec = AnnotateApp::lazy_spec();
    assert_eq!(spec.name, "annotate");
    assert_eq!(spec.grace_ms, tinshell_app::DEFAULT_GRACE_MS);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn app_control_helpers_record_colour_save_copy_and_refuse_bad_targets() {
    let dir = scratch("app", "helpers");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    app.click_control(id, crate::layout::ids::WIDTH);
    assert!(app.editor(id).unwrap().width_popover_open);
    assert!(app.apply_custom_colour(id, "#abcdef"));
    assert_eq!(app.editor(id).unwrap().colour, "#abcdef");
    assert!(!app.apply_custom_colour(999, "#abcdef"));
    assert!(
        app.save_newest(&FakeEffects(Arc::clone(&recorded)))
            .is_some()
    );
    let paths = app.env.paths.clone();
    assert!(
        app.copy_newest(&paths, &FakeEffects(Arc::clone(&recorded)))
            .is_some()
    );
    assert_eq!(recorded.lock().unwrap().copied_images.len(), 1);
    let missing = dir.join("missing.png");
    assert!(
        app.open_editor(Some(&missing.to_string_lossy()), Some(&dir))
            .is_err()
    );
    assert_eq!(app.editor_count(), 1);
    assert!(
        app.save_newest(&FakeEffects(Arc::clone(&recorded)))
            .is_some()
    );
    app.close_editors();
    assert!(
        app.save_newest(&FakeEffects(Arc::clone(&recorded)))
            .is_none()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cold_start_refusal_logs_and_mounts_nothing_while_unknown_actions_open_empty() {
    let dir = scratch("app", "cold");
    let base = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let env = base.env.clone();
    let missing = dir.join("missing.png");
    let refused = AnnotateApp::mount(
        env.clone(),
        &["open".to_string(), missing.to_string_lossy().into_owned()],
    )
    .unwrap();
    assert_eq!(refused.editor_count(), 0);
    let other = AnnotateApp::mount(env, &["something".to_string()]).unwrap();
    assert_eq!(other.editor_count(), 1);
    assert!(other.newest().unwrap().image.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closing_the_last_editor_signals_unload_and_windows_render() {
    let dir = scratch("app", "window-app");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let id = app.open_empty();
    let bindings = app.window_bindings();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].key, format!("annotate-{id}"));
    let surface = app.render_window(&bindings[0].key, 630, 450, 1.0).unwrap();
    assert!(surface.width() > 0 && surface.height() > 0);
    assert!(app.close_editor(id));
    assert!(app.take_unload_request());
    assert!(!app.take_unload_request());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn configure_resize_updates_editor_geometry_render_and_hit_testing() {
    let dir = scratch("app", "editor-configure");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    let initial_spec = app.window_bindings()[0].spec.clone();
    app.window_event(
        &key,
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 820,
            height: 560,
        },
    );
    assert_eq!(
        app.editor(id).unwrap().mapped_size(&app.config),
        (820.0, 560.0)
    );
    assert_eq!(app.window_bindings()[0].spec, initial_spec);
    let surface = app.render_window(&key, 820, 560, 1.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (820, 560));
    let body = app.editor(id).unwrap().layout(820.0, 560.0).body;
    assert_eq!(body.width, 820.0);
    let (bx, by) = center(body);
    app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), bx, by));
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
    let save = header_rect(&app, id, crate::layout::ids::SAVE);
    let (sx, sy) = center(save);
    app.window_event(&key, &pointer(PointerKind::Press(0x110), sx, sy));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), sx, sy));
    assert_eq!(recorded.lock().unwrap().notified.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

fn pointer(kind: PointerKind, x: f64, y: f64) -> WindowEvent {
    WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    }
}

fn key_event(utf8: &str, keysym: Option<u32>) -> WindowEvent {
    WindowEvent::Key {
        window: tinshell_app::WindowId(1),
        keycode: 0,
        keysym,
        utf8: Some(utf8.to_string()),
        pressed: true,
        modifiers: tinshell_app::KeyModifiers::default(),
    }
}

fn center(rect: tinshell_draw::Rect) -> (f64, f64) {
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn header_rect(app: &AnnotateApp, id: u64, target: tinshell_ui::WidgetId) -> tinshell_draw::Rect {
    let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
    let layout = app.editor(id).unwrap().layout(width, height);
    layout
        .header
        .leading
        .iter()
        .chain(layout.header.trailing.iter())
        .find(|placement| placement.id == target)
        .map(|placement| placement.rect)
        .unwrap()
}

#[test]
fn pressing_and_holding_tool_paints_no_rectangular_fill_and_release_selects_blue() {
    let dir = scratch("app", "tool-press-flat");
    let mut app = test_app(&dir);
    let id = app.open_empty();
    let key = format!("annotate-{id}");
    let arrow = header_rect(&app, id, ids::ARROW);
    let (ax, ay) = center(arrow);
    let pixel = |surface: &ImageSurface, x: i32, y: i32| {
        let stride = surface.stride() as usize;
        let mut out = (0u8, 0u8, 0u8, 0u8);
        let _ = surface.with_data(|data| {
            let offset = y as usize * stride + x as usize * 4;
            out = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
        });
        out
    };
    let blue_pixels = |surface: &ImageSurface| -> usize {
        let mut count = 0;
        for y in arrow.y as i32..arrow.bottom() as i32 {
            for x in arrow.x as i32..arrow.right() as i32 {
                let (r, g, b, a) = pixel(surface, x, y);
                if a > 0 && b > r.saturating_add(20) && b > g {
                    count += 1;
                }
            }
        }
        count
    };

    app.window_event(&key, &pointer(PointerKind::Press(0x110), ax, ay));
    assert_eq!(app.editor(id).unwrap().pressed, Some(ids::ARROW));
    assert_eq!(app.editor(id).unwrap().mode, ToolMode::Freehand);
    let held = app.render_window(&key, 630, 450, 1.0).unwrap();
    let card = pixel(&held, 300, 200);
    assert_eq!(
        pixel(&held, (arrow.x + 3.0) as i32, (arrow.y + 3.0) as i32),
        card,
        "held unselected tool paints no rectangular pressed fill"
    );
    assert_eq!(blue_pixels(&held), 0);

    app.window_event(&key, &pointer(PointerKind::Release(0x110), ax, ay));
    assert_eq!(app.editor(id).unwrap().mode, ToolMode::Arrow);
    assert!(app.editor(id).unwrap().pressed.is_none());
    let selected = app.render_window(&key, 630, 450, 1.0).unwrap();
    assert_eq!(
        pixel(&selected, (arrow.x + 3.0) as i32, (arrow.y + 3.0) as i32),
        pixel(&selected, 300, 200),
        "selected tool paints no rectangular highlight fill"
    );
    assert!(blue_pixels(&selected) > 20);

    app.window_event(&key, &pointer(PointerKind::Press(0x110), ax, ay));
    assert_eq!(app.editor(id).unwrap().pressed, Some(ids::ARROW));
    let held_selected = app.render_window(&key, 630, 450, 1.0).unwrap();
    assert_eq!(
        pixel(
            &held_selected,
            (arrow.x + 3.0) as i32,
            (arrow.y + 3.0) as i32
        ),
        pixel(&held_selected, 300, 200),
        "held selected tool paints no rectangular fill"
    );
    assert!(blue_pixels(&held_selected) > 20);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pressing_and_holding_header_action_paints_no_rectangular_fill() {
    let dir = scratch("app", "action-press-flat");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    app.editor_mut(id).unwrap().push_stroke(Stroke::Rect {
        colour: "#ff0000".into(),
        width: 2.0,
        from: [0.0, 0.0],
        to: [5.0, 5.0],
        ellipse: false,
    });
    assert!(app.editor(id).unwrap().can_undo());
    let undo = header_rect(&app, id, ids::UNDO);
    let (ux, uy) = center(undo);
    let pixel = |surface: &ImageSurface, x: i32, y: i32| {
        let stride = surface.stride() as usize;
        let mut out = (0u8, 0u8, 0u8, 0u8);
        let _ = surface.with_data(|data| {
            let offset = y as usize * stride + x as usize * 4;
            out = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
        });
        out
    };
    let rest = app.render_window(&key, 630, 450, 1.0).unwrap();
    app.window_event(&key, &pointer(PointerKind::Press(0x110), ux, uy));
    assert_eq!(app.editor(id).unwrap().pressed, Some(ids::UNDO));
    let held = app.render_window(&key, 630, 450, 1.0).unwrap();
    assert_eq!(
        pixel(&held, (undo.x + 3.0) as i32, (undo.y + 3.0) as i32),
        pixel(&rest, (undo.x + 3.0) as i32, (undo.y + 3.0) as i32),
        "held action button paints no rectangular pressed fill"
    );
    assert_ne!(
        pixel(&held, (undo.x + 16.0) as i32, (undo.y + 8.0) as i32),
        pixel(&rest, (undo.x + 16.0) as i32, (undo.y + 8.0) as i32),
        "pressed action button keeps glyph glow only"
    );
    app.window_event(&key, &pointer(PointerKind::Release(0x110), ux, uy));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn header_tooltips_show_after_delay_and_clear_on_leave_press_focus_and_close() {
    let dir = scratch("app", "tooltip-hover");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    let freehand = header_rect(&app, id, ids::FREEHAND);
    let (fx, fy) = center(freehand);
    let arrow = header_rect(&app, id, ids::ARROW);
    let (ax, ay) = center(arrow);
    let backdate = |editor: &mut crate::editor::EditorWindow| {
        editor.tooltip_since = Some(
            std::time::Instant::now()
                - std::time::Duration::from_millis(crate::editor::TOOLTIP_DELAY_MS + 50),
        );
    };

    app.window_event(&key, &pointer(PointerKind::Motion, fx, fy));
    {
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.hovered, Some(ids::FREEHAND));
        assert!(editor.tooltip.is_none());
        assert!(editor.tooltip_since.is_some());
        let deadline = editor.tooltip_deadline_ms(0).unwrap();
        assert!(deadline > 0 && deadline <= crate::editor::TOOLTIP_DELAY_MS);
    }
    app.editor_mut(id).unwrap().tooltip_since = Some(std::time::Instant::now());
    app.tick(100);
    assert!(app.editor(id).unwrap().tooltip.is_none());
    let before = app.render_fingerprint();
    backdate(app.editor_mut(id).unwrap());
    app.tick(110);
    assert_eq!(app.editor(id).unwrap().tooltip, Some(ids::FREEHAND));
    assert_ne!(app.render_fingerprint(), before);

    app.window_event(&key, &pointer(PointerKind::Motion, ax, ay));
    {
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.hovered, Some(ids::ARROW));
        assert!(editor.tooltip.is_none());
        assert!(editor.tooltip_since.is_some());
    }
    app.window_event(&key, &pointer(PointerKind::Leave, ax, ay));
    {
        let editor = app.editor(id).unwrap();
        assert!(editor.hovered.is_none());
        assert!(editor.tooltip.is_none());
        assert!(editor.tooltip_since.is_none());
    }

    app.window_event(&key, &pointer(PointerKind::Motion, ax, ay));
    backdate(app.editor_mut(id).unwrap());
    app.tick(120);
    assert_eq!(app.editor(id).unwrap().tooltip, Some(ids::ARROW));
    app.window_event(&key, &pointer(PointerKind::Press(0x110), ax, ay));
    {
        let editor = app.editor(id).unwrap();
        assert!(editor.tooltip.is_none());
        assert!(editor.tooltip_since.is_none());
    }
    app.window_event(&key, &pointer(PointerKind::Release(0x110), ax, ay));
    app.tick(130);
    assert!(app.editor(id).unwrap().tooltip.is_none());

    app.window_event(&key, &pointer(PointerKind::Leave, ax, ay));
    app.window_event(&key, &pointer(PointerKind::Motion, ax, ay));
    backdate(app.editor_mut(id).unwrap());
    app.tick(140);
    assert_eq!(app.editor(id).unwrap().tooltip, Some(ids::ARROW));
    app.window_event(
        &key,
        &WindowEvent::Focus {
            window: tinshell_app::WindowId(1),
            focused: false,
        },
    );
    {
        let editor = app.editor(id).unwrap();
        assert!(editor.tooltip.is_none());
        assert!(editor.tooltip_since.is_none());
    }

    app.window_event(&key, &pointer(PointerKind::Leave, ax, ay));
    app.window_event(&key, &pointer(PointerKind::Motion, ax, ay));
    backdate(app.editor_mut(id).unwrap());
    app.tick(150);
    assert_eq!(app.editor(id).unwrap().tooltip, Some(ids::ARROW));
    app.window_event(&key, &WindowEvent::Close(tinshell_app::WindowId(1)));
    assert_eq!(app.editor_count(), 0);
    assert_eq!(app.state.closed().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_pointer_events_draw_strokes_place_text_and_run_save_copy_actions() {
    let dir = scratch("app", "live-pointer");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
    let save = header_rect(&app, id, crate::layout::ids::SAVE);
    let (sx, sy) = center(save);
    app.window_event(&key, &pointer(PointerKind::Press(0x110), sx, sy));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), sx, sy));
    assert_eq!(app.editor(id).unwrap().strokes.len(), 0);
    assert_eq!(recorded.lock().unwrap().notified.len(), 1);

    let body = app.editor(id).unwrap().layout(width, height).body;
    let (bx, by) = center(body);
    app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
    app.window_event(&key, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
    );
    let strokes = &app.editor(id).unwrap().strokes;
    assert_eq!(strokes.len(), 1);
    match &strokes[0] {
        crate::tools::Stroke::Freehand { points, .. } => assert!(points.len() >= 2),
        other => panic!("expected freehand stroke, got {other:?}"),
    }

    let copy = header_rect(&app, id, crate::layout::ids::COPY);
    let (cx, cy) = center(copy);
    app.window_event(&key, &pointer(PointerKind::Press(0x110), cx, cy));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), cx, cy));
    assert_eq!(recorded.lock().unwrap().copied_images.len(), 1);

    app.window_event(&key, &key_event("t", Some(u32::from('t'))));
    app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), bx, by));
    assert!(app.editor(id).unwrap().text_popover.is_some());
    let popover = app.editor(id).unwrap().popover_layout(width, height);
    let text_box = popover.text.unwrap().rect;
    assert_eq!(
        app.pointer_cursor(
            &key,
            text_box.x + text_box.width / 2.0,
            text_box.y + text_box.height / 2.0
        ),
        tinshell_ui::CursorRole::Text
    );
    assert_eq!(
        app.pointer_cursor(&key, 1.0, 1.0),
        tinshell_ui::CursorRole::Default
    );
    app.window_event(
        &key,
        &WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: None,
            utf8: Some("hé".to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
    );
    app.window_event(&key, &key_event("\r", Some(0xff0d)));
    assert!(matches!(
        app.editor(id).unwrap().strokes.last(),
        Some(crate::tools::Stroke::Text { text, .. }) if text == "hé"
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn text_popover_ignores_modifier_keys_and_keeps_typing_and_enter() {
    let dir = scratch("app", "text-modifiers");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
    let body = app.editor(id).unwrap().layout(width, height).body;
    let (bx, by) = center(body);
    app.window_event(&key, &key_event("t", Some(u32::from('t'))));
    app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), bx, by));
    assert!(app.editor(id).unwrap().text_popover.is_some());
    for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
        app.window_event(&key, &key_event("", Some(keysym)));
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(keysym),
                utf8: None,
                pressed: false,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
    }
    assert_eq!(
        app.editor(id)
            .unwrap()
            .text_popover
            .as_ref()
            .unwrap()
            .input
            .text(),
        ""
    );
    app.window_event(&key, &key_event("", Some(0xff51)));
    app.window_event(&key, &key_event("", Some(0xff53)));
    app.window_event(&key, &key_event("a", Some(u32::from('a'))));
    assert_eq!(
        app.editor(id)
            .unwrap()
            .text_popover
            .as_ref()
            .unwrap()
            .input
            .text(),
        "a"
    );
    app.window_event(&key, &key_event("\r", Some(0xff0d)));
    assert!(matches!(
        app.editor(id).unwrap().strokes.last(),
        Some(crate::tools::Stroke::Text { text, .. }) if text == "a"
    ));
    let _ = std::fs::remove_dir_all(dir);
}

struct SharedHypr {
    codes: Arc<Mutex<Vec<String>>>,
}

impl HyprSource for SharedHypr {
    fn monitors_json(&self) -> Option<String> {
        Some(monitor_json())
    }
    fn eval_rule(&self, code: &str) -> Result<(), String> {
        self.codes.lock().unwrap().push(code.to_string());
        Ok(())
    }
}

#[derive(Default)]
struct BridgeLog {
    eval: Vec<String>,
    dispatch: Vec<String>,
    clients: Vec<tinshell_app::session::HyprClient>,
}

struct FakePlacementBridge {
    log: Arc<Mutex<BridgeLog>>,
}

impl FakePlacementBridge {
    fn new() -> (Self, Arc<Mutex<BridgeLog>>) {
        let log = Arc::new(Mutex::new(BridgeLog::default()));
        (
            Self {
                log: Arc::clone(&log),
            },
            log,
        )
    }
}

impl HyprlandBridge for FakePlacementBridge {
    fn eval(&mut self, code: &str) -> Result<(), String> {
        self.log.lock().unwrap().eval.push(code.to_string());
        Ok(())
    }

    fn clients(&mut self) -> Result<Vec<tinshell_app::session::HyprClient>, String> {
        Ok(self.log.lock().unwrap().clients.clone())
    }

    fn dispatch(&mut self, lua: &str) -> Result<(), String> {
        self.log.lock().unwrap().dispatch.push(lua.to_string());
        Ok(())
    }
}

fn test_app(dir: &Path) -> AnnotateApp {
    let (bridge, _log) = FakePlacementBridge::new();
    let mut app = AnnotateApp::mount(env(dir), &[]).unwrap();
    app.set_hyprland_bridge(Box::new(bridge));
    app.set_workspace_context(Vec::new(), None);
    app
}

fn test_app_with_bridge(dir: &Path) -> (AnnotateApp, Arc<Mutex<BridgeLog>>) {
    let (bridge, log) = FakePlacementBridge::new();
    let mut app = AnnotateApp::mount(env(dir), &[]).unwrap();
    app.set_hyprland_bridge(Box::new(bridge));
    app.set_workspace_context(Vec::new(), None);
    (app, log)
}

fn ctrl_key(letter: &str) -> WindowEvent {
    WindowEvent::Key {
        window: tinshell_app::WindowId(1),
        keycode: 0,
        keysym: Some(u32::from(letter.chars().next().unwrap())),
        utf8: Some(letter.to_string()),
        pressed: true,
        modifiers: tinshell_app::KeyModifiers {
            ctrl: true,
            ..tinshell_app::KeyModifiers::default()
        },
    }
}

fn settle_loading(app: &mut AnnotateApp) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut now = 0u64;
    while app.editors.iter().any(|editor| editor.loading) {
        assert!(
            std::time::Instant::now() < deadline,
            "background image load did not finish"
        );
        app.tick(now);
        now = now.saturating_add(20);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn path_open_maps_loading_window_blocks_events_until_ready() {
    let dir = scratch("app", "lazy-open");
    let image = fixture(&dir, "shot.png");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let id = app
        .open_editor(Some(&image.to_string_lossy()), Some(&dir))
        .unwrap();
    assert_eq!(app.editor_count(), 1);
    let key = format!("annotate-{id}");
    assert!(
        app.window_bindings()
            .iter()
            .any(|binding| binding.key == key)
    );
    let editor = app.editor(id).unwrap();
    assert!(editor.loading);
    assert!(editor.image.is_none());
    assert_eq!(editor.status_text(), "loading");
    let surface = app.render_window(&key, 630, 450, 1.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (630, 450));
    app.window_event(&key, &key_event("h", Some(u32::from('h'))));
    assert_eq!(
        app.editor(id).unwrap().mode,
        crate::tools::ToolMode::Freehand,
        "loading ignores tool shortcuts"
    );
    assert!(app.editor(id).unwrap().loading);

    settle_loading(&mut app);
    let editor = app.editor(id).unwrap();
    assert!(!editor.loading);
    let loaded = editor.image.as_ref().expect("image loaded in background");
    assert_eq!((loaded.width(), loaded.height()), (24.0, 12.0));
    assert_eq!(editor.title(), "shot.png");
    assert!(editor.status_text().contains("shot.png"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn loading_state_ignores_all_interaction_until_content_is_ready() {
    let dir = scratch("app", "loading-block");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app
        .open_editor(Some(&image.to_string_lossy()), Some(&dir))
        .unwrap();
    let key = format!("annotate-{id}");
    let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
    let body = app.editor(id).unwrap().layout(width, height).body;
    let (bx, by) = center(body);
    let save = header_rect(&app, id, ids::SAVE);
    let (sx, sy) = center(save);
    assert!(app.editor(id).unwrap().loading);
    assert!(app.editor(id).unwrap().image.is_none());
    assert!(app.load_frame_ms.is_some());

    app.window_event(&key, &pointer(PointerKind::Motion, bx, by));
    app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
    app.window_event(&key, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
    );
    app.window_event(
        &key,
        &pointer(PointerKind::Axis { dx: 0.0, dy: 15.0 }, bx, by),
    );
    app.window_event(&key, &key_event("h", Some(u32::from('h'))));
    app.window_event(&key, &ctrl_key("z"));
    app.window_event(&key, &ctrl_key("s"));
    app.window_event(&key, &ctrl_key("c"));
    app.window_event(&key, &ctrl_key("v"));
    app.window_event(&key, &pointer(PointerKind::Press(0x110), sx, sy));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), sx, sy));
    app.window_event(
        &key,
        &WindowEvent::DndDrop {
            window: tinshell_app::WindowId(1),
            x: bx,
            y: by,
            paths: vec![image.to_string_lossy().into_owned()],
            action: tinshell_app::DragAction::Copy,
        },
    );
    {
        let editor = app.editor(id).unwrap();
        assert!(editor.loading);
        assert_eq!(editor.mode, ToolMode::Freehand);
        assert!(editor.image.is_none());
        assert!(editor.strokes.is_empty());
        assert!(editor.hovered.is_none());
        assert!(editor.pressed.is_none());
        assert!(editor.tooltip.is_none());
        assert_eq!(editor.tools_scroll, 0.0);
        assert!(editor.working_path.is_none());
        assert!(app.render_fingerprint() > 0);
    }

    settle_loading(&mut app);
    {
        let editor = app.editor(id).unwrap();
        assert!(!editor.loading);
        assert_eq!(editor.title(), "shot.png");
        assert_eq!(editor.image.as_ref().unwrap().path, image);
        assert_eq!(editor.loading_frame, 0);
        assert!(app.load_frame_ms.is_none());
    }
    app.window_event(&key, &key_event("h", Some(u32::from('h'))));
    assert_eq!(app.editor(id).unwrap().mode, ToolMode::Highlight);
    app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
    app.window_event(&key, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
    );
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_placeholders_block_interaction_until_content_and_history_apply() {
    let dir = scratch("app", "restore-loading");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    draw_stroke(&mut app, &key, 630.0, 450.0);
    app.editor_mut(id).unwrap().set_mode(ToolMode::Arrow);
    app.tick(300);
    app.unmount_lazy();

    let mut restored = test_app(&dir);
    restored.mount_lazy().unwrap();
    let restored_id = restored.editors[0].id;
    let restored_key = format!("annotate-{restored_id}");
    assert!(restored.editor(restored_id).unwrap().loading);
    assert!(restored.load_frame_ms.is_some());
    let body = restored
        .editor(restored_id)
        .unwrap()
        .layout(630.0, 450.0)
        .body;
    let (bx, by) = center(body);
    restored.window_event(&restored_key, &key_event("h", Some(u32::from('h'))));
    restored.window_event(&restored_key, &pointer(PointerKind::Press(0x110), bx, by));
    restored.window_event(&restored_key, &pointer(PointerKind::Release(0x110), bx, by));
    {
        let editor = restored.editor(restored_id).unwrap();
        assert!(editor.loading);
        assert_eq!(editor.mode, ToolMode::Freehand);
        assert!(editor.image.is_none());
        assert!(editor.strokes.is_empty());
    }
    settle_loading(&mut restored);
    {
        let editor = restored.editor(restored_id).unwrap();
        assert!(!editor.loading);
        assert_eq!(editor.image.as_ref().unwrap().path, image);
        assert_eq!(editor.strokes.len(), 1);
        assert_eq!(editor.mode, ToolMode::Arrow);
        assert!(editor.can_undo());
        assert!(editor.dirty);
        assert_eq!(editor.loading_frame, 0);
        assert!(restored.load_frame_ms.is_none());
    }
    restored.window_event(&restored_key, &key_event("h", Some(u32::from('h'))));
    assert_eq!(
        restored.editor(restored_id).unwrap().mode,
        ToolMode::Highlight
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn background_decode_failure_surfaces_an_error_and_keeps_the_window() {
    let dir = scratch("app", "lazy-failure");
    let bad = dir.join("bad.png");
    std::fs::write(&bad, b"not a png").unwrap();
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let id = app
        .open_editor(Some(&bad.to_string_lossy()), Some(&dir))
        .unwrap();
    assert!(app.editor(id).unwrap().loading);
    settle_loading(&mut app);
    let editor = app.editor(id).unwrap();
    assert!(!editor.loading);
    assert!(editor.image.is_none());
    assert!(
        editor
            .error
            .as_deref()
            .is_some_and(|error| error.starts_with("cannot load image:"))
    );
    assert!(
        editor
            .status_text()
            .starts_with("error: cannot load image:")
    );
    let key = format!("annotate-{id}");
    assert!(
        app.window_bindings()
            .iter()
            .any(|binding| binding.key == key)
    );
    assert!(app.close_editor(id));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn loading_animation_advances_on_host_deadlines() {
    let dir = scratch("app", "lazy-animation");
    let image = fixture(&dir, "shot.png");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let id = app.open_empty();
    app.pending.clear();
    let editor = app.editor_mut(id).unwrap();
    editor.begin_loading(&image);
    assert_eq!(editor.loading_frame, 0);
    app.load_frame_ms = Some(100);
    assert_eq!(app.next_deadline_ms(), Some(100));
    app.tick(99);
    assert_eq!(app.editor(id).unwrap().loading_frame, 0);
    app.tick(100);
    assert_eq!(app.editor(id).unwrap().loading_frame, 1);
    assert!(
        app.next_deadline_ms()
            .is_some_and(|deadline| deadline <= 240),
        "loading animation deadline participates in host wakeups"
    );
    app.tick(239);
    assert_eq!(app.editor(id).unwrap().loading_frame, 1);
    app.tick(240);
    assert_eq!(app.editor(id).unwrap().loading_frame, 2);
    let _ = std::fs::remove_dir_all(dir);
}

fn pasted_png(width: f64, height: f64) -> Vec<u8> {
    tinshell_ui::HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(width, height, 1.0),
        |canvas| {
            canvas.fill_rect(
                tinshell_draw::Rect::new(0.0, 0.0, width, height),
                tinshell_draw::Paint::from_rgb8(90, 120, 150, 1.0),
            );
        },
    )
    .unwrap()
}

#[test]
fn unchanged_hover_events_skip_session_snapshot_builds_and_rewrites() {
    let dir = scratch("app", "session-skip");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    app.tick(300);
    assert_eq!(app.state.windows().windows.len(), 1);
    let builds = app.session_builds.get();
    let persisted = app.state.windows();

    app.window_event(&key, &pointer(PointerKind::Motion, 300.0, 200.0));
    assert!(app.session_dirty, "hovering marks the session debounce");
    app.tick(1000);
    assert_eq!(
        app.session_builds.get(),
        builds,
        "unchanged session state is not snapshotted or serialized"
    );
    assert!(!app.session_dirty);
    assert_eq!(app.state.windows(), persisted);

    app.editor_mut(id).unwrap().push_stroke(Stroke::Arrow {
        colour: "#ffffff".into(),
        width: 2.0,
        from: [1.0, 1.0],
        to: [4.0, 4.0],
    });
    app.tick(1100);
    assert_eq!(
        app.session_builds.get(),
        builds,
        "signature detection does not snapshot the session"
    );
    assert!(app.session_dirty);
    app.tick(1300);
    assert_eq!(app.session_builds.get(), builds + 1);
    let session = app.state.windows();
    let payload = AnnotateWindowPayload::from_record(&session.windows[0]).unwrap();
    assert_eq!(payload.strokes.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ctrl_v_pastes_in_memory_image_into_empty_and_open_documents() {
    let dir = scratch("app", "paste-in-memory");
    let image = fixture(&dir, "shot.png");
    let original_bytes = std::fs::read(&image).unwrap();
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let id = app.open_resolved(&image);
    app.editor_mut(id)
        .unwrap()
        .strokes
        .push(crate::tools::Stroke::Arrow {
            colour: "#ffffff".into(),
            width: 2.0,
            from: [1.0, 1.0],
            to: [4.0, 4.0],
        });
    app.editor_mut(id).unwrap().dirty = true;
    app.clipboard = Box::new(FakeImageClipboard {
        result: Some(Ok(Some(PastedImage {
            bytes: pasted_png(18.0, 10.0),
            name: "pasted-image.png".into(),
        }))),
    });
    let key = format!("annotate-{id}");
    app.window_event(&key, &ctrl_key("v"));
    assert!(app.editor(id).unwrap().loading);
    settle_loading(&mut app);
    let editor = app.editor(id).unwrap();
    assert!(editor.in_memory);
    assert_eq!(editor.title(), "pasted-image.png");
    assert_eq!(editor.image.as_ref().unwrap().width(), 18.0);
    assert_eq!(editor.image.as_ref().unwrap().height(), 10.0);
    assert!(editor.source_path.is_none());
    assert!(editor.working_path.is_none());
    assert!(editor.strokes.is_empty());
    assert!(!editor.dirty);
    assert_eq!(std::fs::read(&image).unwrap(), original_bytes);
    let payload = editor.snapshot_payload(&app.config);
    assert!(payload.source_path.is_none());
    assert!(payload.image_path.is_none());
    assert!(payload.working_path.is_none());
    assert!(app.build_session().windows.is_empty());

    let empty = app.open_empty();
    assert!(app.editor(empty).unwrap().image.is_none());
    app.clipboard = Box::new(FakeImageClipboard {
        result: Some(Ok(Some(PastedImage {
            bytes: pasted_png(9.0, 7.0),
            name: "pasted-image.png".into(),
        }))),
    });
    let empty_key = format!("annotate-{empty}");
    app.window_event(&empty_key, &ctrl_key("v"));
    settle_loading(&mut app);
    let editor = app.editor(empty).unwrap();
    assert!(editor.in_memory);
    assert_eq!(editor.image.as_ref().unwrap().width(), 9.0);
    assert_eq!(editor.image.as_ref().unwrap().height(), 7.0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ctrl_v_keeps_document_on_missing_invalid_or_failed_clipboard() {
    let dir = scratch("app", "paste-failures");
    let image = fixture(&dir, "shot.png");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");

    app.clipboard = Box::new(FakeImageClipboard {
        result: Some(Ok(None)),
    });
    app.window_event(&key, &ctrl_key("v"));
    let editor = app.editor(id).unwrap();
    assert_eq!(editor.flash.as_deref(), Some("nothing to paste"));
    assert!(editor.image.is_some());
    assert!(!editor.in_memory);

    app.clipboard = Box::new(FakeImageClipboard {
        result: Some(Ok(Some(PastedImage {
            bytes: b"not an image".to_vec(),
            name: "bad.png".into(),
        }))),
    });
    app.window_event(&key, &ctrl_key("v"));
    assert!(app.editor(id).unwrap().loading);
    settle_loading(&mut app);
    let editor = app.editor(id).unwrap();
    assert_eq!(editor.flash.as_deref(), Some("cannot paste image"));
    assert!(editor.image.is_some());
    assert!(!editor.in_memory);
    assert!(!editor.loading);
    app.window_event(&key, &key_event("h", Some(u32::from('h'))));
    assert_eq!(app.editor(id).unwrap().mode, ToolMode::Highlight);

    app.clipboard = Box::new(FakeImageClipboard {
        result: Some(Err("development-isolation".into())),
    });
    app.window_event(&key, &ctrl_key("v"));
    let editor = app.editor(id).unwrap();
    assert_eq!(editor.flash.as_deref(), Some("paste failed"));
    assert!(editor.image.is_some());
    assert!(!editor.in_memory);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn service_hook_places_new_editors_without_a_manual_drain() {
    let dir = scratch("app", "hook-placement");
    let mut app = test_app(&dir);
    let codes = Arc::new(Mutex::new(Vec::new()));
    app.set_hypr_source(Box::new(SharedHypr {
        codes: Arc::clone(&codes),
    }));
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let first_fingerprint = app.render_fingerprint();
    assert_eq!(app.next_deadline_ms(), Some(0));
    let mut service = app.service().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        let _ = service
            .poll(Some(std::time::Duration::from_millis(5)))
            .unwrap();
        if service
            .state
            .editor(id)
            .is_some_and(|editor| editor.is_presented())
        {
            break;
        }
    }
    assert!(service.state.editor(id).unwrap().is_presented());
    assert_eq!(codes.lock().unwrap().len(), 1);
    assert_eq!(service.state.pending_placements(), 0);
    assert!(service.state.next_deadline_ms().is_some());
    assert_ne!(service.state.render_fingerprint(), first_fingerprint);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn service_loop_drives_background_image_load_deadline() {
    let dir = scratch("app", "service-load");
    let mut app = test_app(&dir);
    app.set_hypr_source(Box::new(SharedHypr {
        codes: Arc::new(Mutex::new(Vec::new())),
    }));
    let image = fixture(&dir, "shot.png");
    let id = app
        .open_editor(Some(&image.to_string_lossy()), Some(&dir))
        .unwrap();
    assert!(app.editor(id).unwrap().loading);
    let mut service = app.service().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        let _ = service
            .poll(Some(std::time::Duration::from_millis(5)))
            .unwrap();
        if service
            .state
            .editor(id)
            .is_some_and(|editor| !editor.loading)
        {
            break;
        }
    }
    let editor = service.state.editor(id).unwrap();
    assert!(!editor.loading);
    assert!(editor.image.is_some());
    assert!(editor.is_presented());
    let _ = std::fs::remove_dir_all(dir);
}

fn surface_differs(left: &ImageSurface, right: &ImageSurface) -> bool {
    if left.width() != right.width() || left.height() != right.height() {
        return true;
    }
    let stride = left.stride() as usize;
    let len = stride * left.height() as usize;
    let mut differs = false;
    let left_data = std::cell::RefCell::new(Vec::new());
    let right_data = std::cell::RefCell::new(Vec::new());
    let _ = left.with_data(|data| *left_data.borrow_mut() = data[..len].to_vec());
    let _ = right.with_data(|data| *right_data.borrow_mut() = data[..len].to_vec());
    differs |= *left_data.borrow() != *right_data.borrow();
    differs
}

fn dialog_click(app: &mut AnnotateApp, key: &str, x: f64, y: f64) {
    app.window_event(key, &pointer(PointerKind::Press(0x110), x, y));
    app.window_event(key, &pointer(PointerKind::Release(0x110), x, y));
}

fn dialog_text(app: &mut AnnotateApp, key: &str, text: &str) {
    app.window_event(
        key,
        &WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: None,
            utf8: Some(text.to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
    );
}

fn flick_pointer(dy: f64, stop: bool, timestamp_ms: u64, x: f64, y: f64) -> WindowEvent {
    WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind: PointerKind::ScrollAxis {
            dx: 0.0,
            dy,
            source: tinshell_app::AxisSource::Finger,
            stop,
            timestamp_ms,
        },
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    }
}

fn start_flick(app: &mut AnnotateApp, key: &str, base: u64, x: f64, y: f64, dy: f64) {
    app.window_event(key, &flick_pointer(dy, false, base, x, y));
    app.window_event(key, &flick_pointer(dy, false, base + 16, x, y));
    app.window_event(key, &flick_pointer(0.0, true, base + 32, x, y));
}

#[test]
fn annotate_tools_fit_without_scrolling_at_the_minimum_width() {
    let dir = scratch("app", "tools-fit");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let id = app.open_empty();
    let key = format!("annotate-{id}");
    app.window_event(
        &key,
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 520,
            height: 450,
        },
    );
    assert_eq!(crate::layout::clamp_tools_scroll(0.0, 520.0), (0.0, 0.0));
    start_flick(&mut app, &key, 100, 10.0, 60.0, 3.0);
    assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
    app.window_event(
        &key,
        &pointer(PointerKind::Axis { dx: 0.0, dy: 15.0 }, 10.0, 60.0),
    );
    assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
    start_flick(&mut app, &key, 300, 10.0, 60.0, 3.0);
    app.window_event(
        &key,
        &pointer(PointerKind::Axis { dx: 0.0, dy: 15.0 }, 10.0, 60.0),
    );
    assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
    start_flick(&mut app, &key, 700, 10.0, 60.0, 3.0);
    app.window_event(&key, &pointer(PointerKind::Press(0x110), 10.0, 60.0));
    assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
    app.window_event(&key, &pointer(PointerKind::Release(0x110), 10.0, 60.0));
    start_flick(&mut app, &key, 1_100, 10.0, 60.0, 3.0);
    app.window_event(&key, &key_event("", Some(0xfe63)));
    assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn colour_dialog_validates_hex_applies_pick_and_cancels() {
    let dir = scratch("app", "colour-dialog");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let initial = app.editor(id).unwrap().colour.clone();
    assert!(app.open_colour_dialog(id));
    let key = format!("annotate-colour-{id}");
    assert!(
        app.window_bindings()
            .iter()
            .any(|binding| binding.key == key)
    );
    let surface = app.render_window(&key, 620, 420, 1.0).unwrap();
    assert_eq!(surface.width(), 620);
    assert_eq!(surface.height(), 420);

    app.colour_dialogs[0].input.clear();
    dialog_text(&mut app, &key, "#12");
    app.window_event(
        &key,
        &WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(0xff0d),
            utf8: Some("\r".to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
    );
    assert_eq!(app.colour_dialogs.len(), 1);
    assert!(app.colour_dialogs[0].error.is_some());
    assert_eq!(app.editor(id).unwrap().colour, initial);

    app.colour_dialogs[0].input.clear();
    dialog_text(&mut app, &key, "#12AB34");
    let (_apply_x, _apply_y, cancel_x, cancel_y, _input_x, _input_y) =
        app.colour_dialogs[0].button_points();
    dialog_click(&mut app, &key, cancel_x, cancel_y);
    assert!(app.colour_dialogs.is_empty());
    assert_eq!(app.editor(id).unwrap().colour, initial);

    assert!(app.open_colour_dialog(id));
    app.colour_dialogs[0].input.clear();
    dialog_text(&mut app, &key, "#12AB34");
    let (apply_x, apply_y, _cancel_x, _cancel_y, _input_x, _input_y) =
        app.colour_dialogs[0].button_points();
    dialog_click(&mut app, &key, apply_x, apply_y);
    assert!(app.colour_dialogs.is_empty());
    assert_eq!(app.editor(id).unwrap().colour, "#12ab34");
    assert!(app.state.stored_colours().iter().any(|c| c == "#12ab34"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn colour_dialog_toolkit_plane_hue_palette_hex_and_error_states() {
    let dir = scratch("app", "colour-toolkit");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    assert!(app.open_colour_dialog(id));
    let key = format!("annotate-colour-{id}");
    let base = app.render_window(&key, 620, 420, 1.0).unwrap();
    assert_eq!((base.width(), base.height()), (620, 420));

    let (px, py) = app.colour_dialogs[0].plane_point();
    app.window_event(&key, &pointer(PointerKind::Press(0x110), px, py));
    app.window_event(&key, &pointer(PointerKind::Motion, px + 40.0, py + 30.0));
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), px + 40.0, py - 20.0),
    );
    let after_plane = app.render_window(&key, 620, 420, 1.0).unwrap();
    assert!(surface_differs(&base, &after_plane));
    let plane_hex = app.colour_dialogs[0].input.text().to_string();
    assert!(plane_hex.starts_with('#') && plane_hex.len() == 7);

    if let Some((pal_x, pal_y)) = app.colour_dialogs[0].palette_point(8) {
        dialog_click(&mut app, &key, pal_x, pal_y);
        assert_ne!(app.colour_dialogs[0].input.text(), plane_hex);
    }
    let hue = crate::dialogs::colour_hue_rect_for_test(620.0, 420.0);
    app.window_event(
        &key,
        &pointer(PointerKind::Press(0x110), hue.x + 5.0, hue.y + 10.0),
    );
    app.window_event(
        &key,
        &pointer(PointerKind::Motion, hue.x + 5.0, hue.y + hue.height - 5.0),
    );
    app.window_event(
        &key,
        &pointer(
            PointerKind::Release(0x110),
            hue.x + 5.0,
            hue.y + hue.height - 5.0,
        ),
    );
    let after_hue = app.render_window(&key, 620, 420, 1.0).unwrap();
    assert!(surface_differs(&after_plane, &after_hue));

    app.colour_dialogs[0].input.clear();
    dialog_text(&mut app, &key, "nope");
    let (select_x, select_y, _cancel_x, _cancel_y, _input_x, _input_y) =
        app.colour_dialogs[0].button_points();
    dialog_click(&mut app, &key, select_x, select_y);
    assert_eq!(app.colour_dialogs[0].error.as_deref(), Some("use #rrggbb"));
    let errored = app.render_window(&key, 620, 420, 1.0).unwrap();
    assert!(surface_differs(&base, &errored));

    app.colour_dialogs[0].input.set_text("#0f80ff");
    let (select_x, select_y, _cancel_x, _cancel_y, _input_x, _input_y) =
        app.colour_dialogs[0].button_points();
    dialog_click(&mut app, &key, select_x, select_y);
    assert!(app.colour_dialogs.is_empty());
    assert_eq!(app.editor(id).unwrap().colour, "#0f80ff");
    let _ = std::fs::remove_dir_all(dir);
}

fn draw_stroke(app: &mut AnnotateApp, key: &str, width: f64, height: f64) {
    let id = key
        .strip_prefix("annotate-")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap();
    let body = app.editor(id).unwrap().layout(width, height).body;
    let (bx, by) = center(body);
    app.window_event(key, &pointer(PointerKind::Press(0x110), bx, by));
    app.window_event(key, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
    app.window_event(
        key,
        &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
    );
}

#[test]
fn session_roundtrip_restores_multiple_editors_strokes_redo_tool_colour_width_and_titles() {
    let dir = scratch("app", "restore-roundtrip");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id1 = app.open_resolved(&image);
    let id2 = app.open_resolved(&image);
    assert_eq!(app.editor(id1).unwrap().title(), "shot.png");
    assert_eq!(app.editor(id2).unwrap().title(), "shot.png (2)");
    let key1 = format!("annotate-{id1}");
    let key2 = format!("annotate-{id2}");
    app.window_event(
        &key1,
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 520,
            height: 450,
        },
    );
    let body1 = app.editor(id1).unwrap().layout(520.0, 450.0).body;
    let (bx, by) = center(body1);
    for _ in 0..2 {
        app.window_event(&key1, &pointer(PointerKind::Press(0x110), bx, by));
        app.window_event(&key1, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
        app.window_event(
            &key1,
            &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
        );
    }
    app.window_event(&key1, &ctrl_key("z"));
    app.window_event(&key1, &key_event("a", Some(u32::from('a'))));
    assert!(app.apply_custom_colour(id1, "#123456"));
    let mut config = app.config.clone();
    app.editor_mut(id1).unwrap().set_width_live(16, &mut config);
    app.editor_mut(id1).unwrap().scroll_tools(15.0, 520.0);
    assert_eq!(app.editor(id1).unwrap().tools_scroll, 0.0);

    let body2 = app.editor(id2).unwrap().layout(630.0, 450.0).body;
    let (bx2, by2) = center(body2);
    app.window_event(&key2, &pointer(PointerKind::Press(0x110), bx2, by2));
    app.window_event(&key2, &pointer(PointerKind::Motion, bx2 + 20.0, by2 + 10.0));
    app.window_event(
        &key2,
        &pointer(PointerKind::Release(0x110), bx2 + 20.0, by2 + 10.0),
    );
    app.window_event(&key2, &key_event("h", Some(u32::from('h'))));
    assert!(app.apply_custom_colour(id2, "#abcdef"));
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let result = app
        .save_newest(&FakeEffects(Arc::clone(&recorded)))
        .unwrap();
    assert!(result.ok);
    assert!(!app.editor(id2).unwrap().dirty);
    let working = app.editor(id2).unwrap().working_path.clone().unwrap();
    assert!(working.exists());

    app.tick(300);
    let session = app.state.windows();
    assert_eq!(session.windows.len(), 2);
    assert_eq!(
        session
            .windows
            .iter()
            .map(|record| record.key.as_str())
            .collect::<Vec<_>>(),
        vec![key1.as_str(), key2.as_str()]
    );
    let payload1 = AnnotateWindowPayload::from_record(&session.windows[0]).unwrap();
    assert_eq!(payload1.strokes.len(), 1);
    assert_eq!(payload1.redo_stack.len(), 1);
    assert_eq!(payload1.mode, "arrow");
    assert_eq!(payload1.colour, "#123456");
    assert_eq!(payload1.line_width, 16.0);
    assert!(payload1.dirty);
    assert_eq!(payload1.tools_scroll, 0.0);
    let payload2 = AnnotateWindowPayload::from_record(&session.windows[1]).unwrap();
    assert_eq!(payload2.strokes.len(), 1);
    assert!(payload2.redo_stack.is_empty());
    assert_eq!(payload2.mode, "highlight");
    assert!(!payload2.dirty);
    assert_eq!(
        payload2.working_path.as_deref(),
        Some(working.to_string_lossy().as_ref())
    );
    assert_ne!(session.windows[0].title, session.windows[1].title);

    app.unmount_lazy();
    assert_eq!(app.editor_count(), 0);
    assert_eq!(app.state.windows().windows.len(), 2);

    let mut restored = test_app(&dir);
    restored.mount_lazy().unwrap();
    settle_loading(&mut restored);
    assert_eq!(restored.editor_count(), 2);
    let restored1 = restored.editor(id1).unwrap();
    assert_eq!(restored1.strokes.len(), 1);
    assert_eq!(restored1.redo_depth(), 1);
    assert!(restored1.dirty);
    assert_eq!(restored1.mode.as_str(), "arrow");
    assert_eq!(restored1.colour, "#123456");
    assert_eq!(restored1.width_live, 16);
    assert_eq!(restored1.tools_scroll, 0.0);
    assert_eq!(restored1.mapped_size(&restored.config), (520.0, 450.0));
    let restored2 = restored.editor(id2).unwrap();
    assert_eq!(restored2.strokes.len(), 1);
    assert_eq!(restored2.redo_depth(), 0);
    assert!(!restored2.dirty);
    assert_eq!(restored2.mode.as_str(), "highlight");
    assert_eq!(restored2.colour, "#abcdef");
    assert_eq!(restored2.working_path.as_deref(), Some(working.as_path()));
    assert_eq!(restored.active_key.as_deref(), Some(key2.as_str()));
    restored.editor_mut(id1).unwrap().redo();
    assert_eq!(restored.editor(id1).unwrap().strokes.len(), 2);
    assert_eq!(restored.editor(id1).unwrap().redo_depth(), 0);

    let bindings = restored.window_bindings();
    assert_eq!(
        bindings
            .iter()
            .map(|binding| binding.key.as_str())
            .collect::<Vec<_>>(),
        vec![key1.as_str(), key2.as_str()]
    );
    let titles: Vec<String> = bindings
        .iter()
        .filter_map(|binding| match &binding.spec.kind {
            tinshell_window::WindowKind::Xdg { title, .. } => Some(title.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(titles.len(), 2);
    assert_ne!(titles[0], titles[1]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn explicit_close_records_closed_stack_while_unmount_and_restart_keep_open_records() {
    let dir = scratch("app", "closed-record");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    draw_stroke(&mut app, &key, 630.0, 450.0);
    app.tick(300);
    assert_eq!(app.state.closed().len(), 0);
    assert!(app.close_editor(id));
    assert_eq!(app.state.windows().windows.len(), 0);
    let closed = app.state.closed();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].key.as_deref(), Some("annotate-1"));
    assert_eq!(closed[0].state.strokes.len(), 1);
    assert!(
        closed[0]
            .state
            .source_path
            .as_deref()
            .is_some_and(|path| path.ends_with("shot.png"))
    );
    assert!(
        closed[0]
            .geometry
            .as_ref()
            .is_some_and(|geometry| geometry.w == 630.0 && geometry.h == 450.0)
    );
    assert_eq!(app.editor_count(), 0);

    // Lazy unmount preserves open records and does not add closed entries.
    let id2 = app.open_resolved(&image);
    let key2 = format!("annotate-{id2}");
    draw_stroke(&mut app, &key2, 630.0, 450.0);
    app.tick(600);
    app.unmount_lazy();
    assert_eq!(app.editor_count(), 0);
    assert_eq!(app.state.windows().windows.len(), 1);
    assert_eq!(app.state.closed().len(), 1);

    let mut restored = test_app(&dir);
    restored.mount_lazy().unwrap();
    settle_loading(&mut restored);
    assert_eq!(restored.editor_count(), 1);
    let restored_id = restored.editors[0].id;
    assert!(restored.close_editor_with_mode(restored_id, CloseMode::Unmount));
    assert_eq!(restored.editor_count(), 0);
    assert_eq!(restored.state.windows().windows.len(), 1);
    assert_eq!(restored.state.closed().len(), 1);

    let restart_id = restored.open_resolved(&image);
    restored.tick(700);
    let open_before = restored.state.windows().windows.len();
    let _ = restored.close_editor_with_mode(restart_id, CloseMode::Restart);
    assert_eq!(restored.state.windows().windows.len(), open_before);
    assert_eq!(restored.state.closed().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_last_restores_image_strokes_history_dirty_and_saved_workspace() {
    let dir = scratch("app", "reopen-state");
    let image = fixture(&dir, "shot.png");
    let (mut app, log) = test_app_with_bridge(&dir);
    app.set_workspace_context(
        vec![
            PlacementWorkspace {
                id: 1.0,
                name: Some("one".into()),
            },
            PlacementWorkspace {
                id: 4.0,
                name: Some("4".into()),
            },
        ],
        Some(1.0),
    );
    app.output_event(&OutputEvent {
        output: OutputInfo {
            id: tinshell_app::OutputId(1),
            mode_width: 1920,
            mode_height: 1080,
            scale: 1,
            ..OutputInfo::default()
        },
        change: tinshell_app::event::OutputChange::Added,
    });
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    app.placement.set_geometry(
        key.clone(),
        WindowGeometry {
            x: 200.0,
            y: 100.0,
            w: 630.0,
            h: 450.0,
            workspace_id: Some(4.0),
            workspace_name: Some("4".into()),
            output_name: None,
            output_description: None,
        },
    );
    app.editor_mut(id)
        .unwrap()
        .push_stroke(crate::tools::Stroke::Arrow {
            colour: "#fff".into(),
            width: 2.0,
            from: [0.0, 0.0],
            to: [4.0, 4.0],
        });
    app.editor_mut(id)
        .unwrap()
        .push_stroke(crate::tools::Stroke::Freehand {
            colour: "#fff".into(),
            width: 2.0,
            points: vec![[1.0, 1.0], [2.0, 2.0]],
            highlighter: false,
        });
    app.editor_mut(id).unwrap().undo();
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
    assert_eq!(app.editor(id).unwrap().redo_depth(), 1);
    assert!(app.editor(id).unwrap().dirty);
    assert!(app.close_editor(id));
    assert_eq!(app.editor_count(), 0);
    {
        let mut captured = log.lock().unwrap();
        captured.eval.clear();
        captured.dispatch.clear();
    }

    app.reopen_or_blank();
    settle_loading(&mut app);
    assert_eq!(app.editor_count(), 1);
    let restored_id = app.editors[0].id;
    let editor = app.editor(restored_id).unwrap();
    assert_eq!(editor.image.as_ref().unwrap().path, image);
    assert_eq!(editor.strokes.len(), 1);
    assert_eq!(editor.redo_depth(), 1);
    assert!(editor.dirty);
    assert_eq!(editor.title(), "shot.png");
    assert!(app.state.closed().is_empty());
    {
        let captured = log.lock().unwrap();
        assert_eq!(captured.eval.len(), 1);
        assert!(
            captured.eval[0].contains("workspace = \"4 silent\""),
            "{}",
            captured.eval[0]
        );
        assert!(
            captured.eval[0].contains("move = { 200, 100 }"),
            "{}",
            captured.eval[0]
        );
        assert!(
            captured.eval[0].contains("size = { 630, 450 }"),
            "{}",
            captured.eval[0]
        );
        assert_eq!(captured.dispatch, vec!["hl.dsp.focus({ workspace = 4 })"]);
    }
    let restored_key = format!("annotate-{restored_id}");
    let placed = app.placement.geometry(&restored_key).unwrap();
    assert_eq!(placed.workspace_id, Some(4.0));
    assert_eq!((placed.x, placed.y), (200.0, 100.0));
    app.editor_mut(restored_id).unwrap().redo();
    assert_eq!(app.editor(restored_id).unwrap().strokes.len(), 2);
    app.editor_mut(restored_id).unwrap().undo();
    assert_eq!(app.editor(restored_id).unwrap().strokes.len(), 1);
    assert_eq!(app.editor(restored_id).unwrap().redo_depth(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_last_restores_full_edit_history_through_state_file() {
    let dir = scratch("app", "reopen-full-history");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    draw_stroke(&mut app, &key, 630.0, 450.0);
    draw_stroke(&mut app, &key, 630.0, 450.0);
    app.editor_mut(id).unwrap().undo();
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
    assert_eq!(app.editor(id).unwrap().redo_depth(), 1);
    assert!(app.editor(id).unwrap().can_undo());
    assert!(app.editor(id).unwrap().dirty);
    app.editor_mut(id)
        .unwrap()
        .set_mode(crate::tools::ToolMode::Arrow);
    app.editor_mut(id).unwrap().set_colour("#123456");
    let mut config = app.config.clone();
    app.editor_mut(id).unwrap().set_width_live(19, &mut config);
    assert!(app.close_editor(id));
    let closed = app.state.closed();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].state.strokes.len(), 1);
    assert_eq!(closed[0].state.redo_stack.len(), 1);
    assert_eq!(closed[0].state.undo_steps.len(), 1);
    assert_eq!(closed[0].state.redo_steps.len(), 1);
    assert!(closed[0].state.dirty);

    let mut fresh = test_app(&dir);
    fresh.reopen_or_blank();
    settle_loading(&mut fresh);
    assert_eq!(fresh.editor_count(), 1);
    let restored = fresh.newest().unwrap();
    assert_eq!(restored.strokes.len(), 1);
    assert_eq!(restored.redo_depth(), 1);
    assert!(restored.can_undo());
    assert!(restored.can_redo());
    assert!(restored.dirty);
    assert_eq!(restored.mode, crate::tools::ToolMode::Arrow);
    assert_eq!(restored.colour, "#123456");
    assert_eq!(restored.width_live, 19);
    assert_eq!(restored.image.as_ref().unwrap().path, image);
    let restored_id = restored.id;
    fresh.editor_mut(restored_id).unwrap().undo();
    assert_eq!(fresh.editor(restored_id).unwrap().strokes.len(), 0);
    assert_eq!(fresh.editor(restored_id).unwrap().redo_depth(), 2);
    fresh.editor_mut(restored_id).unwrap().redo();
    assert_eq!(fresh.editor(restored_id).unwrap().strokes.len(), 1);
    fresh.editor_mut(restored_id).unwrap().redo();
    assert_eq!(fresh.editor(restored_id).unwrap().strokes.len(), 2);
    for index in 0..2 {
        match &fresh.editor(restored_id).unwrap().strokes[index] {
            crate::tools::Stroke::Freehand { points, .. } => {
                assert_eq!(points.len(), 2, "stroke {index} keeps its dragged points");
            }
            other => panic!("expected freehand stroke, got {other:?}"),
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_last_preserves_working_path_and_dirty_unsaved_edits() {
    let dir = scratch("app", "reopen-working-dirty");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    draw_stroke(&mut app, &key, 630.0, 450.0);
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let saved = app
        .save_newest(&FakeEffects(Arc::clone(&recorded)))
        .unwrap();
    assert!(saved.ok);
    let working = app.editor(id).unwrap().working_path.clone().unwrap();
    assert!(working.exists());
    assert!(!app.editor(id).unwrap().dirty);
    draw_stroke(&mut app, &key, 630.0, 450.0);
    assert!(app.editor(id).unwrap().dirty);
    assert!(app.close_editor(id));
    let closed = app.state.closed();
    assert_eq!(closed.len(), 1);
    assert!(closed[0].state.dirty);
    assert_eq!(
        closed[0].state.working_path.as_deref(),
        Some(working.to_string_lossy().as_ref())
    );

    let mut fresh = test_app(&dir);
    fresh.reopen_or_blank();
    settle_loading(&mut fresh);
    let restored = fresh.newest().unwrap();
    assert_eq!(restored.working_path.as_deref(), Some(working.as_path()));
    assert!(restored.dirty);
    assert_eq!(restored.strokes.len(), 2);
    assert!(restored.can_undo());
    assert_eq!(restored.redo_depth(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_last_skips_missing_images_and_falls_back_to_blank_when_exhausted() {
    let dir = scratch("app", "reopen-missing");
    let first = fixture(&dir, "first.png");
    let second = fixture(&dir, "second.png");
    let mut app = test_app(&dir);
    let a = app.open_resolved(&first);
    assert!(app.close_editor(a));
    let b = app.open_resolved(&second);
    assert!(app.close_editor(b));
    assert_eq!(app.state.closed().len(), 2);
    std::fs::remove_file(&second).unwrap();
    app.reopen_or_blank();
    settle_loading(&mut app);
    assert_eq!(app.editor_count(), 1);
    assert_eq!(
        app.editor(app.editors[0].id)
            .unwrap()
            .image
            .as_ref()
            .unwrap()
            .path,
        first
    );
    assert!(app.state.closed().is_empty());

    let rid = app.editors[0].id;
    assert!(app.close_editor(rid));
    std::fs::remove_file(&first).unwrap();
    app.reopen_or_blank();
    settle_loading(&mut app);
    assert_eq!(app.editor_count(), 1);
    assert!(app.editor(app.editors[0].id).unwrap().image.is_none());
    assert!(app.state.closed().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_clamps_missing_output_and_restores_saved_workspace() {
    let dir = scratch("app", "reopen-clamp");
    let image = fixture(&dir, "shot.png");
    let (mut app, log) = test_app_with_bridge(&dir);
    app.set_workspace_context(
        vec![
            PlacementWorkspace {
                id: 1.0,
                name: Some("one".into()),
            },
            PlacementWorkspace {
                id: 5.0,
                name: Some("five".into()),
            },
        ],
        Some(5.0),
    );
    app.output_event(&OutputEvent {
        output: OutputInfo {
            id: tinshell_app::OutputId(1),
            mode_width: 1920,
            mode_height: 1080,
            scale: 1,
            ..OutputInfo::default()
        },
        change: tinshell_app::event::OutputChange::Added,
    });
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    app.placement.set_geometry(
        key.clone(),
        WindowGeometry {
            x: 3000.0,
            y: 1400.0,
            w: 630.0,
            h: 450.0,
            workspace_id: Some(9.0),
            workspace_name: Some("far".into()),
            output_name: Some("MISSING".into()),
            output_description: None,
        },
    );
    assert!(app.close_editor(id));
    {
        let mut captured = log.lock().unwrap();
        captured.eval.clear();
        captured.dispatch.clear();
    }
    app.reopen_or_blank();
    settle_loading(&mut app);
    assert_eq!(app.editor_count(), 1);
    {
        let captured = log.lock().unwrap();
        assert_eq!(captured.eval.len(), 1);
        assert!(
            captured.eval[0].contains("workspace = \"9 silent\""),
            "{}",
            captured.eval[0]
        );
        assert!(
            captured.eval[0].contains("move = { 1290, 630 }"),
            "{}",
            captured.eval[0]
        );
        assert_eq!(captured.dispatch, vec!["hl.dsp.focus({ workspace = 9 })"]);
    }
    let _ = std::fs::remove_dir_all(dir);

    let dir2 = scratch("app", "reopen-clamp-unnamed");
    let image2 = fixture(&dir2, "shot.png");
    let (mut app2, log2) = test_app_with_bridge(&dir2);
    app2.set_workspace_context(
        vec![
            PlacementWorkspace {
                id: 1.0,
                name: Some("one".into()),
            },
            PlacementWorkspace {
                id: 5.0,
                name: Some("five".into()),
            },
        ],
        Some(5.0),
    );
    app2.output_event(&OutputEvent {
        output: OutputInfo {
            id: tinshell_app::OutputId(1),
            mode_width: 1920,
            mode_height: 1080,
            scale: 1,
            ..OutputInfo::default()
        },
        change: tinshell_app::event::OutputChange::Added,
    });
    let id2 = app2.open_resolved(&image2);
    let key2 = format!("annotate-{id2}");
    app2.placement.set_geometry(
        key2.clone(),
        WindowGeometry {
            x: 40.0,
            y: 50.0,
            w: 630.0,
            h: 450.0,
            workspace_id: Some(9.0),
            workspace_name: None,
            output_name: None,
            output_description: None,
        },
    );
    assert!(app2.close_editor(id2));
    {
        let mut captured = log2.lock().unwrap();
        captured.eval.clear();
        captured.dispatch.clear();
    }
    app2.reopen_or_blank();
    settle_loading(&mut app2);
    assert_eq!(app2.editor_count(), 1);
    {
        let captured = log2.lock().unwrap();
        assert_eq!(captured.eval.len(), 1);
        assert!(
            captured.eval[0].contains("workspace = \"5 silent\""),
            "{}",
            captured.eval[0]
        );
        assert_eq!(captured.dispatch, vec!["hl.dsp.focus({ workspace = 5 })"]);
    }
    let _ = std::fs::remove_dir_all(dir2);
}

#[test]
fn reopen_with_empty_closed_stack_opens_a_blank_editor() {
    let dir = scratch("app", "reopen-empty");
    let mut app = test_app(&dir);
    app.reopen_or_blank();
    assert_eq!(app.editor_count(), 1);
    assert!(app.editor(app.editors[0].id).unwrap().image.is_none());
    assert_eq!(app.pending_placements(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn user_close_removes_record_while_unmount_preserves_records() {
    let dir = scratch("app", "close-record");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    app.tick(300);
    assert_eq!(app.state.windows().windows.len(), 1);
    assert!(app.close_editor(id));
    assert!(app.state.windows().windows.is_empty());
    assert_eq!(app.editor_count(), 0);

    let mut empty = test_app(&dir);
    empty.mount_lazy().unwrap();
    settle_loading(&mut empty);
    assert_eq!(empty.editor_count(), 0);

    let id = app.open_resolved(&image);
    app.tick(600);
    assert_eq!(app.state.windows().windows.len(), 1);
    app.unmount_lazy();
    assert_eq!(app.editor_count(), 0);
    assert_eq!(app.state.windows().windows.len(), 1);

    let mut restored = test_app(&dir);
    restored.mount_lazy().unwrap();
    settle_loading(&mut restored);
    assert_eq!(restored.editor_count(), 1);
    let restored_id = restored.editors[0].id;
    assert_eq!(restored_id, id);
    assert!(restored.close_editor_with_mode(restored_id, CloseMode::Unmount));
    assert_eq!(restored.editor_count(), 0);
    assert_eq!(restored.state.windows().windows.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn debounced_snapshots_wait_for_deadline_and_write_on_change() {
    let dir = scratch("app", "snapshot-debounce");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    assert!(!app.state.path().exists());
    app.tick(100);
    assert!(!app.state.path().exists());
    app.tick(300);
    assert!(app.state.path().exists());
    let first = AnnotateWindowPayload::from_record(&app.state.windows().windows[0]).unwrap();
    assert_eq!(first.colour, "#8ab5f7");

    assert!(app.apply_custom_colour(id, "#010203"));
    app.tick(350);
    app.tick(450);
    let before = AnnotateWindowPayload::from_record(&app.state.windows().windows[0]).unwrap();
    assert_eq!(before.colour, "#8ab5f7");
    app.tick(600);
    let after = AnnotateWindowPayload::from_record(&app.state.windows().windows[0]).unwrap();
    assert_eq!(after.colour, "#010203");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn missing_image_records_prune_and_working_target_is_a_fallback() {
    let dir = scratch("app", "missing-image");
    let image = fixture(&dir, "shot.png");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    draw_stroke(&mut app, &key, 630.0, 450.0);
    app.tick(300);
    assert_eq!(app.state.windows().windows.len(), 1);
    std::fs::remove_file(&image).unwrap();
    assert!(!app.restore_signal());
    app.unmount_lazy();

    let mut pruned = test_app(&dir);
    pruned.mount_lazy().unwrap();
    assert_eq!(pruned.editor_count(), 0);
    assert!(pruned.state.windows().windows.is_empty());

    let source = fixture(&dir, "source.png");
    let mut saved_app = test_app(&dir);
    let saved_id = saved_app.open_resolved(&source);
    let saved_key = format!("annotate-{saved_id}");
    draw_stroke(&mut saved_app, &saved_key, 630.0, 450.0);
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let result = saved_app
        .save_newest(&FakeEffects(Arc::clone(&recorded)))
        .unwrap();
    assert!(result.ok);
    let working = saved_app
        .editor(saved_id)
        .unwrap()
        .working_path
        .clone()
        .unwrap();
    saved_app.tick(600);
    std::fs::remove_file(&source).unwrap();
    saved_app.unmount_lazy();

    let mut fallback = test_app(&dir);
    fallback.mount_lazy().unwrap();
    settle_loading(&mut fallback);
    assert_eq!(fallback.editor_count(), 1);
    let editor = fallback.editor(saved_id).unwrap();
    assert!(editor.strokes.is_empty());
    assert!(!editor.dirty);
    assert_eq!(
        editor.image.as_ref().map(|image| image.path.as_path()),
        Some(working.as_path())
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_clamps_saved_geometry_to_primary_output_and_current_workspace() {
    let dir = scratch("app", "restore-clamp");
    let image = fixture(&dir, "shot.png");
    let env = env(&dir);
    let paths = env.paths.clone();
    let image_text = image.to_string_lossy().into_owned();
    let payload = AnnotateWindowPayload {
        source_path: Some(image_text.clone()),
        image_path: Some(image_text),
        dirty: true,
        title_base: Some("shot.png".into()),
        ..AnnotateWindowPayload::default()
    };
    let geometry = WindowGeometry {
        x: 2500.0,
        y: 1400.0,
        w: 630.0,
        h: 450.0,
        workspace_id: Some(9.0),
        workspace_name: Some("far".into()),
        output_name: Some("MISSING".into()),
        output_description: None,
    };
    let session = WindowSession {
        windows: vec![
            WindowRecord::new("annotate-1", "shot.png", geometry.clone())
                .with_state(payload.to_value()),
            WindowRecord::new("annotate-2", "shot.png", geometry).with_state(payload.to_value()),
        ],
        active: Some("annotate-2".into()),
    };
    let mut state = AnnotateState::for_paths(&paths);
    assert!(state.set_windows(&session));

    let (mut app, log) = test_app_with_bridge(&dir);
    app.set_workspace_context(
        vec![
            PlacementWorkspace {
                id: 1.0,
                name: Some("one".into()),
            },
            PlacementWorkspace {
                id: 5.0,
                name: Some("five".into()),
            },
        ],
        Some(5.0),
    );
    app.output_event(&OutputEvent {
        output: OutputInfo {
            id: tinshell_app::OutputId(1),
            mode_width: 1920,
            mode_height: 1080,
            scale: 1,
            ..OutputInfo::default()
        },
        change: tinshell_app::event::OutputChange::Added,
    });
    app.mount_lazy().unwrap();
    settle_loading(&mut app);
    assert_eq!(app.editor_count(), 2);
    let codes = log.lock().unwrap().eval.clone();
    assert_eq!(codes.len(), 2);
    for code in &codes {
        assert!(code.contains("workspace = \"5 silent\""), "{code}");
        assert!(code.contains("move = { 1290, 630 }"), "{code}");
        assert!(code.contains("size = { 630, 450 }"), "{code}");
    }
    assert_ne!(codes[0], codes[1]);
    let bindings = app.window_bindings();
    assert_eq!(
        bindings
            .iter()
            .map(|binding| binding.key.as_str())
            .collect::<Vec<_>>(),
        vec!["annotate-1", "annotate-2"]
    );
    let titles: Vec<String> = bindings
        .iter()
        .filter_map(|binding| match &binding.spec.kind {
            tinshell_window::WindowKind::Xdg { title, .. } => Some(title.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(titles.len(), 2);
    assert_ne!(titles[0], titles[1]);
    assert_eq!(app.active_key.as_deref(), Some("annotate-2"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn annotate_colour_dialog_clicks_place_caret_in_hex_entry() {
    use tinshell_app::PointerKind;
    let dir = scratch("app", "dialog-click-caret");
    let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let editor = app.editor(id).unwrap();
    let mut colour = ColourDialog::new(editor);
    let len = colour.input.char_count();
    let y = 274.0 + 16.0;
    for target in [0usize, 3, len] {
        colour.input.set_cursor(target);
        let x = colour.input_caret_x(target) + 0.5;
        colour.handle_pointer(PointerKind::Press(0x110), x, y, 0);
        assert_eq!(colour.input.cursor(), target);
        colour.handle_pointer(PointerKind::Release(0x110), x, y, 0);
    }
    colour.input.set_cursor(0);
    let start = colour.input_caret_x(1) + 0.5;
    let end = colour.input_caret_x(5) + 0.5;
    colour.handle_pointer(PointerKind::Press(0x110), start, y, 0);
    colour.handle_pointer(PointerKind::Motion, end, y, 0);
    assert_eq!(colour.input.selection(), Some((1, 5)));
    colour.handle_pointer(PointerKind::Release(0x110), end, y, 0);
    let selected_colour = colour.render(1.0, &app.config).unwrap();
    colour.input.clear_selection();
    let plain_colour = colour.render(1.0, &app.config).unwrap();
    assert!(surface_differs(&selected_colour, &plain_colour));
    let (_, _, _, _, hex_x, hex_y) = colour.button_points();
    assert_eq!(
        colour.pointer_cursor(hex_x, hex_y),
        tinshell_ui::CursorRole::Text
    );
    assert_eq!(
        colour.pointer_cursor(1.0, 1.0),
        tinshell_ui::CursorRole::Default
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ctrl_drag_on_canvas_offers_file_backed_image_and_plain_drag_still_draws() {
    let dir = scratch("app", "drag-out");
    let mut app = test_app(&dir);
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
    let body = app.editor(id).unwrap().layout(width, height).body;
    let (cx, cy) = center(body);
    let with_ctrl = |kind: PointerKind, x: f64, y: f64, serial: Option<u32>| WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: tinshell_app::KeyModifiers {
            ctrl: true,
            ..tinshell_app::KeyModifiers::default()
        },
        serial,
    };

    // A plain drag stays a stroke drawing gesture.
    app.window_event(&key, &pointer(PointerKind::Press(0x110), cx, cy));
    app.window_event(&key, &pointer(PointerKind::Motion, cx + 20.0, cy + 10.0));
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), cx + 20.0, cy + 10.0),
    );
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
    assert!(app.take_drag_start().is_none());

    // Ctrl+drag on the canvas requests one file URI-list drag of the source
    // image and draws nothing.
    let id2 = app.open_resolved(&image);
    let key2 = format!("annotate-{id2}");
    app.window_event(
        &key2,
        &with_ctrl(PointerKind::Press(0x110), cx, cy, Some(55)),
    );
    app.window_event(
        &key2,
        &with_ctrl(
            PointerKind::Motion,
            cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
            cy,
            None,
        ),
    );
    let request = app.take_drag_start().expect("image drag request");
    assert_eq!(request.serial, 55);
    assert_eq!(request.paths, vec![image.to_string_lossy().into_owned()]);
    assert!(request.text.is_none());
    assert_eq!((request.icon.width(), request.icon.height()), (42, 42));
    assert!(app.editor(id2).unwrap().strokes.is_empty());
    assert!(!app.editor(id2).unwrap().dirty);
    app.window_event(
        &key2,
        &with_ctrl(PointerKind::Release(0x110), cx + 20.0, cy, None),
    );
    assert!(app.take_drag_start().is_none());
    assert!(app.editor(id2).unwrap().strokes.is_empty());

    // An in-memory document offers no file payload and draws no stray stroke.
    let surface = tinshell_ui::HeadlessSurface::render(
        tinshell_ui::RenderTarget::new(12.0, 8.0, 1.0),
        |_| {},
    )
    .unwrap();
    app.editor_mut(id2)
        .unwrap()
        .load_pasted_image(surface, "pasted.png");
    app.window_event(
        &key2,
        &with_ctrl(PointerKind::Press(0x110), cx, cy, Some(61)),
    );
    app.window_event(
        &key2,
        &with_ctrl(
            PointerKind::Motion,
            cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
            cy,
            None,
        ),
    );
    assert!(app.take_drag_start().is_none());
    assert!(app.editor(id2).unwrap().strokes.is_empty());
    app.window_event(
        &key2,
        &with_ctrl(PointerKind::Release(0x110), cx + 20.0, cy, None),
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dropping_an_image_replaces_the_target_editor_undoably_and_refuses_non_images() {
    use crate::tools::Stroke;

    let dir = scratch("app", "drop-events");
    let mut app = test_app(&dir);
    let first = fixture(&dir, "first.png");
    let second = fixture(&dir, "second.png");
    let text = dir.join("note.txt");
    std::fs::write(&text, b"not an image").unwrap();
    let missing = dir.join("absent.png");
    let id1 = app.open_resolved(&first);
    let id2 = app.open_resolved(&first);
    let key2 = format!("annotate-{id2}");
    app.editor_mut(id2).unwrap().push_stroke(Stroke::Arrow {
        colour: "#fff".into(),
        width: 2.0,
        from: [0.0, 0.0],
        to: [4.0, 4.0],
    });
    assert!(app.editor(id2).unwrap().dirty);

    let drop = |paths: Vec<String>| WindowEvent::DndDrop {
        window: tinshell_app::WindowId(1),
        x: 20.0,
        y: 80.0,
        paths,
        action: tinshell_app::DragAction::Copy,
    };
    app.window_event(&key2, &drop(vec![second.to_string_lossy().into_owned()]));
    assert!(app.editor(id2).unwrap().loading);
    settle_loading(&mut app);
    let editor = app.editor(id2).unwrap();
    assert_eq!(editor.image.as_ref().unwrap().path, second);
    assert_eq!(editor.source_path.as_deref(), Some(second.as_path()));
    assert!(editor.working_path.is_none());
    assert!(!editor.in_memory);
    assert!(!editor.dirty);
    assert!(editor.strokes.is_empty());
    assert_eq!(editor.title(), "second.png");
    assert_eq!(app.editor(id1).unwrap().image.as_ref().unwrap().path, first);

    app.editor_mut(id2).unwrap().undo();
    let editor = app.editor(id2).unwrap();
    assert_eq!(editor.image.as_ref().unwrap().path, first);
    assert_eq!(editor.source_path.as_deref(), Some(first.as_path()));
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    assert_eq!(editor.title(), "first.png");

    app.window_event(&key2, &drop(vec![text.to_string_lossy().into_owned()]));
    assert!(app.editor(id2).unwrap().loading);
    settle_loading(&mut app);
    let editor = app.editor(id2).unwrap();
    assert_eq!(editor.image.as_ref().unwrap().path, first);
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    assert_eq!(editor.flash.as_deref(), Some("not an image"));

    app.window_event(&key2, &drop(vec![missing.to_string_lossy().into_owned()]));
    settle_loading(&mut app);
    let editor = app.editor(id2).unwrap();
    assert_eq!(editor.image.as_ref().unwrap().path, first);
    assert_eq!(editor.strokes.len(), 1);
    assert_eq!(editor.flash.as_deref(), Some("file not found"));
    assert!(!editor.loading);
    app.window_event(&key2, &key_event("h", Some(u32::from('h'))));
    assert_eq!(app.editor(id2).unwrap().mode, ToolMode::Highlight);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cursor_mode_plain_drag_starts_image_drag_and_shows_grab_cursor() {
    let dir = scratch("app", "cursor-drag");
    let mut app = test_app(&dir);
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
    let body = app.editor(id).unwrap().layout(width, height).body;
    let (cx, cy) = center(body);
    let plain = |kind: PointerKind, x: f64, y: f64, serial: Option<u32>| WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: tinshell_app::KeyModifiers::default(),
        serial,
    };

    // With a selected tool a plain drag still draws a stroke.
    app.window_event(&key, &plain(PointerKind::Press(0x110), cx, cy, Some(10)));
    app.window_event(
        &key,
        &plain(PointerKind::Motion, cx + 20.0, cy + 10.0, None),
    );
    app.window_event(
        &key,
        &plain(PointerKind::Release(0x110), cx + 20.0, cy + 10.0, None),
    );
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
    assert!(app.take_drag_start().is_none());

    // Cursor mode: plain drag starts the Wayland drag-out, draws nothing,
    // and shows Grab/Grabbing over the canvas.
    app.editor_mut(id).unwrap().set_mode(ToolMode::Cursor);
    assert_eq!(
        app.pointer_cursor(&key, cx, cy),
        tinshell_ui::CursorRole::Grab
    );
    app.window_event(&key, &plain(PointerKind::Press(0x110), cx, cy, Some(71)));
    app.window_event(
        &key,
        &plain(
            PointerKind::Motion,
            cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
            cy,
            None,
        ),
    );
    assert_eq!(
        app.pointer_cursor(&key, cx + 12.0, cy),
        tinshell_ui::CursorRole::Grabbing
    );
    let request = app.take_drag_start().expect("cursor-mode image drag");
    assert_eq!(request.serial, 71);
    assert_eq!(request.paths, vec![image.to_string_lossy().into_owned()]);
    assert!(request.text.is_none());
    assert_eq!((request.icon.width(), request.icon.height()), (42, 42));
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
    app.window_event(
        &key,
        &plain(PointerKind::Release(0x110), cx + 12.0, cy, None),
    );
    assert!(app.take_drag_start().is_none());
    assert_eq!(
        app.pointer_cursor(&key, cx, cy),
        tinshell_ui::CursorRole::Grab
    );
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);

    // Escape in the editor window deselects the tool into cursor mode.
    app.editor_mut(id).unwrap().set_mode(ToolMode::Freehand);
    app.window_event(
        &key,
        &WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(0xff1b),
            utf8: None,
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
    );
    assert_eq!(app.editor(id).unwrap().mode, ToolMode::Cursor);

    // Ctrl+drag remains a harmless fallback with a tool selected.
    app.editor_mut(id).unwrap().set_mode(ToolMode::Freehand);
    let with_ctrl = |kind: PointerKind, x: f64, y: f64, serial: Option<u32>| WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: tinshell_app::KeyModifiers {
            ctrl: true,
            ..tinshell_app::KeyModifiers::default()
        },
        serial,
    };
    app.window_event(
        &key,
        &with_ctrl(PointerKind::Press(0x110), cx, cy, Some(72)),
    );
    app.window_event(
        &key,
        &with_ctrl(
            PointerKind::Motion,
            cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
            cy,
            None,
        ),
    );
    let fallback = app.take_drag_start().expect("ctrl drag fallback");
    assert_eq!(fallback.serial, 72);
    assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
    app.window_event(
        &key,
        &with_ctrl(PointerKind::Release(0x110), cx + 12.0, cy, None),
    );

    // Cursor mode on an in-memory document draws nothing and starts no drag.
    app.editor_mut(id).unwrap().set_mode(ToolMode::Cursor);
    let surface = tinshell_ui::HeadlessSurface::render(
        tinshell_ui::RenderTarget::new(12.0, 8.0, 1.0),
        |_| {},
    )
    .unwrap();
    app.editor_mut(id)
        .unwrap()
        .load_pasted_image(surface, "pasted.png");
    app.window_event(&key, &plain(PointerKind::Press(0x110), cx, cy, Some(73)));
    app.window_event(
        &key,
        &plain(
            PointerKind::Motion,
            cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
            cy,
            None,
        ),
    );
    assert!(app.take_drag_start().is_none());
    assert!(app.editor(id).unwrap().strokes.is_empty());
    app.window_event(
        &key,
        &plain(PointerKind::Release(0x110), cx + 12.0, cy, None),
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn status_name_hovers_and_click_opens_portal_image_picker() {
    let dir = scratch("app", "status-name");
    let mut app = test_app(&dir);
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
    let name = app
        .editor(id)
        .unwrap()
        .status_name_rect(width, height)
        .unwrap();
    let (x, y) = (name.x + 2.0, name.y + 2.0);
    app.window_event(&key, &pointer(PointerKind::Motion, x, y));
    assert_eq!(
        app.editor(id).unwrap().hovered,
        Some(crate::layout::ids::STATUS_NAME)
    );
    assert_eq!(
        app.pointer_cursor(&key, x, y),
        tinshell_ui::CursorRole::Grab
    );
    app.window_event(&key, &pointer(PointerKind::Press(0x110), x, y));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), x, y));
    assert_eq!(app.prompts.len(), 1);
    assert_eq!(app.prompts[0].kind, PromptKind::OpenImage);

    let status = app.editor(id).unwrap().layout(width, height).status;
    let blank_x = status.right() - 4.0;
    app.window_event(&key, &pointer(PointerKind::Motion, blank_x, y));
    assert_eq!(
        app.editor(id).unwrap().hovered,
        Some(crate::layout::ids::STATUS)
    );
    app.window_event(&key, &pointer(PointerKind::Press(0x110), blank_x, y));
    app.window_event(&key, &pointer(PointerKind::Release(0x110), blank_x, y));
    assert_eq!(app.prompts.len(), 1);
    for task in app.prompts.drain(..) {
        task.prompt.cancel();
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gif_open_decodes_animation_off_thread_and_defaults_save_as_to_gif() {
    let dir = scratch("app", "gif-open");
    let mut app = test_app(&dir);
    let gif = fixture_gif(&dir, "loop.gif");
    let id = app
        .open_editor(Some(&gif.to_string_lossy()), Some(&dir))
        .unwrap();
    settle_loading(&mut app);
    let editor = app.editor(id).unwrap();
    assert_eq!(editor.title(), "loop.gif");
    let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
    assert_eq!(animation.frames.len(), 2);
    assert_eq!(animation.loop_count, Some(0));
    assert_eq!((animation.width, animation.height), (4, 4));
    assert_eq!(
        app.save_as_suggested_name(id).as_deref(),
        Some("loop-annotated.gif")
    );
    assert_eq!(
        save_chooser_filters(true)[0].name,
        "GIF image",
        "animated documents offer the GIF filter first"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn paste_gif_keeps_animation_in_memory_and_offers_gif_default() {
    let dir = scratch("app", "gif-paste");
    let mut app = test_app(&dir);
    let id = app.open_empty();
    app.clipboard = Box::new(FakeImageClipboard {
        result: Some(Ok(Some(PastedImage {
            bytes: gif_bytes_with(4, 4, &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)]),
            name: "pasted-image.gif".into(),
        }))),
    });
    let key = format!("annotate-{id}");
    app.window_event(&key, &ctrl_key("v"));
    settle_loading(&mut app);
    let editor = app.editor(id).unwrap();
    assert!(editor.in_memory);
    assert_eq!(editor.title(), "pasted-image.gif");
    assert!(editor.source_path.is_none());
    assert!(editor.working_path.is_none());
    assert!(!editor.dirty);
    let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
    assert_eq!(animation.frames.len(), 2);
    assert_eq!(animation.loop_count, Some(0));
    assert!(app.build_session().windows.is_empty());
    assert_eq!(
        app.save_as_suggested_name(id).as_deref(),
        Some("pasted-image-annotated.gif")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dropping_a_gif_keeps_animation_and_refuses_an_oversized_gif() {
    let dir = scratch("app", "gif-app-drop");
    let mut app = test_app(&dir);
    let png = fixture(&dir, "shot.png");
    let gif = fixture_gif(&dir, "loop.gif");
    let big = dir.join("big.gif");
    std::fs::write(&big, gif_bytes_with(4097, 1, &[([10, 20, 30, 255], 100)])).unwrap();
    let id = app.open_resolved(&png);
    let key = format!("annotate-{id}");
    app.editor_mut(id)
        .unwrap()
        .push_stroke(crate::tools::Stroke::Arrow {
            colour: "#ffffff".into(),
            width: 2.0,
            from: [0.0, 0.0],
            to: [4.0, 4.0],
        });
    let drop = |paths: Vec<String>| WindowEvent::DndDrop {
        window: tinshell_app::WindowId(1),
        x: 10.0,
        y: 70.0,
        paths,
        action: tinshell_app::DragAction::Copy,
    };
    app.window_event(&key, &drop(vec![gif.to_string_lossy().into_owned()]));
    settle_loading(&mut app);
    let editor = app.editor(id).unwrap();
    assert_eq!(editor.image.as_ref().unwrap().path, gif);
    let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
    assert_eq!(animation.frames.len(), 2);
    assert!(editor.strokes.is_empty());
    assert!(!editor.dirty);
    app.editor_mut(id).unwrap().undo();
    let editor = app.editor(id).unwrap();
    assert_eq!(editor.image.as_ref().unwrap().path, png);
    assert!(editor.image.as_ref().unwrap().animation.is_none());
    assert_eq!(editor.strokes.len(), 1);
    assert!(editor.dirty);
    app.window_event(&key, &drop(vec![big.to_string_lossy().into_owned()]));
    settle_loading(&mut app);
    let editor = app.editor(id).unwrap();
    assert_eq!(editor.flash.as_deref(), Some("animation refused"));
    assert_eq!(editor.image.as_ref().unwrap().path, png);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gif_preview_advances_on_deadlines_and_pauses_unfocused_hidden_or_static() {
    let dir = scratch("app", "gif-preview");
    let gif = fixture_gif(&dir, "loop.gif");
    let mut app = test_app(&dir);
    let id = app.open_resolved(&gif);
    let key = format!("annotate-{id}");
    app.editor_mut(id)
        .unwrap()
        .push_stroke(crate::tools::Stroke::Rect {
            colour: "#00ff00".into(),
            width: 0.5,
            from: [0.0, 0.0],
            to: [4.0, 4.0],
            ellipse: false,
        });
    assert!(!app.editor(id).unwrap().animation_active());
    app.window_event(
        &key,
        &WindowEvent::Focus {
            window: tinshell_app::WindowId(1),
            focused: true,
        },
    );
    assert!(
        !app.editor(id).unwrap().animation_active(),
        "hidden/unmapped window does not animate"
    );
    assert_eq!(app.editor(id).unwrap().animation_deadline_ms(0), None);
    app.tick(10);
    assert_eq!(app.editor(id).unwrap().animation_frame_index(), 0);

    let hypr = FakeHypr {
        monitors: Some(monitor_json()),
        eval_error: None,
        codes: RefCell::new(Vec::new()),
    };
    app.place_pending(&hypr);
    assert!(app.editor(id).unwrap().animation_active());
    app.tick(10);
    assert_eq!(app.editor(id).unwrap().animation_deadline_ms(10), Some(110));
    let body = app.editor(id).unwrap().layout(630.0, 450.0).body;
    let colour_counts = |surface: &ImageSurface| -> (usize, usize, usize) {
        let stride = surface.stride() as usize;
        let mut counts = (0usize, 0usize, 0usize);
        let _ = surface.with_data(|data| {
            for y in body.y as usize..body.bottom() as usize {
                for x in body.x as usize..body.right() as usize {
                    let offset = y * stride + x * 4;
                    let (b, g, r, a) = (
                        data[offset],
                        data[offset + 1],
                        data[offset + 2],
                        data[offset + 3],
                    );
                    if a < 200 {
                        continue;
                    }
                    if r > 200 && g < 80 && b < 80 {
                        counts.0 += 1;
                    } else if b > 200 && r < 80 && g < 80 {
                        counts.1 += 1;
                    } else if g > 200 && r < 80 && b < 80 {
                        counts.2 += 1;
                    }
                }
            }
        });
        counts
    };
    let first = app.render_window(&key, 630, 450, 1.0).unwrap();
    let first_colours = colour_counts(&first);
    assert!(first_colours.0 > 0, "first frame is red");
    assert_eq!(first_colours.1, 0, "first frame has no blue yet");
    assert!(
        first_colours.2 > 0,
        "strokes composite over the first frame"
    );

    app.tick(50);
    assert_eq!(app.editor(id).unwrap().animation_frame_index(), 0);
    app.tick(110);
    assert_eq!(app.editor(id).unwrap().animation_frame_index(), 1);
    assert_eq!(
        app.editor(id).unwrap().animation_deadline_ms(110),
        Some(310)
    );
    let second = app.render_window(&key, 630, 450, 1.0).unwrap();
    let second_colours = colour_counts(&second);
    assert!(second_colours.1 > 0, "second frame is blue");
    assert_eq!(second_colours.0, 0, "red frame is replaced");
    assert!(
        second_colours.2 > 0,
        "strokes composite over the second frame"
    );

    app.tick(310);
    assert_eq!(app.editor(id).unwrap().animation_frame_index(), 0);
    app.window_event(
        &key,
        &WindowEvent::Focus {
            window: tinshell_app::WindowId(1),
            focused: false,
        },
    );
    assert!(!app.editor(id).unwrap().animation_active());
    assert_eq!(app.editor(id).unwrap().animation_deadline_ms(310), None);
    app.tick(1000);
    assert_eq!(
        app.editor(id).unwrap().animation_frame_index(),
        0,
        "unfocused window pauses on its current frame"
    );
    app.window_event(
        &key,
        &WindowEvent::Focus {
            window: tinshell_app::WindowId(1),
            focused: true,
        },
    );
    assert_eq!(
        app.editor(id).unwrap().animation_deadline_ms(1000),
        Some(1100)
    );
    app.tick(1100);
    assert_eq!(app.editor(id).unwrap().animation_frame_index(), 1);

    let image = fixture(&dir, "shot.png");
    let mut static_app = test_app(&dir);
    let static_id = static_app.open_resolved(&image);
    let static_key = format!("annotate-{static_id}");
    let hypr = FakeHypr {
        monitors: Some(monitor_json()),
        eval_error: None,
        codes: RefCell::new(Vec::new()),
    };
    static_app.place_pending(&hypr);
    static_app.window_event(
        &static_key,
        &WindowEvent::Focus {
            window: tinshell_app::WindowId(1),
            focused: true,
        },
    );
    static_app.tick(10);
    assert!(!static_app.editor(static_id).unwrap().animation_active());
    assert_eq!(
        static_app
            .editor(static_id)
            .unwrap()
            .animation_deadline_ms(10),
        None,
        "static images schedule no animation deadline"
    );

    let single_gif = dir.join("single.gif");
    std::fs::write(
        &single_gif,
        gif_bytes_with(4, 4, &[([255, 0, 0, 255], 100)]),
    )
    .unwrap();
    let mut single_app = test_app(&dir);
    let single_id = single_app.open_resolved(&single_gif);
    let single_key = format!("annotate-{single_id}");
    let hypr = FakeHypr {
        monitors: Some(monitor_json()),
        eval_error: None,
        codes: RefCell::new(Vec::new()),
    };
    single_app.place_pending(&hypr);
    single_app.window_event(
        &single_key,
        &WindowEvent::Focus {
            window: tinshell_app::WindowId(1),
            focused: true,
        },
    );
    single_app.tick(10);
    assert!(!single_app.editor(single_id).unwrap().animation_active());
    assert_eq!(
        single_app
            .editor(single_id)
            .unwrap()
            .animation_deadline_ms(10),
        None,
        "single-frame GIFs schedule no animation deadline"
    );
    let _ = std::fs::remove_dir_all(dir);
}

struct PortalBus {
    child: std::process::Child,
    dir: PathBuf,
    address: String,
}

impl Drop for PortalBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start_portal_bus(name: &str) -> PortalBus {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let dir = PathBuf::from("/tmp").join(format!(
        "ts-pella-{}-{}-{}",
        std::process::id(),
        name,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("bus.sock");
    let address = format!("unix:path={}", sock.display());
    let stderr = std::fs::File::create(dir.join("dbus.stderr")).unwrap();
    let mut child = Command::new("dbus-daemon")
        .args([
            "--session",
            "--nofork",
            "--print-address=1",
            "--nopidfile",
            &format!("--address={address}"),
        ])
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("private dbus-daemon starts");
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line.trim().to_string());
    });
    let printed = receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_default();
    assert!(printed.starts_with("unix:path="), "dbus daemon address");
    PortalBus {
        child,
        dir,
        address: printed,
    }
}

#[derive(Clone)]
enum FakeChooserResponse {
    Selected(String),
    Cancelled,
    Code(u32),
}

fn start_fake_portal(
    address: String,
    response: FakeChooserResponse,
    seen: Arc<Mutex<Vec<(String, String)>>>,
) -> std::sync::mpsc::Receiver<()> {
    use tinshell_services::dbus::{
        DbusValue, HEADER_DESTINATION, HEADER_MEMBER, HEADER_SENDER, Message, SessionBus,
        TYPE_METHOD_CALL,
    };
    let (ready, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bus = SessionBus::connect_address(&address).unwrap();
        bus.request_name(tinshell_services::portal::PORTAL_BUS)
            .unwrap();
        let _ = ready.send(());
        loop {
            let message = match bus.read_message() {
                Ok(Some(message)) => message,
                Ok(None) => continue,
                Err(_) => break,
            };
            if message.msg_type != TYPE_METHOD_CALL {
                continue;
            }
            let member = message
                .header_string(HEADER_MEMBER)
                .unwrap_or_default()
                .to_string();
            if !matches!(member.as_str(), "OpenFile" | "SaveFile") {
                continue;
            }
            let sender = message
                .header_string(HEADER_SENDER)
                .unwrap_or_default()
                .to_string();
            let values = message.body_values().unwrap();
            let mut token = String::new();
            let mut current_name = String::new();
            if let Some(DbusValue::Dict(entries)) = values.get(2) {
                for (key, value) in entries {
                    let DbusValue::String(key) = key else {
                        continue;
                    };
                    if key == "handle_token"
                        && let DbusValue::Variant(_, inner) = value
                        && let DbusValue::String(text) = inner.as_ref()
                    {
                        token = text.clone();
                    }
                    if key == "current_name"
                        && let DbusValue::Variant(_, inner) = value
                        && let DbusValue::String(text) = inner.as_ref()
                    {
                        current_name = text.clone();
                    }
                }
            }
            seen.lock().unwrap().push((member.clone(), current_name));
            let request = tinshell_services::portal::request_path(&sender, &token);
            let reply = Message::method_return(
                bus.allocate_serial(),
                message.serial,
                "o",
                &[DbusValue::ObjectPath(request.clone())],
            )
            .unwrap()
            .set_header(HEADER_DESTINATION, DbusValue::String(sender));
            bus.write_message(&reply).unwrap();
            let (code, results) = match &response {
                FakeChooserResponse::Selected(uri) => (
                    0,
                    DbusValue::Dict(vec![(
                        DbusValue::String("uris".to_string()),
                        DbusValue::Variant(
                            "as".to_string(),
                            Box::new(DbusValue::Array(vec![DbusValue::String(uri.clone())])),
                        ),
                    )]),
                ),
                FakeChooserResponse::Cancelled => (1, DbusValue::Dict(Vec::new())),
                FakeChooserResponse::Code(code) => (*code, DbusValue::Dict(Vec::new())),
            };
            let signal = Message::signal_message(
                bus.allocate_serial(),
                &request,
                tinshell_services::portal::REQUEST_IFACE,
                "Response",
                "ua{sv}",
                &[DbusValue::UInt32(code), results],
            )
            .unwrap();
            bus.write_message(&signal).unwrap();
            break;
        }
    });
    ready_rx
}

fn start_fake_portal_expect_close(
    address: String,
    opened: std::sync::mpsc::Sender<String>,
    closed: std::sync::mpsc::Sender<String>,
) -> std::sync::mpsc::Receiver<()> {
    use tinshell_services::dbus::{
        DbusValue, HEADER_DESTINATION, HEADER_MEMBER, HEADER_PATH, HEADER_SENDER, Message,
        SessionBus, TYPE_METHOD_CALL,
    };
    let (ready, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bus = SessionBus::connect_address(&address).unwrap();
        bus.request_name(tinshell_services::portal::PORTAL_BUS)
            .unwrap();
        let _ = ready.send(());
        loop {
            let message = match bus.read_message() {
                Ok(Some(message)) => message,
                Ok(None) => continue,
                Err(_) => break,
            };
            if message.msg_type != TYPE_METHOD_CALL {
                continue;
            }
            let member = message
                .header_string(HEADER_MEMBER)
                .unwrap_or_default()
                .to_string();
            if member == "Close" {
                let _ = closed.send(
                    message
                        .header_string(HEADER_PATH)
                        .unwrap_or_default()
                        .to_string(),
                );
                break;
            }
            if !matches!(member.as_str(), "OpenFile" | "SaveFile") {
                continue;
            }
            let sender = message
                .header_string(HEADER_SENDER)
                .unwrap_or_default()
                .to_string();
            let values = message.body_values().unwrap();
            let token = match values.get(2) {
                Some(DbusValue::Dict(entries)) => entries
                    .iter()
                    .find_map(|(key, value)| match (key, value) {
                        (DbusValue::String(key), DbusValue::Variant(_, inner))
                            if key == "handle_token" =>
                        {
                            match inner.as_ref() {
                                DbusValue::String(token) => Some(token.clone()),
                                _ => None,
                            }
                        }
                        _ => None,
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            };
            let request = tinshell_services::portal::request_path(&sender, &token);
            let reply = Message::method_return(
                bus.allocate_serial(),
                message.serial,
                "o",
                &[DbusValue::ObjectPath(request.clone())],
            )
            .unwrap()
            .set_header(HEADER_DESTINATION, DbusValue::String(sender));
            bus.write_message(&reply).unwrap();
            let _ = opened.send(request);
        }
    });
    ready_rx
}

fn wait_for_prompt(app: &mut AnnotateApp, id: u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut now = app.now_ms + 20;
    while (!app.prompts.is_empty() || app.editor(id).is_some_and(|editor| editor.loading))
        && std::time::Instant::now() < deadline
    {
        app.tick(now);
        now += 20;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.prompts.is_empty(), "portal prompt finished");
    assert!(
        app.editor(id).is_none_or(|editor| !editor.loading),
        "editor load settled"
    );
}

#[test]
fn footer_portal_picker_replaces_the_editor_image_and_cancel_keeps_it() {
    let dir = scratch("app", "portal-open");
    let first = fixture(&dir, "first.png");
    let second = fixture(&dir, "second.png");

    let bus = start_portal_bus("open");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let ready = start_fake_portal(
        bus.address.clone(),
        FakeChooserResponse::Selected(format!("file://{}", second.display())),
        Arc::clone(&seen),
    );
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mut app = test_app(&dir);
    app.set_picker_bus_address(Some(bus.address.clone()));
    let id = app.open_resolved(&first);
    assert!(app.request_image_picker(id));
    assert!(!app.request_image_picker(id), "duplicate prompt ignored");
    wait_for_prompt(&mut app, id);
    assert_eq!(app.editor(id).unwrap().image.as_ref().unwrap().path, second);
    assert_eq!(seen.lock().unwrap()[0].0, "OpenFile");

    let bus_cancel = start_portal_bus("open-cancel");
    let ready = start_fake_portal(
        bus_cancel.address.clone(),
        FakeChooserResponse::Cancelled,
        Arc::new(Mutex::new(Vec::new())),
    );
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    app.set_picker_bus_address(Some(bus_cancel.address.clone()));
    assert!(app.request_image_picker(id));
    wait_for_prompt(&mut app, id);
    assert_eq!(app.editor(id).unwrap().image.as_ref().unwrap().path, second);

    let bus_fail = start_portal_bus("open-fail");
    let ready = start_fake_portal(
        bus_fail.address.clone(),
        FakeChooserResponse::Code(2),
        Arc::new(Mutex::new(Vec::new())),
    );
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    app.set_picker_bus_address(Some(bus_fail.address.clone()));
    assert!(app.request_image_picker(id));
    wait_for_prompt(&mut app, id);
    assert_eq!(app.editor(id).unwrap().image.as_ref().unwrap().path, second);
}

#[test]
fn closing_annotate_editor_closes_the_portal_chooser_request() {
    let dir = scratch("app", "portal-close-editor");
    let source = fixture(&dir, "shot.png");
    let bus = start_portal_bus("close-editor");
    let (opened_tx, opened_rx) = std::sync::mpsc::channel();
    let (closed_tx, closed_rx) = std::sync::mpsc::channel();
    let ready = start_fake_portal_expect_close(bus.address.clone(), opened_tx, closed_tx);
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mut app = test_app(&dir);
    app.set_picker_bus_address(Some(bus.address.clone()));
    let id = app.open_resolved(&source);
    assert!(app.request_image_picker(id));
    let request_path = opened_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("portal chooser request opened");
    assert!(app.close_editor(id));
    let closed_path = closed_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("closing the editor sends portal Request.Close");
    assert_eq!(closed_path, request_path);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_as_uses_the_portal_savefile_chooser_and_its_selected_path() {
    let dir = scratch("app", "portal-save");
    let source = fixture(&dir, "shot.png");
    let exports = dir.join("exports");
    std::fs::create_dir_all(&exports).unwrap();
    let target = exports.join("chosen.png");
    let bus = start_portal_bus("save");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let ready = start_fake_portal(
        bus.address.clone(),
        FakeChooserResponse::Selected(format!("file://{}", target.display())),
        Arc::clone(&seen),
    );
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mut app = test_app(&dir);
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
    app.set_picker_bus_address(Some(bus.address.clone()));
    let id = app.open_resolved(&source);
    assert_eq!(
        app.save_as_suggested_name(id).as_deref(),
        Some("shot-annotated.png")
    );
    assert!(app.request_save_as_chooser(id));
    wait_for_prompt(&mut app, id);
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].0, "SaveFile");
    assert_eq!(seen[0].1, "shot-annotated.png");
    drop(seen);
    assert!(target.is_file());
    assert_eq!(
        app.editor(id).unwrap().working_path.as_deref(),
        Some(target.as_path())
    );
    assert_eq!(app.editor(id).unwrap().title(), "chosen.png");
    assert_eq!(recorded.lock().unwrap().notified, vec![target.clone()]);
    assert!(!app.effects.is_noop());
}

#[test]
fn test_harness_effects_are_noop_and_save_copy_keys_never_spawn_external_tools() {
    let dir = scratch("app", "noop-effects");
    let mut app = test_app(&dir);
    assert!(
        app.effects.is_noop(),
        "test harness must default to no-op side effects"
    );
    let image = fixture(&dir, "shot.png");
    let id = app.open_resolved(&image);
    let key = format!("annotate-{id}");
    app.window_event(&key, &ctrl_key("s"));
    let saved = dir.join("shot-annotated.png");
    assert!(saved.is_file(), "save key must still write the composite");
    app.window_event(&key, &ctrl_key("c"));
    assert!(app.effects.is_noop());
    let _ = std::fs::remove_dir_all(dir);
}
