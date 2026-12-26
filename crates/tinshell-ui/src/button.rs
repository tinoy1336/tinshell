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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{builtin_style, render_scaled};

    fn first_diff_row(a: &[u8], b: &[u8], width: usize) -> Option<usize> {
        a.chunks_exact(4)
            .zip(b.chunks_exact(4))
            .position(|(left, right)| left != right)
            .map(|index| index / width)
    }

    #[test]
    fn button_label_keeps_ascender_pixels_in_a_tight_row() {
        let style = builtin_style();
        let button_rect = Rect::new(10.0, 10.0, 160.0, 22.0);
        let size = Rect::new(0.0, 0.0, 200.0, 60.0);
        for scale in [1.0, 2.0] {
            let labelled = render_scaled(scale, size, Some(button_rect), |canvas| {
                draw(
                    canvas,
                    &style,
                    &Button::new("wallpapers", button_rect),
                    ButtonState::default(),
                );
            });
            let blank = render_scaled(scale, size, Some(button_rect), |canvas| {
                draw(
                    canvas,
                    &style,
                    &Button::new("", button_rect),
                    ButtonState::default(),
                );
            });
            let width = (size.width * scale) as usize;
            let top = first_diff_row(&labelled, &blank, width).expect("label pixels");
            assert!(
                top < ((button_rect.y + button_rect.height * 0.75) * scale) as usize,
                "button ascenders should sit above the lower quarter, scale {scale}"
            );
        }
    }
}
