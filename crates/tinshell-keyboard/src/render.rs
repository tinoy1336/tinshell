//! Deterministic Cairo/Pango drawing for the keyboard window.

use std::collections::BTreeSet;

use cairo::ImageSurface;
use tinshell_draw::{Canvas, CornerRadii, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::{HeadlessSurface, RenderTarget, UiError, WidgetId};

use crate::geometry::{KEY_FONT_SIZE, KeyboardFrame, build_frame};
use crate::layout::LayoutLayer;
use crate::style::{KeyVisualState, KeyboardStyle};

/// Label inset for left and right aligned keys.
pub const ALIGN_MARGIN: f64 = 18.0;

/// Complete state of one rendered keyboard frame.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardView {
    pub layout_name: String,
    pub symbols: bool,
    pub emoji: bool,
    pub shift: bool,
    pub caps: bool,
    pub width: f64,
    pub monitor_width: f64,
    pub key_scale: f64,
    pub hovered: Option<WidgetId>,
    pub pressed: BTreeSet<WidgetId>,
    pub repeat_active: bool,
}

impl Default for KeyboardView {
    fn default() -> Self {
        Self {
            layout_name: "standard".to_string(),
            symbols: false,
            emoji: false,
            shift: false,
            caps: false,
            width: 1440.0,
            monitor_width: 1440.0,
            key_scale: 0.375,
            hovered: None,
            pressed: BTreeSet::new(),
            repeat_active: false,
        }
    }
}

impl KeyboardView {
    pub fn new(layout_name: impl Into<String>) -> Self {
        Self {
            layout_name: layout_name.into(),
            ..Self::default()
        }
    }

    pub fn layer(&self) -> LayoutLayer {
        LayoutLayer::from_state(self.symbols, self.emoji)
    }

    /// Frame geometry for this view.
    pub fn frame(&self) -> Option<KeyboardFrame> {
        build_frame(
            &self.layout_name,
            self.layer(),
            self.width,
            self.monitor_width,
            self.key_scale,
        )
    }
}

/// Draw the keyboard panel and keys onto a headless render target.
pub fn render_surface(
    view: &KeyboardView,
    style: &KeyboardStyle,
    surface_height: f64,
    scale: f64,
) -> Result<ImageSurface, UiError> {
    let frame = view
        .frame()
        .ok_or_else(|| UiError::Target(format!("unknown layout '{}'", view.layout_name)))?;
    let height = surface_height;
    let fit_y = height < frame.height;
    let panel_top = if fit_y { 0.0 } else { height - frame.height };
    HeadlessSurface::render(RenderTarget::new(view.width, height, scale), |canvas| {
        if fit_y {
            let cr = canvas.context();
            let _ = cr.save();
            cr.scale(1.0, height / frame.height);
            draw_keyboard(canvas, &frame, view, style, 0.0);
            let _ = cr.restore();
        } else {
            draw_keyboard(canvas, &frame, view, style, panel_top);
        }
    })
}

/// Render the panel and keys to PNG bytes.
pub fn render_png(
    view: &KeyboardView,
    style: &KeyboardStyle,
    surface_height: f64,
    scale: f64,
) -> Result<Vec<u8>, UiError> {
    let frame = view
        .frame()
        .ok_or_else(|| UiError::Target(format!("unknown layout '{}'", view.layout_name)))?;
    let height = surface_height;
    let fit_y = height < frame.height;
    let panel_top = if fit_y { 0.0 } else { height - frame.height };
    HeadlessSurface::render_png(RenderTarget::new(view.width, height, scale), |canvas| {
        if fit_y {
            let cr = canvas.context();
            let _ = cr.save();
            cr.scale(1.0, height / frame.height);
            draw_keyboard(canvas, &frame, view, style, 0.0);
            let _ = cr.restore();
        } else {
            draw_keyboard(canvas, &frame, view, style, panel_top);
        }
    })
}

/// Draw a prepared frame with the panel top at `panel_top`.
pub fn draw_keyboard(
    canvas: &Canvas,
    frame: &KeyboardFrame,
    view: &KeyboardView,
    style: &KeyboardStyle,
    panel_top: f64,
) {
    let panel = Rect::new(0.0, panel_top, frame.width, frame.height);
    let radii = CornerRadii {
        top_left: style.panel_radius,
        top_right: style.panel_radius,
        bottom_right: 0.0,
        bottom_left: 0.0,
    };
    canvas.fill_rounded_rect_masked(panel, radii, style.panel);

    for placement in &frame.keys {
        let rect = Rect::new(
            placement.rect.x,
            placement.rect.y + panel_top,
            placement.rect.width,
            placement.rect.height,
        );
        let key = &placement.key;
        let shift_active = match key.action {
            Some(crate::layout::KeyAction::Shift) => view.shift,
            Some(crate::layout::KeyAction::Caps) => view.caps,
            _ => false,
        };
        let state = KeyVisualState {
            hovered: view.hovered == Some(placement.id),
            pressed: view.pressed.contains(&placement.id),
            shift_active,
        };
        let (background, text_colour) = style.key_base_colours(key.action.is_some(), state);
        let brightness = KeyboardStyle::key_brightness(state);
        let draw_key = |target: &Canvas| {
            target.fill_rounded_rect(rect, CornerRadii::uniform(style.key_radius), background);
            let label = key.display_label();
            if label.is_empty() {
                return;
            }
            let mut text_style = TextStyle::new(KEY_FONT_SIZE, text_colour);
            text_style.family = style.font_family.clone();
            text_style.weight = TextStyleWeight::SemiBold;
            let layout = target.pango_layout_logical(label, &text_style);
            let metrics = target.layout_metrics(&layout);
            let x = match key.align {
                crate::layout::KeyAlign::Left => rect.x + ALIGN_MARGIN,
                crate::layout::KeyAlign::Right => {
                    rect.right() - ALIGN_MARGIN - metrics.logical_width
                }
                crate::layout::KeyAlign::Center => {
                    rect.x + ((rect.width - metrics.logical_width) / 2.0).floor()
                }
            };
            let y = rect.y + ((rect.height - metrics.logical_height) / 2.0).floor();
            target.draw_layout(x, y, &layout);
        };
        if brightness == 1.0 {
            draw_key(canvas);
        } else {
            canvas.paint_brightness(rect, brightness, draw_key);
        }
    }
    let _ = &view.repeat_active;
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f64 = 1440.0;
    const SCALE: f64 = 2.0;

    fn standard() -> KeyboardView {
        KeyboardView::new("standard")
    }

    fn thumbs() -> KeyboardView {
        KeyboardView::new("thumbs")
    }

    fn alpha_at(surface: &mut ImageSurface, x: i32, y: i32) -> u8 {
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let offset = y as usize * stride + x as usize * 4;
        let pixel = u32::from_ne_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]);
        ((pixel >> 24) & 0xff) as u8
    }

    #[test]
    fn standard_and_thumbs_renders_are_deterministic_pngs() {
        let style = KeyboardStyle::defaults();
        let view = standard();
        let frame = view.frame().unwrap();
        assert_eq!((frame.width, frame.height), (WIDTH, 246.0));
        let first = render_png(&view, &style, frame.height, SCALE).unwrap();
        let second = render_png(&view, &style, frame.height, SCALE).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
        let surface = render_surface(&view, &style, frame.height, SCALE).unwrap();
        assert_eq!((surface.width(), surface.height()), (2880, 492));

        let thumbs_png = render_png(&thumbs(), &style, 246.0, SCALE).unwrap();
        assert!(thumbs_png.starts_with(&[0x89, b'P', b'N', b'G']));
        assert_ne!(thumbs_png, first);
    }

    #[test]
    fn render_states_change_pixels_on_pressed_and_shift_keys() {
        let style = KeyboardStyle::defaults();
        let base = standard();
        let base_png = render_png(&base, &style, 246.0, 1.0).unwrap();

        let mut hovered = base.clone();
        let frame = base.frame().unwrap();
        hovered.hovered = frame.find_label("a").map(|key| key.id);
        let hover_png = render_png(&hovered, &style, 246.0, 1.0).unwrap();
        assert_ne!(hover_png, base_png);

        let mut pressed = base.clone();
        pressed.pressed.insert(frame.find_label("a").unwrap().id);
        let pressed_png = render_png(&pressed, &style, 246.0, 1.0).unwrap();
        assert_ne!(pressed_png, base_png);
        assert_ne!(pressed_png, hover_png);

        let mut repeat = pressed.clone();
        repeat.repeat_active = true;
        let repeat_png = render_png(&repeat, &style, 246.0, 1.0).unwrap();
        assert_eq!(repeat_png, pressed_png);
        assert_eq!(render_png(&repeat, &style, 246.0, 1.0).unwrap(), repeat_png);

        let mut shift = base.clone();
        shift.shift = true;
        let shift_png = render_png(&shift, &style, 246.0, 1.0).unwrap();
        assert_ne!(shift_png, base_png);

        let mut caps = base.clone();
        caps.caps = true;
        let caps_png = render_png(&caps, &style, 246.0, 1.0).unwrap();
        assert_ne!(caps_png, base_png);
        assert_ne!(caps_png, shift_png);
    }

    #[test]
    fn layers_and_custom_tokens_render_distinct_frames() {
        let style = KeyboardStyle::defaults();
        let mut base = thumbs();
        let base_png = render_png(&base, &style, 246.0, 1.0).unwrap();
        base.symbols = true;
        let symbols_png = render_png(&base, &style, 246.0, 1.0).unwrap();
        assert_ne!(symbols_png, base_png);
        base.symbols = false;
        base.emoji = true;
        let emoji_png = render_png(&base, &style, 246.0, 1.0).unwrap();
        assert_ne!(emoji_png, base_png);
        assert_ne!(emoji_png, symbols_png);

        let custom = KeyboardStyle::from_value(&serde_json::json!({
            "appearance": {
                "panel": {"rgb": [1.0, 0.0, 0.0], "alpha": 1.0},
                "key": {"rgb": [0.0, 1.0, 0.0], "alpha": 1.0},
                "keyAction": {"rgb": [0.0, 0.0, 1.0], "alpha": 1.0},
                "keyPressed": {"rgb": [1.0, 1.0, 0.0], "alpha": 1.0},
                "text": {"rgb": [0.0, 0.0, 0.0], "alpha": 1.0}
            }
        }));
        let custom_png = render_png(&standard(), &custom, 246.0, 1.0).unwrap();
        assert_ne!(
            custom_png,
            render_png(&standard(), &style, 246.0, 1.0).unwrap()
        );
    }

    #[test]
    fn surface_height_anchors_the_panel_to_the_bottom() {
        let style = KeyboardStyle::defaults();
        let view = standard();
        let mut surface = render_surface(&view, &style, 320.0, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (1440, 320));
        assert_eq!(alpha_at(&mut surface, 720, 20), 0);
        assert!(alpha_at(&mut surface, 720, 100) > 0);
        let bytes = render_png(&view, &style, 320.0, SCALE).unwrap();
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let scaled = render_surface(&view, &style, 320.0, SCALE).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (2880, 640));
    }

    #[test]
    fn unknown_layout_is_an_error() {
        let mut view = standard();
        view.layout_name = "missing".to_string();
        assert!(matches!(
            render_png(&view, &KeyboardStyle::defaults(), 246.0, 1.0),
            Err(UiError::Target(_))
        ));
    }
}
