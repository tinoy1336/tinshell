//! Renders deterministic clipboard picker scenario PNGs from the pinned fixtures.

use std::collections::BTreeSet;
use std::path::PathBuf;

use tinshell_clipboard::picker::{PickerRenderState, render_picker_png};
use tinshell_clipboard::store::{ClipboardEntry, ClipboardStore, EntryMime, ImageExt};
use tinshell_clipboard::style::ClipboardStyle;
use tinshell_clipboard::thumbs::ThumbnailStore;
use tinshell_config::ConfigStore;

const FIXED_NOW_MS: i64 = 1_767_268_800_000;

fn fixture_store(name: &str) -> Result<ConfigStore, Box<dyn std::error::Error>> {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/fixtures/config/clipboard.json");
    let dir = PathBuf::from("/tmp/pix2-scratch/config");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("clipboard-{name}.json"));
    std::fs::copy(&fixture, &path)?;
    Ok(ConfigStore::new(
        path,
        tinshell_clipboard::schema(),
        tinshell_clipboard::defaults(),
    ))
}

fn sample_entry(id: &str, entry_id: &str, age_ms: i64) -> Option<ClipboardEntry> {
    match id {
        "text-short" => Some(ClipboardEntry::text(
            entry_id,
            FIXED_NOW_MS - age_ms,
            "fixture text one",
        )),
        "text-long" => Some(ClipboardEntry::text(
            entry_id,
            FIXED_NOW_MS - age_ms,
            "fixture text two with a longer line\nsecond line for preview wrapping",
        )),
        "image" => {
            let mut entry =
                ClipboardEntry::image(entry_id, FIXED_NOW_MS - age_ms, ImageExt::Png, None);
            entry.image_path = Some("image.png".to_string());
            Some(entry)
        }
        _ => None,
    }
}

fn entries(which: &[&str]) -> Vec<ClipboardEntry> {
    let mut out = Vec::new();
    for id in which {
        let age_ms = match *id {
            "text-short" => 0,
            "text-long" => 90_000,
            "image" => 600_000,
            _ => 0,
        };
        if let Some(entry) = sample_entry(id, id, age_ms) {
            out.push(entry);
        }
    }
    out
}

fn scrolled_entries() -> Vec<ClipboardEntry> {
    let mut out = Vec::new();
    for index in 0..16i64 {
        let (sample, age) = if index % 2 == 0 {
            ("text-short", 0)
        } else {
            ("text-long", 90_000)
        };
        let id = format!("{sample}-{index}");
        if let Some(entry) = sample_entry(sample, &id, age + index * 60_000) {
            out.push(entry);
        }
    }
    out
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

    let style = ClipboardStyle::from_config(&fixture_store("default")?);
    let data_dir = PathBuf::from("/tmp/pix3-scratch/clipboard-render-data");
    let _ = std::fs::remove_dir_all(&data_dir);
    let fixture_image = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/fixtures/clipboard/fixture-image.png");
    let image_bytes = std::fs::read(fixture_image)?;
    let store = ClipboardStore::new(&data_dir);
    if !store.save_image("image", &image_bytes, ImageExt::Png) {
        return Err("cannot save fixture image".into());
    }
    let mut thumbs = ThumbnailStore::new(store);
    if !thumbs.ensure_thumb("image", ImageExt::Png) {
        return Err("cannot build fixture thumbnail".into());
    }
    type ScenarioSpec = (
        &'static str,
        Vec<&'static str>,
        Vec<&'static str>,
        &'static str,
        Option<usize>,
        f64,
    );
    let scenarios: [ScenarioSpec; 9] = [
        ("clipboard-empty", vec![], vec![], "", Some(0), 0.0),
        (
            "clipboard-history",
            vec!["text-short", "text-long", "image"],
            vec![],
            "",
            Some(0),
            0.0,
        ),
        (
            "clipboard-pinned",
            vec!["text-short", "text-long", "image"],
            vec!["text-long"],
            "",
            Some(0),
            0.0,
        ),
        (
            "clipboard-image-entry",
            vec!["image"],
            vec![],
            "",
            Some(0),
            0.0,
        ),
        (
            "clipboard-search-query",
            vec!["text-short", "text-long", "image"],
            vec![],
            "fixture",
            Some(0),
            0.0,
        ),
        (
            "clipboard-search-empty",
            vec!["text-short", "text-long", "image"],
            vec![],
            "no-match",
            Some(0),
            0.0,
        ),
        (
            "clipboard-row-selected",
            vec!["text-short", "text-long"],
            vec![],
            "",
            Some(1),
            0.0,
        ),
        (
            "clipboard-row-hover",
            vec!["text-short", "text-long"],
            vec![],
            "",
            Some(0),
            0.0,
        ),
        ("clipboard-scrolled", vec![], vec![], "", Some(0), 120.0),
    ];
    for (name, ids, pins, query, selected, scroll_offset) in scenarios {
        let entries = if name == "clipboard-scrolled" {
            scrolled_entries()
        } else {
            entries(&ids)
        };
        let pinned: BTreeSet<String> = pins.iter().map(|id| id.to_string()).collect();
        let mut state = PickerRenderState {
            thumbs: None,
            style: &style,
            entries: &entries,
            pinned: &pinned,
            query,
            query_cursor: query.chars().count(),
            search_focused: false,
            selected,
            hovered_row: None,
            hovered_control: None,
            focused_control: None,
            scroll_offset,
            monitor_width: 1000.0,
            monitor_height: 768.0,
            now_ms: FIXED_NOW_MS,
            tz_offset_seconds: 0,
            gifs: None,
        };
        state.thumbs = Some(&mut thumbs);
        let png = render_picker_png(&mut state, 2.0)?;
        let path = out.join(format!("{name}.png"));
        std::fs::write(&path, png)?;
        println!("{}", path.display());
    }
    let _ = EntryMime::Text;
    Ok(())
}
