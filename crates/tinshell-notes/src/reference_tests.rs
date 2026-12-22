//! Production renderer checks against committed v1 reference images.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use tinshell_draw::Paint;
use tinshell_paths::{MapEnv, Paths};
use tinshell_ui::RenderTarget;

use crate::editor::{EditorOptions, NoteEditor};
use crate::render::{NoteRenderInput, render_editor_png, render_note_png};
use crate::state::NotesState;
use crate::style::NotesStyle;

fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
    let surface = cairo::ImageSurface::create_from_png(&mut Cursor::new(bytes)).unwrap();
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

fn compare_expected(name: &str, actual_png: &[u8]) {
    let expected_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/expected/v1")
        .join(format!("{name}.png"));
    let expected_bytes = std::fs::read(&expected_path).unwrap_or_else(|error| {
        panic!("{name}: missing expected image {expected_path:?}: {error}")
    });
    let (expected_w, expected_h, expected_pixels) = decode(&expected_bytes);
    let (actual_w, actual_h, actual_pixels) = decode(actual_png);
    assert_eq!(
        (actual_w, actual_h),
        (expected_w, expected_h),
        "{name}: dimension mismatch"
    );
    let differing = expected_pixels
        .chunks_exact(4)
        .zip(actual_pixels.chunks_exact(4))
        .filter(|(left, right)| left != right)
        .count();
    assert_eq!(differing, 0, "{name}: differing pixels");
}

fn long_text() -> String {
    (1..=40)
        .map(|n| format!("line {n:02} fixture note text"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-notes-reference-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn paths_at(dir: &Path) -> Paths {
    let env = MapEnv::new()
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
    Paths::resolve(&env).unwrap()
}

fn fixture_style() -> NotesStyle {
    NotesStyle {
        font_size: 23.333333,
        text: Paint::from_rgb8(255, 255, 255, 1.0),
        caret: Paint::from_rgb8(255, 255, 255, 1.0),
        panel_radius: 0.0,
        ..NotesStyle::default()
    }
}

fn live_editor(dir: &Path, name: &str, contents: &str) -> NoteEditor {
    let paths = paths_at(dir);
    let config = crate::config::open(&paths);
    let state = NotesState::for_paths(&paths);
    let path = dir.join("data/notes").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let path_string = path.to_string_lossy().into_owned();
    let mut editor = NoteEditor::create(
        &paths,
        &config,
        &state,
        "notes",
        &path_string,
        name,
        "",
        EditorOptions::default(),
        0,
    );
    if !contents.is_empty() {
        editor.type_text(contents, 0);
    }
    editor.focus_text();
    editor
}

#[test]
fn captured_notes_scenarios_match_v1_reference_pixels_through_live_editors() {
    let dir = scratch("notes");
    let style = fixture_style();
    let cases: [(&str, &str, f64, f64, f64); 5] = [
        ("notes-empty", "", 0.0, 250.0, 250.0),
        ("notes-editing", "fixture note", 0.0, 250.0, 250.0),
        ("notes-window-small", "fixture note", 0.0, 250.0, 250.0),
        ("notes-window-large", "fixture note", 0.0, 520.0, 420.0),
        ("notes-scroll", "", 240.0, 250.0, 250.0),
    ];
    for (name, text, scroll, width, height) in cases {
        let contents = if name == "notes-scroll" {
            long_text()
        } else {
            text.to_string()
        };
        let mut editor = live_editor(&dir, &format!("{name}.md"), &contents);
        if scroll > 0.0 {
            editor.set_scroll_offset(scroll);
            editor.mark_scroll_activity(0);
        }
        let target = RenderTarget::new(width, height, 2.0);
        let png = render_editor_png(&editor, &style, target, 0).unwrap();
        compare_expected(name, &png);
    }
    let mut long = live_editor(&dir, "scroll-direct.md", &long_text());
    long.set_scroll_offset(240.0);
    long.mark_scroll_activity(0);
    let target = RenderTarget::new(250.0, 250.0, 2.0);
    let input = NoteRenderInput::from_editor(&long, 0);
    let png = render_note_png(&style, &input, target).unwrap();
    compare_expected("notes-scroll", &png);
    let _ = std::fs::remove_dir_all(dir);
}
