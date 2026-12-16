//! Text button widget.

use tinshell_draw::{Canvas, CornerRadii, Rect, TextStyleWeight};

use crate::hit::{HitRegion, WidgetId};
use crate::style::UiStyle;
use crate::text::{TextAlign, draw_text, style_text};

/// Button definition in logical coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Button<'a> {
    pub label: &'a str,
    pub rect: Rect,
    pub enabled: bool,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str, rect: Rect) -> Self {
        Self {
            label,
            rect,
            enabled: true,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Interaction state for this frame.
    pub fn hit_region(&self, id: WidgetId) -> HitRegion {
        HitRegion::new(id, self.rect).focusable()
    }
}

/// Visual interaction state of a button.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ButtonState {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
}

/// Paint a button background and centred label.
pub fn draw(canvas: &Canvas, style: &UiStyle, button: &Button<'_>, state: ButtonState) {
    let background = if !button.enabled {
        style.surface.with_alpha(0.25)
    } else if state.pressed {
        style.selected
    } else if state.hovered {
        style.hover
    } else {
        style.panel
    };
    canvas.fill_rounded_rect(
        button.rect,
        CornerRadii::uniform(style.row_radius),
        background,
    );
    if state.focused && button.enabled {
        canvas.stroke_rounded_rect(
            button.rect,
            CornerRadii::uniform(style.row_radius),
            style.accent,
            style.focus_ring,
        );
    }
    let colour = if button.enabled {
        style.ink
    } else {
        style.ink_faint
    };
    let text_style = style_text(style, style.body_size, colour, TextStyleWeight::Normal);
    draw_text(
        canvas,
        button.rect,
        button.label,
        &text_style,
        TextAlign::Center,
    );
}
