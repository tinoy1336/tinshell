//! Deterministic PNG rendering for the slice surfaces.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_draw::{Canvas, Paint};
use tinshell_theme::Theme;

use crate::card::{CARD_HEIGHT, CARD_WIDTH, CardState, draw_card};
use crate::clock::{ClockState, DialTime};
use crate::config::{ClockLayout, ClockMode, SliceConfig};
use crate::dock::{DockGeometry, DockState, draw_dock};
use crate::menu::{MenuGeometry, MenuState, draw_menu};

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("scale must be finite and positive: {0}")]
    InvalidScale(f64),
    #[error("cairo error: {0}")]
    Cairo(String),
    #[error("io error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceFilter {
    All,
    Dock,
    Menu,
    Card,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedFile {
    pub name: &'static str,
    pub path: PathBuf,
    pub width: i32,
    pub height: i32,
}

fn validate_scale(scale: f64) -> Result<(), RenderError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(RenderError::InvalidScale(scale));
    }
    Ok(())
}

fn pixel_size(width: f64, height: f64, scale: f64) -> Result<(i32, i32), RenderError> {
    validate_scale(scale)?;
    Ok((
        (width * scale).round() as i32,
        (height * scale).round() as i32,
    ))
}

fn empty_surface(
    width: f64,
    height: f64,
    scale: f64,
) -> Result<(ImageSurface, cairo::Context), RenderError> {
    let (px_w, px_h) = pixel_size(width, height, scale)?;
    let (surface, cr) =
        Canvas::new_surface(px_w, px_h).map_err(|e| RenderError::Cairo(e.to_string()))?;
    cr.scale(scale, scale);
    let canvas = Canvas::new(&cr);
    canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
    Ok((surface, cr))
}

/// Render the dock pill at the requested scale.
pub fn render_dock(
    config: &SliceConfig,
    state: &DockState,
    scale: f64,
) -> Result<ImageSurface, RenderError> {
    let geometry = DockGeometry::for_count(config, state.applets.len());
    let (surface, cr) = empty_surface(geometry.width, geometry.height, scale)?;
    let canvas = Canvas::new(&cr);
    draw_dock(config, &canvas, state);
    surface.flush();
    Ok(surface)
}

/// Render the dock menu at the requested scale.
pub fn render_menu(
    config: &SliceConfig,
    state: &MenuState,
    scale: f64,
) -> Result<ImageSurface, RenderError> {
    let geometry = MenuGeometry::for_rows(config, state.rows.len());
    let (surface, cr) = empty_surface(geometry.surface_width, geometry.surface_height, scale)?;
    let canvas = Canvas::new(&cr);
    draw_menu(config, &canvas, state);
    surface.flush();
    Ok(surface)
}

/// Render the floating card window at the requested scale.
pub fn render_card(
    config: &SliceConfig,
    state: &CardState,
    theme: &Theme,
    scale: f64,
) -> Result<ImageSurface, RenderError> {
    let (surface, cr) = empty_surface(CARD_WIDTH, CARD_HEIGHT, scale)?;
    let canvas = Canvas::new(&cr);
    draw_card(config, &canvas, state, theme);
    surface.flush();
    Ok(surface)
}

/// Write one surface as a PNG file.
pub fn write_png(surface: &ImageSurface, path: &Path) -> Result<(), RenderError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| RenderError::Io(e.to_string()))?;
    }
    let mut file = File::create(path).map_err(|e| RenderError::Io(e.to_string()))?;
    surface
        .write_to_png(&mut file)
        .map_err(|e| RenderError::Io(e.to_string()))
}

fn dock_with_mode(mut config: SliceConfig, mode: ClockMode, layout: ClockLayout) -> SliceConfig {
    config.appearance.clock.mode = mode;
    config.appearance.clock.digital_layout = layout;
    config
}

/// Every deterministic slice render and its scenario name.
pub fn render_all(
    out_dir: &Path,
    config: &SliceConfig,
    scale: f64,
    filter: SurfaceFilter,
) -> Result<Vec<RenderedFile>, RenderError> {
    validate_scale(scale)?;
    fs::create_dir_all(out_dir).map_err(|e| RenderError::Io(e.to_string()))?;
    let theme = Theme::builtin();
    let mut rendered = Vec::new();
    let mut write = |name: &'static str, surface: ImageSurface| -> Result<(), RenderError> {
        let path = out_dir.join(name);
        write_png(&surface, &path)?;
        rendered.push(RenderedFile {
            name,
            path,
            width: surface.width(),
            height: surface.height(),
        });
        Ok(())
    };

    if matches!(filter, SurfaceFilter::All | SurfaceFilter::Dock) {
        let base_state = DockState::sample();
        write(
            "dock-pill-default.png",
            render_dock(config, &DockState::sample_brightness(), scale)?,
        )?;
        write(
            "slice-clock-digital-stacked.png",
            render_dock(config, &base_state, scale)?,
        )?;

        let one_line = dock_with_mode(config.clone(), ClockMode::Digital, ClockLayout::OneLine);
        write(
            "slice-clock-digital-one-line.png",
            render_dock(&one_line, &base_state, scale)?,
        )?;

        let analogue = dock_with_mode(config.clone(), ClockMode::Analogue, ClockLayout::Stacked);
        write(
            "slice-clock-analogue-stacked.png",
            render_dock(&analogue, &base_state, scale)?,
        )?;

        let clean = dock_with_mode(config.clone(), ClockMode::Clean, ClockLayout::Stacked);
        write(
            "slice-clock-clean-stacked.png",
            render_dock(&clean, &base_state, scale)?,
        )?;

        let mut readout = base_state.clone();
        readout.clock.readout = Some("72".to_string());
        write(
            "slice-clock-transient-volume.png",
            render_dock(config, &readout, scale)?,
        )?;

        let mut hover = base_state.clone();
        hover.clock.hovered = true;
        write("slice-clock-hover.png", render_dock(config, &hover, scale)?)?;

        let mut active = base_state.clone();
        active.clock.active = true;
        write(
            "slice-clock-active.png",
            render_dock(config, &active, scale)?,
        )?;
    }

    if matches!(filter, SurfaceFilter::All | SurfaceFilter::Menu) {
        let open = MenuState::sample_wifi(config);
        write(
            "slice-menu-wifi-open.png",
            render_menu(config, &open, scale)?,
        )?;
        let hover = MenuState::sample_wifi_hover(config);
        write(
            "slice-menu-wifi-row-hover.png",
            render_menu(config, &hover, scale)?,
        )?;
    }

    if matches!(filter, SurfaceFilter::All | SurfaceFilter::Card) {
        let state = CardState::sample();
        write(
            "files-card-default.png",
            render_card(config, &state, &theme, scale)?,
        )?;
    }

    Ok(rendered)
}

/// Fixed clock reading used by every deterministic render.
pub fn fixed_render_clock() -> ClockState {
    ClockState::resting(DialTime::fixed(12, 0, 0))
}

/// Convenience wrapper for one dock surface render used by tests.
pub fn render_dock_default_pixels(
    config: &SliceConfig,
    state: &DockState,
    scale: f64,
) -> Result<Vec<u8>, RenderError> {
    let surface = render_dock(config, state, scale)?;
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(data))
        .map_err(|e| RenderError::Cairo(e.to_string()))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_out_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "tinshell-slice-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn renders_are_byte_identical_between_runs() {
        let config = SliceConfig::default();
        let state = DockState::sample();
        let first = render_dock_default_pixels(&config, &state, 2.0).unwrap();
        let second = render_dock_default_pixels(&config, &state, 2.0).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn render_scale_controls_pixel_dimensions() {
        let config = SliceConfig::default();
        let state = DockState::sample();
        let one = render_dock(&config, &state, 1.0).unwrap();
        assert_eq!((one.width(), one.height()), (114, 140));
        let two = render_dock(&config, &state, 2.0).unwrap();
        assert_eq!((two.width(), two.height()), (228, 280));
        let menu = MenuState::sample_wifi(&config);
        let menu_two = render_menu(&config, &menu, 2.0).unwrap();
        assert_eq!((menu_two.width(), menu_two.height()), (760, 840));
        let card = render_card(&config, &CardState::sample(), &Theme::builtin(), 2.0).unwrap();
        assert_eq!((card.width(), card.height()), (640, 330));
        assert!(matches!(
            render_dock(&config, &state, 0.0),
            Err(RenderError::InvalidScale(0.0))
        ));
        assert!(matches!(
            render_dock(&config, &state, f64::NAN),
            Err(RenderError::InvalidScale(_))
        ));
    }

    #[test]
    fn render_all_writes_expected_files_and_repeatable_png_bytes() {
        let config = SliceConfig::default();
        let dir_a = temp_out_dir("a");
        let dir_b = temp_out_dir("b");
        let files_a = render_all(&dir_a, &config, 2.0, SurfaceFilter::All).unwrap();
        let files_b = render_all(&dir_b, &config, 2.0, SurfaceFilter::All).unwrap();
        let names: Vec<&str> = files_a.iter().map(|file| file.name).collect();
        assert!(names.contains(&"dock-pill-default.png"));
        assert!(names.contains(&"slice-clock-digital-stacked.png"));
        assert!(names.contains(&"slice-clock-digital-one-line.png"));
        assert!(names.contains(&"slice-clock-analogue-stacked.png"));
        assert!(names.contains(&"slice-clock-clean-stacked.png"));
        assert!(names.contains(&"slice-clock-transient-volume.png"));
        assert!(names.contains(&"slice-menu-wifi-open.png"));
        assert!(names.contains(&"files-card-default.png"));
        assert!(!names.iter().any(|name| name.starts_with("dock-clock-")));
        assert!(!names.iter().any(|name| name.starts_with("dock-menu-")));
        assert_eq!(files_a.len(), files_b.len());
        for (a, b) in files_a.iter().zip(files_b.iter()) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.width, b.width);
            assert_eq!(a.height, b.height);
            let bytes_a = fs::read(&a.path).unwrap();
            let bytes_b = fs::read(&b.path).unwrap();
            assert_eq!(bytes_a, bytes_b, "PNG bytes differ for {}", a.name);
            assert_eq!(&bytes_a[..8], b"\x89PNG\r\n\x1a\n");
        }
        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn surface_filter_writes_only_requested_surface() {
        let config = SliceConfig::default();
        let dir = temp_out_dir("filter");
        let menu = render_all(&dir, &config, 2.0, SurfaceFilter::Menu).unwrap();
        assert_eq!(menu.len(), 2);
        assert!(menu.iter().all(|file| file.name.starts_with("slice-menu-")));
        let _ = fs::remove_dir_all(&dir);
    }

    fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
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
    fn committed_slice_references_match_zero_diff() {
        let config = SliceConfig::default();
        let dir = temp_out_dir("expected");
        render_all(&dir, &config, 2.0, SurfaceFilter::All).unwrap();
        for id in [
            "dock-pill-default",
            "files-card-default",
            "slice-clock-digital-stacked",
            "slice-clock-digital-one-line",
            "slice-clock-analogue-stacked",
            "slice-clock-clean-stacked",
            "slice-clock-transient-volume",
            "slice-clock-hover",
            "slice-clock-active",
        ] {
            let expected_path = format!(
                "{}/../../harness/expected/v1/{id}.png",
                env!("CARGO_MANIFEST_DIR")
            );
            let expected_bytes = fs::read(&expected_path).unwrap();
            let (expected_w, expected_h, expected) = decode(&expected_bytes);
            let actual_bytes = fs::read(dir.join(format!("{id}.png"))).unwrap();
            let (actual_w, actual_h, actual) = decode(&actual_bytes);
            assert_eq!((actual_w, actual_h), (expected_w, expected_h), "{id}");
            let differing = expected
                .chunks_exact(4)
                .zip(actual.chunks_exact(4))
                .filter(|(left, right)| left != right)
                .count();
            assert_eq!(differing, 0, "expected zero differing pixels for {id}");
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
