//! Production renderer checks against committed v1 reference images.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use tinshell_config::ConfigStore;
use tinshell_ui::{RenderTarget, UiStyle, load_still};

use crate::render::{MediaHover, MediaRenderInput, render_media_png};
use crate::style::MediaStyle;
use crate::window::{MediaWindowMode, MediaWindowSpec, MediaWindowState};
use crate::zoom::ZoomAction;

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
    let expected_bytes = std::fs::read(&expected_path).unwrap_or_else(|error| {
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

#[test]
fn captured_media_scenarios_match_v1_reference_pixels() {
    let config =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../harness/fixtures/config/media.json");
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../harness/fixtures/media/still.png");
    let audio =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../harness/fixtures/media/audio.wav");
    let store = ConfigStore::new(&config, crate::schema(), crate::defaults());
    let style = MediaStyle::from_store(&store);
    let ui = UiStyle::builtin();
    let (width, height) = (670.0, 380.0);
    let fixture_path = fixture.to_string_lossy().into_owned();
    let still = load_still(&fixture).unwrap();
    for name in [
        "media-image",
        "media-zoom-in",
        "media-zoom-out",
        "media-audio",
    ] {
        let mut state = MediaWindowState::new(
            MediaWindowSpec::new(0, width, height),
            PathBuf::from("/tmp"),
        );
        state.configure(width, height, 1.0);
        if name == "media-audio" {
            state.empty = false;
            state.mode = MediaWindowMode::Transport;
            state.path = audio.to_string_lossy().into_owned();
            state.apply_position(Some(0.0), Some(2.0));
            state.controls.visible = true;
            state.controls.opacity = 1.0;
        } else {
            state.load(&fixture_path);
        }
        if name == "media-zoom-in" {
            state.set_zoom(ZoomAction::In);
        } else if name == "media-zoom-out" {
            state.set_zoom(ZoomAction::Out);
        } else if name != "media-audio" {
            state.view_w = 0.0;
        }
        let input = MediaRenderInput {
            state: &state,
            style: &style,
            ui: &ui,
            still: (name != "media-audio").then_some(&still),
            hover: MediaHover::default(),
            width,
            height,
        };
        let target = RenderTarget::new(width, height, 2.0);
        let bytes = render_media_png(&input, target).unwrap();
        compare_expected(name, &bytes);
    }
}
