//! Renders deterministic portal chooser scenario PNGs from the pinned fixtures.
//!
//! Requests enter through `PortalBackend::start_request` with D-Bus option
//! maps, state changes go through the pointer router and chooser methods, and
//! frames render through `render_chooser_surface`, matching the live app.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tinshell_app::{InputSource, PointerKind, WindowEvent, WindowId};
use tinshell_paths::{MapEnv, Paths};
use tinshell_portal::chooser::ChooserMode;
use tinshell_portal::dbus::DbusValue;
use tinshell_portal::pointer::{ChooserHit, PortalPointerState, handle_pointer, hit_test};
use tinshell_portal::render::{ChooserHover, ChooserLayout, render_chooser_surface};
use tinshell_portal::request::PortalBackend;
use tinshell_portal::window::Focus;
use tinshell_services::ServiceNames;

struct Scenario {
    name: &'static str,
    mode: ChooserMode,
    options: BTreeMap<String, DbusValue>,
    large: bool,
}

#[cfg_attr(not(test), allow(dead_code))]
struct RenderedScenario {
    name: &'static str,
    png: Vec<u8>,
    hover: ChooserHover,
    picked: Vec<String>,
    scroll_offset: f64,
    path_editing: bool,
    path_text: String,
    path_selection: Option<(usize, usize)>,
    focus: Focus,
}

fn fixed_mtime() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_767_268_800)
}

fn copy_tree(src: &Path, dst: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
            let file = File::options().write(true).open(&to)?;
            file.set_modified(fixed_mtime())?;
        }
    }
    let dir = File::open(dst)?;
    dir.set_modified(fixed_mtime())?;
    Ok(())
}

fn fixture_paths(
    base: &Path,
    fixture: &str,
    root_name: &str,
) -> Result<(Paths, PathBuf), Box<dyn std::error::Error>> {
    let root = base.join(root_name);
    std::fs::create_dir_all(base)?;
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let listing = root.join("fixture");
    let empty = root.join("empty");
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&empty)?;
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/fixtures/portal")
        .join(fixture);
    copy_tree(&src, &listing)?;
    let subdir = listing.join("subdir");
    if !subdir.exists() {
        let file = File::create(&subdir)?;
        file.set_modified(fixed_mtime())?;
    }
    let paths = Paths::resolve(
        &MapEnv::new()
            .with("HOME", home.to_string_lossy())
            .with("XDG_CONFIG_HOME", root.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", root.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", root.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", root.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", root.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", root.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", root.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                root.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", root.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                root.join("crash.log").to_string_lossy(),
            ),
    )?;
    Ok((paths, root))
}

fn text(value: &str) -> DbusValue {
    DbusValue::String(value.to_string())
}

fn glob_filter(name: &str, pattern: &str) -> DbusValue {
    DbusValue::Array(vec![DbusValue::Struct(vec![
        text(name),
        DbusValue::Array(vec![DbusValue::Struct(vec![
            DbusValue::UInt32(0),
            text(pattern),
        ])]),
    ])])
}

fn open_options(folder: &str) -> BTreeMap<String, DbusValue> {
    let mut map = BTreeMap::new();
    map.insert("title".to_string(), text("Open File"));
    map.insert("accept_label".to_string(), text("Open"));
    map.insert("current_folder".to_string(), text(folder));
    map
}

fn scenarios(listing: &Path, empty: &Path, listing_large: &Path) -> Vec<Scenario> {
    let listing = listing.to_string_lossy().into_owned();
    let empty = empty.to_string_lossy().into_owned();
    let listing_large = listing_large.to_string_lossy().into_owned();
    let mut save = BTreeMap::new();
    save.insert("title".to_string(), text("Save File"));
    save.insert("accept_label".to_string(), text("Save"));
    save.insert("current_folder".to_string(), text(&listing));
    save.insert("current_name".to_string(), text("fixture-output.txt"));
    save.insert("filters".to_string(), glob_filter("Text files", "*.txt"));
    let mut accept_enabled = open_options(&listing);
    accept_enabled.insert("filters".to_string(), glob_filter("PNG images", "*.png"));
    accept_enabled.insert(
        "current_file".to_string(),
        text(&format!("{listing}/b-second.png")),
    );
    let mut accept_disabled = open_options(&listing);
    accept_disabled.insert("filters".to_string(), glob_filter("PNG images", "*.png"));
    vec![
        Scenario {
            name: "portal-listing",
            mode: ChooserMode::OpenFile,
            options: open_options(&listing),
            large: false,
        },
        Scenario {
            name: "portal-empty",
            mode: ChooserMode::OpenFile,
            options: open_options(&empty),
            large: false,
        },
        Scenario {
            name: "portal-error",
            mode: ChooserMode::OpenFile,
            options: open_options("/root"),
            large: false,
        },
        Scenario {
            name: "portal-save",
            mode: ChooserMode::SaveFile,
            options: save,
            large: false,
        },
        Scenario {
            name: "portal-accept-enabled",
            mode: ChooserMode::OpenFile,
            options: accept_enabled,
            large: false,
        },
        Scenario {
            name: "portal-accept-disabled",
            mode: ChooserMode::OpenFile,
            options: accept_disabled,
            large: false,
        },
        Scenario {
            name: "portal-selected",
            mode: ChooserMode::OpenFile,
            options: open_options(&listing),
            large: false,
        },
        Scenario {
            name: "portal-path-edit",
            mode: ChooserMode::OpenFile,
            options: open_options(&listing),
            large: false,
        },
        Scenario {
            name: "portal-cancel-hover",
            mode: ChooserMode::OpenFile,
            options: open_options(&listing),
            large: false,
        },
        Scenario {
            name: "portal-row-hover",
            mode: ChooserMode::OpenFile,
            options: open_options(&listing),
            large: false,
        },
        Scenario {
            name: "portal-scrolled",
            mode: ChooserMode::OpenFile,
            options: open_options(&listing_large),
            large: true,
        },
    ]
}

fn pointer_event(kind: PointerKind, x: f64, y: f64) -> WindowEvent {
    WindowEvent::Pointer {
        window: WindowId(0),
        kind,
        source: InputSource::Pointer,
        x,
        y,
    }
}

fn move_pointer(
    window: &mut tinshell_portal::window::ChooserWindow,
    pointer: &mut PortalPointerState,
    x: f64,
    y: f64,
) {
    handle_pointer(window, pointer, &pointer_event(PointerKind::Motion, x, y));
}

fn click(
    window: &mut tinshell_portal::window::ChooserWindow,
    pointer: &mut PortalPointerState,
    x: f64,
    y: f64,
) {
    handle_pointer(
        window,
        pointer,
        &pointer_event(PointerKind::Press(0x110), x, y),
    );
    handle_pointer(
        window,
        pointer,
        &pointer_event(PointerKind::Release(0x110), x, y),
    );
}

fn leave(window: &mut tinshell_portal::window::ChooserWindow, pointer: &mut PortalPointerState) {
    handle_pointer(
        window,
        pointer,
        &pointer_event(PointerKind::Leave, 0.0, 0.0),
    );
}

fn apply_pointer_scenario(
    window: &mut tinshell_portal::window::ChooserWindow,
    pointer: &mut PortalPointerState,
    name: &str,
) {
    let layout = ChooserLayout::compute(window);
    match name {
        "portal-selected" => {
            let row = layout.row_rect(1, window.scroll_offset);
            click(
                window,
                pointer,
                row.x + row.width / 2.0,
                row.y + row.height / 2.0,
            );
            leave(window, pointer);
        }
        "portal-row-hover" => {
            let row = layout.row_rect(0, window.scroll_offset);
            move_pointer(
                window,
                pointer,
                row.x + row.width / 2.0,
                row.y + row.height / 2.0,
            );
        }
        "portal-cancel-hover" => {
            move_pointer(
                window,
                pointer,
                layout.cancel_button.x + layout.cancel_button.width / 2.0,
                layout.cancel_button.y + layout.cancel_button.height / 2.0,
            );
        }
        "portal-path-edit" => {
            let y = layout.path_area.y + layout.path_area.height / 2.0;
            let mut cursor = layout.path_area.x;
            let mut bar = None;
            while cursor < layout.path_area.right() {
                if hit_test(window, false, cursor, y) == ChooserHit::PathBar {
                    bar = Some(cursor);
                    break;
                }
                cursor += 1.0;
            }
            if let Some(x) = bar {
                click(window, pointer, x, y);
            } else {
                window.begin_path_edit();
            }
            let shown = window
                .display_path
                .clone()
                .unwrap_or_else(|| window.path.clone());
            window.path_input.set_text(shown);
            window.path_input.select_all();
        }
        "portal-scrolled" => {
            handle_pointer(
                window,
                pointer,
                &pointer_event(
                    PointerKind::Axis {
                        dx: 0.0,
                        dy: 200.0 / 3.0,
                    },
                    layout.listing.x + 40.0,
                    layout.listing.y + 80.0,
                ),
            );
        }
        _ => {}
    }
}

fn render_scenarios(
    base: &Path,
    out: &Path,
) -> Result<Vec<RenderedScenario>, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(out)?;
    let (paths, root) = fixture_paths(base, "listing", "portal")?;
    let (paths_large, root_large) = fixture_paths(base, "listing-large", "portal-large")?;
    let listing = root.join("fixture");
    let empty = root.join("empty");
    let listing_large = root_large.join("fixture");
    let mut backend = PortalBackend::new(ServiceNames::development("portal"), paths);
    let mut backend_large =
        PortalBackend::new(ServiceNames::development("portal-large"), paths_large);
    let mut rendered = Vec::new();
    for (index, scenario) in scenarios(&listing, &empty, &listing_large)
        .into_iter()
        .enumerate()
    {
        let handle = format!("/org/freedesktop/portal/desktop/request/1_2/harness_{index}");
        let target_backend = if scenario.large {
            &mut backend_large
        } else {
            &mut backend
        };
        let target_root = if scenario.large { &root_large } else { &root };
        target_backend.start_request(
            scenario.mode,
            handle.clone(),
            "harness".to_string(),
            String::new(),
            String::new(),
            &scenario.options,
            ":1.1".to_string(),
            index as u32 + 1,
        )?;
        let root_text = target_root.to_string_lossy().into_owned();
        let mut pointer = PortalPointerState::default();
        let (png, hover, picked, scroll_offset, path_editing, path_text, path_selection, focus) = {
            let window = target_backend
                .window_mut(&handle)
                .ok_or("portal fixture request missing")?;
            if let Some(suffix) = window.path.strip_prefix(root_text.as_str()) {
                window.display_path = Some(format!("/tmp/tinshell-harness-portal{suffix}"));
                window.fixture_free_bytes = Some(if scenario.large {
                    64 * 1024 * 1024 - 104 * 1024
                } else {
                    64 * 1024 * 1024
                });
            }
            apply_pointer_scenario(window, &mut pointer, scenario.name);
            let surface = render_chooser_surface(window, &pointer.hover, 2.0)?;
            let mut png = Vec::new();
            surface.write_to_png(&mut png)?;
            (
                png,
                pointer.hover,
                window
                    .picked_entries()
                    .into_iter()
                    .map(|entry| entry.name)
                    .collect::<Vec<String>>(),
                window.scroll_offset,
                window.path_editing,
                window.path_input.text().to_string(),
                window.path_input.selection(),
                window.focus,
            )
        };
        let path = out.join(format!("{}.png", scenario.name));
        std::fs::write(&path, &png)?;
        rendered.push(RenderedScenario {
            name: scenario.name,
            png,
            hover,
            picked,
            scroll_offset,
            path_editing,
            path_text,
            path_selection,
            focus,
        });
        println!("{}", path.display());
    }
    Ok(rendered)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("/tmp/pix2-scratch/renders");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--out" {
            out = PathBuf::from(args.next().ok_or("--out requires a directory argument")?);
        } else {
            return Err(format!("unknown argument: {arg}").into());
        }
    }
    let base = std::env::var_os("TINSHELL_PORTAL_RENDER_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/pix2-scratch/portal"));
    render_scenarios(&base, &out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_base(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "tinshell-portal-render-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface = cairo::ImageSurface::create_from_png(&mut Cursor::new(bytes)).unwrap();
        let width = surface.width();
        let height = surface.height();
        let stride = surface.stride();
        let mut rgba = Vec::new();
        surface
            .with_data(|data| {
                for y in 0..height {
                    for x in 0..width {
                        let offset = (y * stride + x * 4) as usize;
                        rgba.push(data[offset + 2]);
                        rgba.push(data[offset + 1]);
                        rgba.push(data[offset]);
                        rgba.push(data[offset + 3]);
                    }
                }
            })
            .unwrap();
        (width, height, rgba)
    }

    #[test]
    fn captured_portal_scenarios_match_committed_references() {
        let base = temp_base("expected");
        let out = base.join("out");
        let rendered = render_scenarios(&base, &out).unwrap();
        assert_eq!(rendered.len(), 11);
        for scenario in &rendered {
            let expected_path = format!(
                "{}/../../harness/expected/v1/{}.png",
                env!("CARGO_MANIFEST_DIR"),
                scenario.name
            );
            let expected_bytes = std::fs::read(&expected_path).unwrap();
            let (expected_w, expected_h, expected) = decode(&expected_bytes);
            let (actual_w, actual_h, actual) = decode(&scenario.png);
            assert_eq!(
                (actual_w, actual_h),
                (expected_w, expected_h),
                "dimensions differ for {}",
                scenario.name
            );
            let differing = expected
                .chunks_exact(4)
                .zip(actual.chunks_exact(4))
                .filter(|(left, right)| left != right)
                .count();
            assert_eq!(
                differing, 0,
                "expected zero differing pixels for {}",
                scenario.name
            );
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn fixture_states_route_pointer_selection_and_path_edit() {
        let base = temp_base("pointer");
        let out = base.join("out");
        let rendered = render_scenarios(&base, &out).unwrap();
        let find = |name: &str| rendered.iter().find(|item| item.name == name).unwrap();

        let selected = find("portal-selected");
        assert_eq!(selected.picked, vec!["a-first.txt".to_string()]);
        assert_eq!(selected.hover, ChooserHover::default());

        let row_hover = find("portal-row-hover");
        assert_eq!(row_hover.hover.row, Some(0));

        let cancel_hover = find("portal-cancel-hover");
        assert!(cancel_hover.hover.cancel);

        let path_edit = find("portal-path-edit");
        assert!(path_edit.path_editing);
        assert_eq!(path_edit.focus, Focus::Path);
        assert!(
            path_edit
                .path_text
                .starts_with("/tmp/tinshell-harness-portal/")
        );
        assert_eq!(
            path_edit.path_selection,
            Some((0, path_edit.path_text.chars().count()))
        );

        let scrolled = find("portal-scrolled");
        assert!((scrolled.scroll_offset - 200.0).abs() < 0.01);
        let _ = std::fs::remove_dir_all(base);
    }
}
