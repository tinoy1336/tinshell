//! Renders deterministic media viewer states for harness comparison.

use std::path::{Path, PathBuf};

use tinshell_config::ConfigStore;
use tinshell_media::render::{MediaHover, MediaRenderInput, render_media_png};
use tinshell_media::style::MediaStyle;
use tinshell_media::window::{MediaWindowSpec, MediaWindowState};
use tinshell_media::zoom::ZoomAction;
use tinshell_ui::{RenderTarget, UiStyle, load_still};

fn window_size(store: &ConfigStore) -> (f64, f64) {
    let width = store
        .get("window.width")
        .and_then(|value| value.as_f64())
        .unwrap_or(670.0);
    let height = store
        .get("window.height")
        .and_then(|value| value.as_f64())
        .unwrap_or(380.0);
    (width, height)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("/tmp/xena-scratch/renders");
    let mut config = PathBuf::from("harness/fixtures/config/media.json");
    let mut fixture = PathBuf::from("harness/fixtures/media/still.png");
    let mut scenario = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = PathBuf::from(args.next().ok_or("--out needs a directory")?),
            "--config" => config = PathBuf::from(args.next().ok_or("--config needs a path")?),
            "--fixture" => fixture = PathBuf::from(args.next().ok_or("--fixture needs a path")?),
            "--scenario" => scenario = Some(args.next().ok_or("--scenario needs a name")?),
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    std::fs::create_dir_all(&out)?;
    if !fixture.is_file() {
        return Err(format!("missing fixture still: {}", fixture.display()).into());
    }
    let store = ConfigStore::new(
        &config,
        tinshell_media::schema(),
        tinshell_media::defaults(),
    );
    let style = MediaStyle::from_store(&store);
    let ui = UiStyle::builtin();
    let (width, height) = window_size(&store);
    let fixture_path = fixture.to_string_lossy().into_owned();
    let still = load_still(Path::new(&fixture_path))?;
    let names = ["media-image", "media-zoom-in", "media-zoom-out"];
    for name in names {
        if let Some(ref wanted) = scenario
            && wanted != name
        {
            continue;
        }
        let mut state = MediaWindowState::new(
            MediaWindowSpec::new(0, width, height),
            PathBuf::from("/tmp"),
        );
        state.configure(width, height, 1.0);
        state.load(&fixture_path);
        if name == "media-zoom-in" {
            state.set_zoom(ZoomAction::In);
        } else if name == "media-zoom-out" {
            state.set_zoom(ZoomAction::Out);
        } else {
            // The fit frame renders before the first allocation, so the
            // readout is the bare "fit" text.
            state.view_w = 0.0;
        }
        let input = MediaRenderInput {
            state: &state,
            style: &style,
            ui: &ui,
            still: Some(&still),
            hover: MediaHover::default(),
            width,
            height,
        };
        let target = RenderTarget::new(width, height, 2.0);
        let bytes = render_media_png(&input, target)?;
        let path = out.join(format!("{name}.png"));
        std::fs::write(&path, bytes)?;
        println!("{}", path.display());
    }
    Ok(())
}
