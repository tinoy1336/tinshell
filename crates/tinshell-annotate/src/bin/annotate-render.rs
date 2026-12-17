//! Renders deterministic annotate editor states for harness comparison.

use std::path::{Path, PathBuf};

use tinshell_annotate::config;
use tinshell_annotate::effects::SideEffects;
use tinshell_annotate::layout::ids;
use tinshell_annotate::state::AnnotateState;
use tinshell_annotate::{EditorWindow, ToolMode};
use tinshell_config::ConfigStore;

struct NoopEffects;

impl SideEffects for NoopEffects {
    fn notify_saved(&self, _path: &Path) {}
    fn copy_image_file(&self, _path: &Path) {}
    fn copy_text(&self, _text: &str) {}
}

fn env_paths(dir: &Path) -> tinshell_paths::Paths {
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
    tinshell_paths::Paths::resolve(&env).unwrap()
}

const WIDTH: f64 = 630.0;
const HEIGHT: f64 = 450.0;
const SCALE: f64 = 2.0;
const BODY_TOP: f64 = tinshell_annotate::layout::HEADER_HEIGHT;

fn scratch_root() -> PathBuf {
    let root = PathBuf::from("/tmp/wes2-scratch/renders");
    let _ = std::fs::create_dir_all(&root);
    root
}

fn open_editor(name: &str) -> (EditorWindow, ConfigStore, AnnotateState) {
    let dir = scratch_root().join("work").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    let paths = env_paths(&dir);
    let example = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/fixtures/config/annotate.json");
    let text = std::fs::read_to_string(&example).unwrap();
    let config_path = paths.config_file("annotate");
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&config_path, text).unwrap();
    let cfg = config::open(&paths);
    let mut state = AnnotateState::for_paths(&paths);
    let editor = EditorWindow::new(1, &cfg, &mut state);
    (editor, cfg, state)
}

fn copy_source(name: &str, fixture: &Path) -> PathBuf {
    let dir = scratch_root()
        .join("work")
        .join(name)
        .join("data/fixtures/annotate");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("sample.png");
    std::fs::copy(fixture, &target).unwrap();
    target
}

fn map_draw(editor: &mut EditorWindow, config: &ConfigStore) {
    let _ = editor.render_png(WIDTH, HEIGHT, SCALE, config);
}

fn drag_points(editor: &mut EditorWindow, config: &ConfigStore, points: &[(f64, f64)]) {
    let (sx, sy) = points[0];
    editor.drag_begin(sx, sy + BODY_TOP, WIDTH, HEIGHT, config);
    for &(x, y) in &points[1..] {
        editor.drag_update(x - sx, y - sy, WIDTH, HEIGHT);
    }
    editor.drag_end();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = scratch_root();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--out" {
            out = PathBuf::from(args.next().ok_or("--out requires a directory argument")?);
        } else {
            return Err(format!("unknown argument: {arg}").into());
        }
    }
    std::fs::create_dir_all(&out)?;
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/fixtures/annotate/sample.png");

    let scenarios = [
        "annotate-tool-freehand",
        "annotate-tool-highlight",
        "annotate-tool-arrow",
        "annotate-tool-rect",
        "annotate-tool-ellipse",
        "annotate-tool-text",
        "annotate-empty",
        "annotate-undo-disabled",
        "annotate-redo-enabled",
        "annotate-saved",
        "annotate-row-hover",
    ];

    for name in scenarios {
        let (mut editor, mut config, mut state) = open_editor(name);
        match name {
            "annotate-tool-freehand"
            | "annotate-tool-highlight"
            | "annotate-tool-arrow"
            | "annotate-tool-rect"
            | "annotate-tool-ellipse" => {
                let source = copy_source(name, &fixture);
                editor.load(Some(&source));
                map_draw(&mut editor, &config);
                let mode = match name {
                    "annotate-tool-freehand" => ToolMode::Freehand,
                    "annotate-tool-highlight" => ToolMode::Highlight,
                    "annotate-tool-arrow" => ToolMode::Arrow,
                    "annotate-tool-rect" => ToolMode::Rect,
                    _ => ToolMode::Ellipse,
                };
                editor.set_mode(mode);
                drag_points(
                    &mut editor,
                    &config,
                    &[
                        (140.0, 110.0),
                        (190.0, 140.0),
                        (240.0, 170.0),
                        (300.0, 190.0),
                    ],
                );
            }
            "annotate-tool-text" => {
                let source = copy_source(name, &fixture);
                editor.load(Some(&source));
                map_draw(&mut editor, &config);
                editor.set_mode(ToolMode::Text);
                editor.click_pressed();
                editor.click_released(220.0, 150.0 + BODY_TOP, WIDTH, HEIGHT, &mut config);
                for ch in "fixture".chars() {
                    editor.text_push_char(ch);
                }
                editor.commit_text(&config);
            }
            "annotate-empty" | "annotate-undo-disabled" => {
                editor.load(None);
            }
            "annotate-redo-enabled" => {
                let source = copy_source(name, &fixture);
                editor.load(Some(&source));
                map_draw(&mut editor, &config);
                drag_points(
                    &mut editor,
                    &config,
                    &[(140.0, 110.0), (190.0, 140.0), (240.0, 170.0)],
                );
                let _ = editor.click_control(ids::UNDO, &mut config, &mut state);
            }
            "annotate-saved" => {
                let source = copy_source(name, &fixture);
                editor.load(Some(&source));
                map_draw(&mut editor, &config);
                drag_points(
                    &mut editor,
                    &config,
                    &[
                        (140.0, 110.0),
                        (190.0, 140.0),
                        (240.0, 170.0),
                        (300.0, 190.0),
                    ],
                );
                let result = editor.save(&config, &NoopEffects);
                if !result.ok {
                    return Err(format!("save failed: {:?}", result.error).into());
                }
            }
            "annotate-row-hover" => {
                let source = copy_source(name, &fixture);
                editor.load(Some(&source));
                map_draw(&mut editor, &config);
                editor.pointer_move(597.0, 23.0, WIDTH, HEIGHT);
            }
            _ => {}
        }
        let png = editor.render_png(WIDTH, HEIGHT, SCALE, &config)?;
        let path = out.join(format!("{name}.png"));
        std::fs::write(&path, png)?;
        println!("{}", path.display());
    }
    Ok(())
}
