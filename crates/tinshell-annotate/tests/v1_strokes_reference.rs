//! Pixel comparison of the Rust stroke renderer with a tinshell v1 Cairo
//! reference capture. The fixture is synthetic strokes over a solid fill,
//! written by the v1 `renderStroke` path.

use std::path::Path;

use tinshell_annotate::export::{load_image, render_composite};
use tinshell_annotate::tools::Stroke;
use tinshell_draw::{Paint, Rect};
use tinshell_ui::{HeadlessSurface, RenderTarget};

fn reference_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v1-strokes-cairo.png")
}

fn base_surface() -> cairo::ImageSurface {
    HeadlessSurface::render(RenderTarget::new(240.0, 160.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 240.0, 160.0),
            Paint::new(20.0 / 255.0, 40.0 / 255.0, 60.0 / 255.0, 1.0),
        );
    })
    .unwrap()
}

fn strokes() -> Vec<Stroke> {
    vec![
        Stroke::Freehand {
            colour: "#8ab5f7".into(),
            width: 9.0,
            points: vec![[20.0, 20.0]],
            highlighter: false,
        },
        Stroke::Freehand {
            colour: "#ef5350".into(),
            width: 6.0,
            points: vec![[20.0, 40.0], [50.0, 60.0], [90.0, 38.0], [130.0, 70.0]],
            highlighter: false,
        },
        Stroke::Freehand {
            colour: "#fbc02d".into(),
            width: 8.0,
            points: vec![[20.0, 80.0], [120.0, 82.0], [220.0, 86.0]],
            highlighter: true,
        },
        Stroke::Arrow {
            colour: "#66bb6a".into(),
            width: 5.0,
            from: [30.0, 120.0],
            to: [150.0, 110.0],
        },
        Stroke::Rect {
            colour: "#42a5f5".into(),
            width: 4.0,
            from: [160.0, 20.0],
            to: [220.0, 70.0],
            ellipse: false,
        },
        Stroke::Rect {
            colour: "#262626".into(),
            width: 5.0,
            from: [160.0, 90.0],
            to: [230.0, 140.0],
            ellipse: true,
        },
        Stroke::Text {
            colour: "#e6e6e6".into(),
            width: 9.0,
            pos: [20.0, 128.0],
            text: "Hi!".into(),
            font_size: 24.0,
        },
    ]
}

fn raw_pixels(surface: &cairo::ImageSurface) -> Vec<u8> {
    surface.flush();
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(data))
        .unwrap();
    bytes
}

#[test]
fn stroke_pixels_match_the_v1_cairo_reference() {
    let reference = load_image(&reference_path()).unwrap();
    let produced = render_composite(&base_surface(), &strokes()).unwrap();
    assert_eq!(
        (produced.width(), produced.height()),
        (reference.width(), reference.height())
    );
    let reference_pixels = raw_pixels(&reference);
    let produced_pixels = raw_pixels(&produced);
    let mut differing = 0usize;
    let stride = reference.stride() as usize;
    let width = reference.width() as usize;
    let height = reference.height() as usize;
    for y in 0..height {
        for x in 0..width {
            let offset = y * stride + x * 4;
            if reference_pixels[offset..offset + 4] != produced_pixels[offset..offset + 4] {
                differing += 1;
            }
        }
    }
    assert_eq!(
        differing, 0,
        "{differing} pixels differ from the v1 reference"
    );
}

#[test]
fn stroke_geometry_without_text_matches_the_v1_reference_exactly() {
    let reference = load_image(&reference_path()).unwrap();
    let full = render_composite(&base_surface(), &strokes()).unwrap();
    let mut without_text = strokes();
    without_text.pop();
    let produced = render_composite(&base_surface(), &without_text).unwrap();
    let reference_pixels = raw_pixels(&reference);
    let full_pixels = raw_pixels(&full);
    let produced_pixels = raw_pixels(&produced);
    let stride = reference.stride() as usize;
    let width = reference.width() as usize;
    let height = reference.height() as usize;
    // The text stroke occupies the bottom-left region. Everywhere the full
    // reference equals the Rust full render, the no-text comparison must also
    // hold; text pixels are the only expected source of a font-option delta.
    let mut geometry_diff = 0usize;
    let mut text_diff = 0usize;
    for y in 0..height {
        for x in 0..width {
            let offset = y * stride + x * 4;
            let ref_px = &reference_pixels[offset..offset + 4];
            let full_px = &full_pixels[offset..offset + 4];
            if ref_px != full_px {
                if y >= 126 && x < 90 {
                    text_diff += 1;
                } else {
                    geometry_diff += 1;
                }
            } else if ref_px != &produced_pixels[offset..offset + 4] && y < 126 {
                geometry_diff += 1;
            }
        }
    }
    assert_eq!(geometry_diff, 0, "{geometry_diff} non-text pixels differ");
    assert_eq!(
        text_diff, 0,
        "{text_diff} text pixels differ from the v1 reference"
    );
}
