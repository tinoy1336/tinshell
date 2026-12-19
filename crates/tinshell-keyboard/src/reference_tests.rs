//! Production renderer checks against committed v1 reference images.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use tinshell_app::{
    AppEnv, AppIdentity, InputSource, PointerKind, WindowApplication, WindowEvent, WindowId,
};
use tinshell_draw::Point;
use tinshell_paths::{MapEnv, Paths};

use crate::app::{ActiveWindowInfo, KeyboardApp, MonitorInfo, WindowProbe};
use crate::backend::KeyBackend;

const WIDTH: u32 = 1440;
const HEIGHT: u32 = 230;
const SCALE: f64 = 2.0;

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
    let expected_bytes = fs::read(&expected_path).unwrap_or_else(|error| {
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

struct RecordingBackend;

impl KeyBackend for RecordingBackend {
    fn ensure_daemon(&mut self) {}

    fn send_key(&mut self, _keysym: &str) {}

    fn send_text(&mut self, _text: &str) {}

    fn send_key_checked(&mut self, _keysym: &str) -> bool {
        true
    }
}

struct FixtureProbe {
    monitors: Vec<MonitorInfo>,
}

impl WindowProbe for FixtureProbe {
    fn monitors(&mut self) -> Vec<MonitorInfo> {
        self.monitors.clone()
    }

    fn active_window(&mut self) -> Option<ActiveWindowInfo> {
        None
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-keyboard-reference-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn app_env(dir: &Path) -> AppEnv {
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
    let paths = Paths::resolve(&env).unwrap();
    fs::create_dir_all(&paths.config_dir).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../harness/fixtures/config/keyboard.json");
    fs::copy(fixture, paths.config_file("keyboard")).unwrap();
    AppEnv {
        identity: AppIdentity::development("keyboard", "keyboard"),
        paths,
    }
}

fn app_for(name: &str, monitor_width: f64) -> (PathBuf, KeyboardApp) {
    let dir = scratch(name);
    let env = app_env(&dir);
    let monitors = if monitor_width > 0.0 {
        vec![MonitorInfo {
            width: monitor_width,
            height: 900.0,
            transform: 0,
            scale: 1.0,
        }]
    } else {
        Vec::new()
    };
    let mut app = KeyboardApp::mount_with(
        env,
        &[],
        Box::new(RecordingBackend),
        Box::new(FixtureProbe { monitors }),
    )
    .unwrap();
    app.start();
    app.show_keyboard();
    app.window_event(
        "keyboard",
        &WindowEvent::Configure {
            window: WindowId(1),
            width: WIDTH,
            height: HEIGHT,
        },
    );
    (dir, app)
}

fn png_of(app: &mut KeyboardApp) -> Vec<u8> {
    let surface = app.render_window("keyboard", WIDTH, HEIGHT, SCALE).unwrap();
    let mut bytes = Vec::new();
    surface.write_to_png(&mut Cursor::new(&mut bytes)).unwrap();
    bytes
}

fn pointer_event(kind: PointerKind, point: Point) -> WindowEvent {
    WindowEvent::Pointer {
        window: WindowId(1),
        kind,
        source: InputSource::Pointer,
        x: point.x,
        y: point.y,
    }
}

fn apply_scenario(app: &mut KeyboardApp, name: &str, layout: &str) {
    app.set_layout(layout).unwrap();
    match name {
        "keyboard-standard-shift" | "keyboard-thumbs-shift" => {
            assert!(app.press_label("⇧", f64::from(WIDTH)));
        }
        "keyboard-standard-caps" => {
            assert!(app.press_label("⇪", f64::from(WIDTH)));
        }
        "keyboard-hover" => {
            let frame = app.frame(f64::from(WIDTH)).unwrap();
            let key = frame.find_label("a").unwrap();
            let point = Point::new(
                key.rect.x + key.rect.width / 2.0,
                key.rect.y + key.rect.height / 2.0,
            );
            app.window_event("keyboard", &pointer_event(PointerKind::Motion, point));
        }
        "keyboard-pressed" => {
            let frame = app.frame(f64::from(WIDTH)).unwrap();
            let key = frame.find_label("a").unwrap();
            let point = Point::new(
                key.rect.x + key.rect.width / 2.0,
                key.rect.y + key.rect.height / 2.0,
            );
            app.window_event("keyboard", &pointer_event(PointerKind::Press(0x110), point));
        }
        _ => {}
    }
}

#[test]
fn captured_keyboard_scenarios_match_v1_reference_pixels_through_the_live_app() {
    if std::env::var_os("TINSHELL_PINNED_FONTS").is_none() {
        let exe = std::env::current_exe().unwrap();
        let cache = std::env::temp_dir().join(format!(
            "tinshell-keyboard-reference-cache-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&cache);
        let fonts = format!(
            "{}/../../harness/fixtures/fonts/fonts.conf",
            env!("CARGO_MANIFEST_DIR")
        );
        let output = std::process::Command::new(exe)
            .arg("--exact")
            .arg("reference_tests::captured_keyboard_scenarios_match_v1_reference_pixels_through_the_live_app")
            .arg("--nocapture")
            .env("TINSHELL_PINNED_FONTS", "1")
            .env("FONTCONFIG_FILE", fonts)
            .env("XDG_CACHE_HOME", &cache)
            .output()
            .unwrap();
        let _ = fs::remove_dir_all(&cache);
        assert!(
            output.status.success(),
            "production keyboard reference check failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    // The none captures use the fallback key unit without a monitor width;
    // the remaining captures use the 1440 logical monitor.
    let cases: [(&str, &str, f64); 7] = [
        ("keyboard-standard-none", "standard", 0.0),
        ("keyboard-standard-shift", "standard", 1440.0),
        ("keyboard-standard-caps", "standard", 1440.0),
        ("keyboard-thumbs-none", "thumbs", 0.0),
        ("keyboard-thumbs-shift", "thumbs", 1440.0),
        ("keyboard-hover", "standard", 1440.0),
        ("keyboard-pressed", "standard", 1440.0),
    ];
    for (name, layout, monitor_width) in cases {
        let (dir, mut app) = app_for(name, monitor_width);
        apply_scenario(&mut app, name, layout);
        let png = png_of(&mut app);
        compare_expected(name, &png);
        let _ = fs::remove_dir_all(&dir);
    }
}
