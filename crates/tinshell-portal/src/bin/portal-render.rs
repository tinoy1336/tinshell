//! Renders deterministic portal chooser scenario PNGs from the pinned fixtures.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tinshell_paths::{MapEnv, Paths};
use tinshell_portal::chooser::{ChooserMode, ChooserOptions, Filter, FilterRule, FilterRuleKind};
use tinshell_portal::config::PortalSettings;
use tinshell_portal::render::{ChooserHover, draw_chooser};
use tinshell_portal::window::ChooserWindow;
use tinshell_ui::{HeadlessSurface, RenderTarget};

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
    fixture: &str,
    root_name: &str,
) -> Result<(Paths, PathBuf), Box<dyn std::error::Error>> {
    let base = std::env::var_os("TINSHELL_PORTAL_RENDER_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/pix2-scratch/portal"));
    let root = base.join(root_name);
    std::fs::create_dir_all(&base)?;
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

fn glob_filter(name: &str, pattern: &str) -> Filter {
    Filter {
        name: name.to_string(),
        rules: vec![FilterRule {
            kind: FilterRuleKind::Glob,
            pattern: pattern.to_string(),
        }],
    }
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
    std::fs::create_dir_all(&out)?;
    let (paths, root) = fixture_paths("listing", "portal")?;
    let (paths_large, root_large) = fixture_paths("listing-large", "portal-large")?;
    let listing = root.join("fixture");
    let empty = root.join("empty");
    let listing_large = root_large.join("fixture");

    let scenarios: Vec<(&str, ChooserMode, ChooserOptions)> = vec![
        (
            "portal-listing",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(listing.to_string_lossy().into_owned()),
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-empty",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(empty.to_string_lossy().into_owned()),
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-error",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some("/root".into()),
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-save",
            ChooserMode::SaveFile,
            ChooserOptions {
                title: "Save File".into(),
                accept_label: Some("Save".into()),
                current_folder: Some(listing.to_string_lossy().into_owned()),
                current_name: Some("fixture-output.txt".into()),
                filters: vec![glob_filter("Text files", "*.txt")],
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-accept-enabled",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(listing.to_string_lossy().into_owned()),
                current_file: Some(listing.join("b-second.png").to_string_lossy().into_owned()),
                filters: vec![glob_filter("PNG images", "*.png")],
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-accept-disabled",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(listing.to_string_lossy().into_owned()),
                filters: vec![glob_filter("PNG images", "*.png")],
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-selected",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(listing.to_string_lossy().into_owned()),
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-path-edit",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(listing.to_string_lossy().into_owned()),
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-cancel-hover",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(listing.to_string_lossy().into_owned()),
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-row-hover",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(listing.to_string_lossy().into_owned()),
                ..ChooserOptions::default()
            },
        ),
        (
            "portal-scrolled",
            ChooserMode::OpenFile,
            ChooserOptions {
                title: "Open File".into(),
                accept_label: Some("Open".into()),
                current_folder: Some(listing_large.to_string_lossy().into_owned()),
                ..ChooserOptions::default()
            },
        ),
    ];
    for (name, mode, options) in scenarios {
        let (paths, root) = if name == "portal-scrolled" {
            (&paths_large, &root_large)
        } else {
            (&paths, &root)
        };
        let mut window = ChooserWindow::new(mode, options, PortalSettings::defaults(), paths);
        let actual_root = root.to_string_lossy();
        if let Some(suffix) = window.path.strip_prefix(actual_root.as_ref()) {
            window.display_path = Some(format!("/tmp/tinshell-harness-portal{suffix}"));
            window.fixture_free_bytes = Some(if name == "portal-scrolled" {
                64 * 1024 * 1024 - 104 * 1024
            } else {
                64 * 1024 * 1024
            });
        }
        let mut hover = ChooserHover::default();
        match name {
            "portal-selected" => {
                window.select_row(1, false, false);
            }
            "portal-row-hover" => {
                hover.row = Some(0);
            }
            "portal-scrolled" => {
                window.scroll_offset = 200.0;
            }
            "portal-path-edit" => {
                window.begin_path_edit();
                let shown = window
                    .display_path
                    .clone()
                    .unwrap_or_else(|| window.path.clone());
                window.path_input.set_text(shown);
                window.path_input.select_all();
            }
            "portal-cancel-hover" => {
                hover.cancel = true;
            }
            _ => {}
        }
        let png = HeadlessSurface::render_png(RenderTarget::new(630.0, 420.0, 2.0), |canvas| {
            draw_chooser(canvas, &window, &hover);
        })?;
        let path = out.join(format!("{name}.png"));
        std::fs::write(&path, png)?;
        println!("{}", path.display());
    }
    Ok(())
}
