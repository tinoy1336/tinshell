//! Renders deterministic note window states for harness comparison.

use std::path::PathBuf;

use tinshell_draw::Paint;
use tinshell_notes::render::{NoteRenderInput, render_note_png};
use tinshell_notes::style::NotesStyle;
use tinshell_ui::RenderTarget;

fn long_text() -> String {
    (1..=40)
        .map(|n| format!("line {n:02} fixture note text"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn input(text: &str, scroll_offset: f64) -> NoteRenderInput {
    NoteRenderInput {
        text: text.to_string(),
        cursor: text.chars().count(),
        selection: None,
        focused: true,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scroll_indicator_visible: scroll_offset > 0.0,
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("/tmp/tinshell-notes-renders");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--out" {
            out = PathBuf::from(args.next().ok_or("--out requires a directory argument")?);
        } else {
            return Err(format!("unknown argument: {arg}").into());
        }
    }
    std::fs::create_dir_all(&out)?;
    let style = NotesStyle {
        font_size: 23.333333,
        text: Paint::from_rgb8(255, 255, 255, 1.0),
        caret: Paint::from_rgb8(255, 255, 255, 1.0),
        panel_radius: 0.0,
        ..NotesStyle::default()
    };
    let empty = input("", 0.0);
    let editing = input("fixture note", 0.0);
    let long = input(&long_text(), 240.0);
    let scenarios: [(&str, NoteRenderInput, f64, f64); 5] = [
        ("notes-empty", empty, 250.0, 250.0),
        ("notes-editing", editing.clone(), 250.0, 250.0),
        ("notes-window-small", editing.clone(), 250.0, 250.0),
        ("notes-window-large", editing, 520.0, 420.0),
        ("notes-scroll", long, 250.0, 250.0),
    ];
    for (name, frame, width, height) in scenarios {
        let target = RenderTarget::new(width, height, 2.0);
        let bytes = render_note_png(&style, &frame, target)?;
        let path = out.join(format!("{name}.png"));
        std::fs::write(&path, bytes)?;
        println!("{}", path.display());
    }
    Ok(())
}
