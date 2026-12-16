//! Renders deterministic clipboard picker scenario PNGs from the pinned fixtures.

use std::collections::BTreeSet;
use std::path::PathBuf;

use tinshell_clipboard::picker::{PickerRenderState, render_picker_png};
use tinshell_clipboard::store::{ClipboardEntry, EntryMime, ImageExt};
use tinshell_clipboard::style::ClipboardStyle;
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

fn entries(which: &[&str]) -> Vec<ClipboardEntry> {
    let mut out = Vec::new();
    for id in which {
        match *id {
            "text-short" => out.push(ClipboardEntry::text(
                "text-short",
                FIXED_NOW_MS,
                "fixture text one",
            )),
            "text-long" => out.push(ClipboardEntry::text(
                "text-long",
                FIXED_NOW_MS - 90_000,
                "fixture text two with a longer line\nsecond line for preview wrapping",
            )),
            "image" => out.push(ClipboardEntry::image(
                "image",
                FIXED_NOW_MS - 600_000,
                ImageExt::Png,
                None,
            )),
            _ => {}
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
    let scenarios: [(&str, Vec<&str>, Vec<&str>, &str); 6] = [
        ("clipboard-empty", vec![], vec![], ""),
        (
            "clipboard-history",
            vec!["text-short", "text-long", "image"],
            vec![],
            "",
        ),
        (
            "clipboard-pinned",
            vec!["text-short", "text-long", "image"],
            vec!["text-long"],
            "",
        ),
        ("clipboard-image-entry", vec!["image"], vec![], ""),
        (
            "clipboard-search-query",
            vec!["text-short", "text-long", "image"],
            vec![],
            "fixture",
        ),
        (
            "clipboard-search-empty",
            vec!["text-short", "text-long", "image"],
            vec![],
            "no-match",
        ),
    ];
    for (name, ids, pins, query) in scenarios {
        let entries = entries(&ids);
        let pinned: BTreeSet<String> = pins.iter().map(|id| id.to_string()).collect();
        let mut state = PickerRenderState {
            style: &style,
            entries: &entries,
            pinned: &pinned,
            query,
            search_focused: false,
            selected: None,
            hovered_row: None,
            hovered_control: None,
            focused_control: None,
            scroll_offset: 0.0,
            monitor_width: 1000.0,
            monitor_height: 768.0,
            now_ms: FIXED_NOW_MS,
            tz_offset_seconds: 0,
            thumbs: None,
        };
        let png = render_picker_png(&mut state, 2.0)?;
        let path = out.join(format!("{name}.png"));
        std::fs::write(&path, png)?;
        println!("{}", path.display());
    }
    let _ = EntryMime::Text;
    Ok(())
}
