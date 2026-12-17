//! Renders deterministic file browser states for harness comparison.

use std::path::PathBuf;

use tinshell_files::browser::{BrowserOptions, BrowserWindow, TrashConfig};
use tinshell_files::fs::{DirEntry, EntryKind, FreeSpace, SortPolicy, format_modified};
use tinshell_files::preview::{
    DetailRow, PREVIEW_GLYPH_FOLDER, PreviewContent, PreviewMode, PreviewSession, PreviewSettings,
};
use tinshell_files::render::render_browser_png;
use tinshell_files::style::FilesStyle;

// Fixture paths, sizes, modification time and free space match the pinned
// files fixture in the harness manifest.
const LISTING_DIR: &str = "/tmp/tinshell-harness-files/listing";
const EMPTY_DIR: &str = "/tmp/tinshell-harness-files/empty";
const ERROR_DIR: &str = "/tmp/tinshell-harness-files/missing";
const FIXED_MTIME_MS: u64 = 1_767_268_800_000;
const FIXTURE_FREE_BYTES: u64 = 66_994_176;
const FIXTURE_TOTAL_BYTES: u64 = 67_108_864;

fn entry(dir: &str, name: &str, kind: EntryKind, size: u64) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        display_name: name.to_string(),
        path: format!("{dir}/{name}"),
        kind,
        is_dir: kind == EntryKind::Directory,
        is_symlink: false,
        is_executable: false,
        hidden: name.starts_with('.'),
        size,
        modified_ms: FIXED_MTIME_MS,
    }
}

fn listing_entries() -> Vec<DirEntry> {
    let mut entries = vec![
        entry(LISTING_DIR, "subdir", EntryKind::Directory, 60),
        entry(LISTING_DIR, "alpha.txt", EntryKind::File, 14),
        entry(LISTING_DIR, "beta-image.png", EntryKind::File, 528),
        entry(LISTING_DIR, "empty.txt", EntryKind::File, 0),
    ];
    for index in 1..=12 {
        entries.push(entry(
            LISTING_DIR,
            &format!("entry-{index:02}.txt"),
            EntryKind::File,
            17,
        ));
    }
    entries.push(entry(LISTING_DIR, "gamma.log", EntryKind::File, 19));
    entries.push(entry(LISTING_DIR, "notes.md", EntryKind::File, 20));
    entries.push(entry(LISTING_DIR, ".hidden.txt", EntryKind::File, 15));
    entries
}

fn window(
    path: &str,
    width: f64,
    show_hidden: bool,
    preview: Option<PreviewMode>,
) -> BrowserWindow {
    let preview_settings = match preview {
        Some(mode) => PreviewSettings {
            enabled: true,
            mode,
            width: 260,
        },
        None => PreviewSettings::default(),
    };
    let options = BrowserOptions {
        width,
        height: 390.0,
        style: FilesStyle::default_style(),
        home: "/tmp/tinshell-harness-files/home".to_string(),
        data_home: "/tmp/tinshell-harness-files/data".to_string(),
        preview_settings,
        policy: SortPolicy {
            dirs_first: true,
            show_size: true,
            show_modified: true,
        },
        show_hidden,
        trash: TrashConfig {
            use_trash: true,
            confirm: true,
        },
        reload_debounce_ms: 300,
    };
    let mut window = BrowserWindow::new(1, path, options);
    window.path = path.to_string();
    window.path_bar.set_path(path);
    window.free_space = Some(FreeSpace {
        free: FIXTURE_FREE_BYTES,
        total: FIXTURE_TOTAL_BYTES,
    });
    if preview.is_some() {
        window.preview_session = PreviewSession { enabled: true };
    }
    window
}

fn apply_preview_content(window: &mut BrowserWindow) {
    let Some(current) = window.rows.first().cloned() else {
        return;
    };
    window.preview.current = Some(current.clone());
    window.preview.identity = format!(
        "{}\0{}\0{}",
        current.path, current.size, current.modified_ms
    );
    window.preview.content = PreviewContent::Placeholder {
        glyph: PREVIEW_GLYPH_FOLDER,
        note: "folder",
    };
    window.preview.openable = true;
    window.preview.details = vec![
        DetailRow {
            label: "size".to_string(),
            value: "60 B".to_string(),
        },
        DetailRow {
            label: "modified".to_string(),
            value: format_modified(FIXED_MTIME_MS).unwrap_or_default(),
        },
        DetailRow {
            label: "type".to_string(),
            value: "inode/directory".to_string(),
        },
    ];
}

fn render_scenario(name: &str) -> BrowserWindow {
    match name {
        "files-listing" => {
            let mut window = window(LISTING_DIR, 620.0, false, None);
            window.items = listing_entries();
            window.rerender();
            window
        }
        "files-row-hover" => {
            let mut window = window(LISTING_DIR, 620.0, false, None);
            window.items = listing_entries();
            window.rerender();
            window.hover_row = Some(0);
            window
        }
        "files-empty" => {
            let mut window = window(EMPTY_DIR, 620.0, false, None);
            window.items.clear();
            window.rerender();
            window
        }
        "files-error" => {
            let mut window = window(ERROR_DIR, 705.0, false, None);
            window.items.clear();
            window.rerender();
            window.set_error(Some(
                "Error opening directory '/tmp/tinshell-harness-files/missing': No such file or directory"
                    .to_string(),
            ));
            window
        }
        "files-row-selected" => {
            let mut window = window(LISTING_DIR, 620.0, false, None);
            window.items = listing_entries();
            window.rerender();
            window.selection = Some(1);
            window.update_status();
            window
        }
        "files-preview-side" => {
            let mut window = window(LISTING_DIR, 620.0, false, Some(PreviewMode::Pane));
            window.items = listing_entries();
            window.rerender();
            apply_preview_content(&mut window);
            window
        }
        "files-preview-full" => {
            let mut window = window(LISTING_DIR, 620.0, false, Some(PreviewMode::Full));
            window.items = listing_entries();
            window.rerender();
            apply_preview_content(&mut window);
            window
        }
        "files-hidden-shown" => {
            let mut window = window(LISTING_DIR, 620.0, true, None);
            window.items = listing_entries();
            window.rerender();
            window
        }
        "files-path-edit" => {
            let mut window = window(LISTING_DIR, 620.0, false, None);
            window.items = listing_entries();
            window.rerender();
            window.path_bar.begin_edit();
            window
        }
        "files-scrolled" => {
            let mut window = window(LISTING_DIR, 620.0, false, None);
            window.items = listing_entries();
            window.rerender();
            window.scroll.offset = 220.0;
            window
        }
        other => panic!("unknown files scenario: {other}"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("/tmp/tinshell-files-renders");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--out" {
            out = PathBuf::from(args.next().ok_or("--out requires a directory argument")?);
        } else {
            return Err(format!("unknown argument: {arg}").into());
        }
    }
    std::fs::create_dir_all(&out)?;
    let scenarios = [
        "files-listing",
        "files-row-hover",
        "files-empty",
        "files-error",
        "files-row-selected",
        "files-preview-side",
        "files-preview-full",
        "files-hidden-shown",
        "files-path-edit",
        "files-scrolled",
    ];
    for name in scenarios {
        let window = render_scenario(name);
        let bytes = render_browser_png(&window, 2.0)?;
        let path = out.join(format!("{name}.png"));
        std::fs::write(&path, bytes)?;
        println!("{}", path.display());
    }
    Ok(())
}
