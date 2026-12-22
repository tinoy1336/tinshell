//! Renders deterministic keyboard scenario PNGs from the pinned fixtures.

use std::path::PathBuf;

use tinshell_keyboard::render::render_png;
use tinshell_keyboard::style::KeyboardStyle;

const HEIGHT: f64 = 246.0;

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

    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/fixtures/config/keyboard.json");
    let text = std::fs::read_to_string(&fixture)?;
    let value: serde_json::Value = serde_json::from_str(&text)?;
    let style = KeyboardStyle::from_value(&value);

    let scenarios: [(&str, &str); 7] = [
        ("keyboard-standard-none", "standard"),
        ("keyboard-standard-shift", "standard"),
        ("keyboard-standard-caps", "standard"),
        ("keyboard-thumbs-none", "thumbs"),
        ("keyboard-thumbs-shift", "thumbs"),
        ("keyboard-hover", "standard"),
        ("keyboard-pressed", "standard"),
    ];
    for (name, layout_name) in scenarios {
        let mut view = tinshell_keyboard::render::KeyboardView::new(layout_name);
        view.monitor_width = if name.ends_with("-none") { 0.0 } else { 1440.0 };
        match name {
            "keyboard-standard-shift" | "keyboard-thumbs-shift" => view.shift = true,
            "keyboard-standard-caps" => view.caps = true,
            "keyboard-hover" => {
                let frame = view.frame().ok_or("missing keyboard frame")?;
                view.hovered = frame.find_label("a").map(|key| key.id);
            }
            "keyboard-pressed" => {
                let frame = view.frame().ok_or("missing keyboard frame")?;
                if let Some(key) = frame.find_label("a") {
                    view.pressed.insert(key.id);
                }
            }
            _ => {}
        }
        let png = render_png(&view, &style, HEIGHT, 2.0)?;
        let path = out.join(format!("{name}.png"));
        std::fs::write(&path, png)?;
        println!("{}", path.display());
    }
    Ok(())
}
