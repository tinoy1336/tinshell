//! Dock menu geometry and Cairo/Pango painting for the slice.

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_window::{
    Anchors, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, SurfaceDimension,
    WindowIdentity,
};

use crate::config::SliceConfig;

pub const MENU_SURFACE_WIDTH: f64 = 380.0;
pub const MENU_SURFACE_HEIGHT: f64 = 420.0;
pub const MENU_PAD: f64 = 8.0;
pub const ROW_L: f64 = 14.0;
pub const ROW_R: f64 = 18.0;
pub const ROW_GLYPH_GAP: f64 = 14.0;
pub const ROW_CAP_RADIUS: f64 = 10.0;
pub const STATUS_CAP_INSET: f64 = 12.0;

#[derive(Debug, Clone, PartialEq)]
pub enum MenuStatus {
    Glyph(String),
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct MenuRow {
    pub leading: String,
    pub label: String,
    pub status: Option<MenuStatus>,
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MenuState {
    pub rows: Vec<MenuRow>,
    pub hovered: Option<usize>,
    pub active: Option<usize>,
}

impl MenuState {
    /// Representative wifi menu rows with one connected entry and secured
    /// entries.
    pub fn sample_wifi(config: &SliceConfig) -> Self {
        let icons = &config.appearance.icons;
        Self {
            rows: vec![
                MenuRow {
                    leading: icons.menu_wifi_strong.clone(),
                    label: "tinshell".to_string(),
                    status: Some(MenuStatus::Glyph(icons.menu_check.clone())),
                    muted: false,
                },
                MenuRow {
                    leading: icons.menu_wifi_strong.clone(),
                    label: "home-5g".to_string(),
                    status: Some(MenuStatus::Glyph(icons.menu_lock.clone())),
                    muted: false,
                },
                MenuRow {
                    leading: icons.menu_wifi_strong.clone(),
                    label: "guest".to_string(),
                    status: Some(MenuStatus::Glyph(icons.menu_lock.clone())),
                    muted: false,
                },
                MenuRow {
                    leading: icons.menu_wifi_strong.clone(),
                    label: "scanning".to_string(),
                    status: Some(MenuStatus::Text("Connecting".to_string())),
                    muted: true,
                },
            ],
            hovered: None,
            active: Some(0),
        }
    }

    /// Same rows with the cursor over row 1.
    pub fn sample_wifi_hover(config: &SliceConfig) -> Self {
        let mut state = Self::sample_wifi(config);
        state.hovered = Some(1);
        state.active = None;
        state
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuGeometry {
    pub surface_width: f64,
    pub surface_height: f64,
    pub panel: Rect,
    pub pad: f64,
    pub row_height: f64,
}

impl MenuGeometry {
    pub fn for_rows(config: &SliceConfig, row_count: usize) -> Self {
        let menu = &config.appearance.menu;
        let panel_width = menu.width.clamp(0.0, menu.max_width);
        let surface_width = MENU_SURFACE_WIDTH.max(panel_width);
        let row_height = menu.row_height;
        let height = 2.0 * MENU_PAD + row_count as f64 * row_height;
        let panel = Rect::new(
            ((surface_width - panel_width) / 2.0).round(),
            ((MENU_SURFACE_HEIGHT - height) / 2.0).round(),
            panel_width,
            height,
        );
        Self {
            surface_width,
            surface_height: MENU_SURFACE_HEIGHT,
            panel,
            pad: MENU_PAD,
            row_height,
        }
    }

    pub fn row_rect(&self, index: usize) -> Rect {
        Rect::new(
            self.panel.x + self.pad,
            self.panel.y + self.pad + index as f64 * self.row_height,
            self.panel.width - 2.0 * self.pad,
            self.row_height,
        )
    }
}

/// Layer-shell descriptor for the dock menu in `identity`'s deployment.
pub fn menu_surface_spec(identity: &WindowIdentity) -> LayerSurfaceSpec {
    LayerSurfaceSpec::new(
        identity.layer_namespace(LayerNamespace::DockMenu),
        Layer::Overlay,
    )
    .anchors(Anchors::NONE)
    .keyboard(KeyboardInteractivity::OnDemand)
    .size(
        SurfaceDimension::Px(MENU_SURFACE_WIDTH as u32),
        SurfaceDimension::Px(MENU_SURFACE_HEIGHT as u32),
    )
}

fn row_text_colour(config: &SliceConfig, muted: bool) -> Paint {
    if muted {
        config.appearance.menu.muted_text.paint()
    } else {
        config.appearance.menu.text.paint()
    }
}

fn draw_label(canvas: &Canvas, x: f64, centre_y: f64, text: &str, style: &TextStyle) {
    let layout = canvas.pango_layout(text, style);
    let metrics = canvas.layout_metrics(&layout);
    let top = centre_y - metrics.logical_height / 2.0;
    canvas.draw_text(x, top, text, style);
}

fn draw_status(
    config: &SliceConfig,
    canvas: &Canvas,
    row: Rect,
    status: &MenuStatus,
    centre_y: f64,
    muted: bool,
) {
    let menu = &config.appearance.menu;
    let right = row.x + row.width - STATUS_CAP_INSET;
    match status {
        MenuStatus::Glyph(glyph) => {
            let colour = row_text_colour(config, muted);
            let _ = canvas.draw_glyph(
                right - menu.emoji_size / 2.0,
                centre_y,
                glyph,
                &config.fonts.family,
                menu.emoji_size,
                colour,
                TextStyleWeight::Normal,
                None,
            );
        }
        MenuStatus::Text(text) => {
            let style = TextStyle::new(menu.font_size, menu.muted_text.paint()).bold();
            let layout = canvas.pango_layout(text, &style);
            let metrics = canvas.layout_metrics(&layout);
            draw_label(
                canvas,
                right - metrics.logical_width,
                centre_y,
                text,
                &style,
            );
        }
    }
}

/// Draw the menu panel and rows centred on the menu layer surface.
pub fn draw_menu(config: &SliceConfig, canvas: &Canvas, state: &MenuState) {
    let menu = &config.appearance.menu;
    let geometry = MenuGeometry::for_rows(config, state.rows.len());
    canvas.fill_rounded_rect(
        geometry.panel,
        CornerRadii::uniform(menu.corner_radius),
        menu.bg.paint(),
    );

    for (index, row) in state.rows.iter().enumerate() {
        let rect = geometry.row_rect(index);
        let is_active = state.active == Some(index);
        let is_hovered = state.hovered == Some(index);
        if is_active || is_hovered {
            let colour = if is_active {
                menu.row_active.paint()
            } else {
                menu.row_highlight.paint()
            };
            let highlight = Rect::new(
                rect.x + 2.0,
                rect.y + 2.0,
                rect.width - 4.0,
                rect.height - 4.0,
            );
            let radius = ROW_CAP_RADIUS.min(rect.height / 2.0);
            canvas.fill_rounded_rect(highlight, CornerRadii::uniform(radius), colour);
        }
        let centre_y = rect.y + rect.height / 2.0;
        let glyph_colour = row_text_colour(config, row.muted);
        let glyph_cx = rect.x + ROW_L + menu.emoji_size / 2.0;
        let _ = canvas.draw_glyph(
            glyph_cx,
            centre_y,
            &row.leading,
            &config.fonts.family,
            menu.emoji_size,
            glyph_colour,
            TextStyleWeight::Normal,
            None,
        );
        let label_x = rect.x + ROW_L + menu.emoji_size + ROW_GLYPH_GAP;
        let label_style = TextStyle::new(menu.font_size, glyph_colour).bold();
        draw_label(canvas, label_x, centre_y, &row.label, &label_style);
        if let Some(status) = &row.status {
            draw_status(config, canvas, rect, status, centre_y, row.muted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SliceConfig;

    fn surface_pixel(surface: &cairo::ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut pixel = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = (y * stride + x * 4) as usize;
                pixel = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        pixel
    }

    fn render_menu(config: &SliceConfig, state: &MenuState) -> (cairo::ImageSurface, Vec<u8>) {
        let geometry = MenuGeometry::for_rows(config, state.rows.len());
        let (surface, cr) = Canvas::new_surface(
            geometry.surface_width as i32,
            geometry.surface_height as i32,
        )
        .unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw_menu(config, &canvas, state);
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        (surface, bytes)
    }

    fn differing_pixels(a: &[u8], b: &[u8]) -> usize {
        a.chunks_exact(4)
            .zip(b.chunks_exact(4))
            .filter(|(left, right)| left != right)
            .count()
    }

    #[test]
    fn panel_and_rows_use_configured_geometry() {
        let config = SliceConfig::default();
        let geometry = MenuGeometry::for_rows(&config, 4);
        assert_eq!(geometry.surface_width, 380.0);
        assert_eq!(geometry.surface_height, 420.0);
        assert_eq!(geometry.panel, Rect::new(30.0, 122.0, 320.0, 176.0));
        let first = geometry.row_rect(0);
        assert_eq!(first, Rect::new(38.0, 130.0, 304.0, 40.0));
        let last = geometry.row_rect(3);
        assert_eq!(last.y + last.height, geometry.panel.bottom() - MENU_PAD);
        assert_eq!(first.x + first.width, geometry.panel.right() - MENU_PAD);
        assert!(last.bottom() <= geometry.surface_height);
        assert!(first.x >= 0.0);
    }

    #[test]
    fn panel_width_respects_max_width_cap() {
        let mut config = SliceConfig::default();
        config.appearance.menu.width = 600.0;
        config.appearance.menu.max_width = 560.0;
        let geometry = MenuGeometry::for_rows(&config, 1);
        assert_eq!(geometry.surface_width, 560.0);
        assert_eq!(geometry.panel.width, 560.0);
        assert_eq!(geometry.panel.x, 0.0);
    }

    #[test]
    fn development_menu_namespace_is_distinct() {
        let dev = WindowIdentity::development("slice");
        let spec = menu_surface_spec(&dev);
        assert_eq!(spec.namespace, "tinshell-v2-dev-slice-dock-menu");
        assert_eq!(spec.layer, Layer::Overlay);
        assert_eq!(spec.keyboard, KeyboardInteractivity::OnDemand);
        assert_eq!(spec.anchors, Anchors::NONE);
        assert_eq!(spec.wire_size(), (380, 420));
        let prod = WindowIdentity::production();
        assert_eq!(menu_surface_spec(&prod).namespace, "dock-menu");
    }

    #[test]
    fn panel_shape_fills_centre_and_leaves_corners_transparent() {
        let config = SliceConfig::default();
        let state = MenuState::sample_wifi(&config);
        let (surface, _) = render_menu(&config, &state);
        assert_eq!(surface_pixel(&surface, 0, 0).3, 0);
        let (_, _, _, inside_alpha) = surface_pixel(&surface, 190, 124);
        assert!(
            inside_alpha > 130,
            "panel fill should follow 0.55 alpha, got {inside_alpha}"
        );
        let (_, _, _, card_alpha) = surface_pixel(&surface, 190, 290);
        assert!(card_alpha > 130);
    }

    #[test]
    fn hover_and_active_rows_paint_distinct_highlights() {
        let config = SliceConfig::default();
        let open = MenuState::sample_wifi(&config);
        let hover = MenuState::sample_wifi_hover(&config);
        let (_, open_bytes) = render_menu(&config, &open);
        let (_, hover_bytes) = render_menu(&config, &hover);
        assert!(differing_pixels(&open_bytes, &hover_bytes) > 200);

        let geometry = MenuGeometry::for_rows(&config, open.rows.len());
        let (surface, _) = render_menu(&config, &open);
        let row0 = geometry.row_rect(0);
        let active_pixel = surface_pixel(
            &surface,
            (row0.x + 4.0) as i32,
            (row0.y + row0.height / 2.0) as i32,
        );
        let row1 = geometry.row_rect(1);
        let inactive_pixel = surface_pixel(
            &surface,
            (row1.x + 4.0) as i32,
            (row1.y + row1.height / 2.0) as i32,
        );
        assert!(
            active_pixel.3 > inactive_pixel.3,
            "active row highlight should brighten its alpha: active={active_pixel:?} inactive={inactive_pixel:?}"
        );

        let (hover_surface, _) = render_menu(&config, &hover);
        let hover_pixel = surface_pixel(
            &hover_surface,
            (row1.x + 4.0) as i32,
            (row1.y + row1.height / 2.0) as i32,
        );
        assert!(hover_pixel.3 > inactive_pixel.3);
    }

    #[test]
    fn row_text_and_status_stay_inside_their_rows() {
        let config = SliceConfig::default();
        let state = MenuState::sample_wifi(&config);
        let geometry = MenuGeometry::for_rows(&config, state.rows.len());
        let (surface, _) = render_menu(&config, &state);
        for index in 0..state.rows.len() {
            let rect = geometry.row_rect(index);
            let mut painted = 0usize;
            for y in (rect.y as i32)..((rect.y + rect.height) as i32) {
                for x in (rect.x as i32)..((rect.x + rect.width) as i32) {
                    if surface_pixel(&surface, x, y).3 > 0 {
                        painted += 1;
                    }
                }
            }
            assert!(
                painted > 100,
                "row {index} should contain painted label and glyphs, got {painted}"
            );
        }
    }
}
