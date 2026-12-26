//! Card header row, glyph controls and optical ink centring.

use tinshell_draw::{Canvas, CornerRadii, Rect, TextStyle, TextStyleWeight};

use crate::card::frame::{
    CARD_BTN_GAP, CARD_BTN_HEIGHT, CARD_BTN_PAD_X, CARD_BTN_PAD_Y, CARD_BTN_RADIUS, CARD_BTN_WIDTH,
    CARD_GLYPH_SIZE, CARD_HEADER_CONTENT_HEIGHT, CARD_HEADER_HEIGHT, CARD_HEADER_PAD_SIDE,
    CARD_HEADER_PAD_TOP,
};
use crate::card::palette::CardPalette;
use crate::hit::{HitRegion, WidgetId};
use crate::style::UiStyle;

/// Shared card header glyphs.
pub mod glyph {
    pub const BACK: &str = "\u{f004d}"; // md-arrow_left
    pub const FORWARD: &str = "\u{f0054}"; // md-arrow_right
    pub const UP: &str = "\u{f005d}"; // md-arrow_up
    pub const EYE: &str = "\u{f0208}"; // md-eye
    pub const EYE_OFF: &str = "\u{f0209}"; // md-eye_off
    pub const RELOAD: &str = "\u{f0453}"; // md-reload
    pub const HOME: &str = "\u{f02de}"; // md-home_variant
    pub const CHEVRON: &str = "\u{f0142}"; // md-chevron_right
    pub const NEW_FOLDER: &str = "\u{f0257}"; // md-folder_plus
}

/// One glyph control in a card header.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderControl {
    pub id: WidgetId,
    pub glyph: String,
    pub tooltip: String,
    pub enabled: bool,
    pub active: bool,
}

impl HeaderControl {
    pub fn new(id: WidgetId, glyph: impl Into<String>, tooltip: impl Into<String>) -> Self {
        Self {
            id,
            glyph: glyph.into(),
            tooltip: tooltip.into(),
            enabled: true,
            active: false,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
}

/// Header slots: leading controls, a stretchy title slot and trailing controls.
#[derive(Debug, Clone, PartialEq)]
pub struct CardHeaderSpec {
    pub leading: Vec<HeaderControl>,
    pub trailing: Vec<HeaderControl>,
    pub spacing: f64,
}

impl Default for CardHeaderSpec {
    fn default() -> Self {
        Self {
            leading: Vec::new(),
            trailing: Vec::new(),
            spacing: CARD_BTN_GAP,
        }
    }
}

impl CardHeaderSpec {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn leading(mut self, control: HeaderControl) -> Self {
        self.leading.push(control);
        self
    }

    pub fn trailing(mut self, control: HeaderControl) -> Self {
        self.trailing.push(control);
        self
    }

    pub fn spacing(mut self, spacing: f64) -> Self {
        self.spacing = spacing;
        self
    }
}

/// One placed header control.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderControlPlacement {
    pub control: HeaderControl,
    pub rect: Rect,
}

/// Header geometry in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct CardHeaderLayout {
    pub rect: Rect,
    pub hairline_y: f64,
    pub content: Rect,
    pub leading: Vec<HeaderControlPlacement>,
    pub title: Rect,
    pub trailing: Vec<HeaderControlPlacement>,
}

/// Place header slots across `width`.
pub fn layout_header(width: f64, spec: &CardHeaderSpec) -> CardHeaderLayout {
    let content_x = CARD_HEADER_PAD_SIDE;
    let content_y = CARD_HEADER_PAD_TOP;
    let content_width = (width - 2.0 * CARD_HEADER_PAD_SIDE).max(0.0);
    let content = Rect::new(
        content_x,
        content_y,
        content_width,
        CARD_HEADER_CONTENT_HEIGHT,
    );

    let mut leading = Vec::with_capacity(spec.leading.len());
    let mut x = content_x;
    for control in &spec.leading {
        if x + CARD_BTN_WIDTH > width - CARD_HEADER_PAD_SIDE {
            break;
        }
        leading.push(HeaderControlPlacement {
            control: control.clone(),
            rect: Rect::new(x, content_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
        });
        x += CARD_BTN_WIDTH + spec.spacing;
    }

    let mut trailing_rev = Vec::with_capacity(spec.trailing.len());
    let mut right = width - CARD_HEADER_PAD_SIDE;
    for control in spec.trailing.iter().rev() {
        if right - CARD_BTN_WIDTH < x {
            break;
        }
        let left = right - CARD_BTN_WIDTH;
        trailing_rev.push(HeaderControlPlacement {
            control: control.clone(),
            rect: Rect::new(left, content_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
        });
        right = left - spec.spacing;
    }
    trailing_rev.reverse();

    let title_x = if leading.is_empty() { content_x } else { x };
    let title_right = if trailing_rev.is_empty() {
        width - CARD_HEADER_PAD_SIDE
    } else {
        trailing_rev
            .first()
            .map(|placement| placement.rect.x - spec.spacing)
            .unwrap_or(width - CARD_HEADER_PAD_SIDE)
    };
    let title = Rect::new(
        title_x,
        content_y,
        (title_right - title_x).max(0.0),
        CARD_HEADER_CONTENT_HEIGHT,
    );

    CardHeaderLayout {
        rect: Rect::new(0.0, 0.0, width, CARD_HEADER_HEIGHT),
        hairline_y: CARD_HEADER_HEIGHT - 1.0,
        content,
        leading,
        title,
        trailing: trailing_rev,
    }
}

/// Focusable hit regions for every header control.
pub fn header_hit_regions(layout: &CardHeaderLayout) -> Vec<HitRegion> {
    layout
        .leading
        .iter()
        .chain(layout.trailing.iter())
        .map(|placement| HitRegion::new(placement.control.id, placement.rect).focusable())
        .collect()
}

/// Per-frame interaction state for the header.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CardHeaderState {
    pub hovered: Option<WidgetId>,
    pub pressed: Option<WidgetId>,
    pub focused: Option<WidgetId>,
}

/// Visual state of one glyph button.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GlyphButtonState {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    pub enabled: bool,
    pub active: bool,
}

/// Paint one flat glyph button with ink-based optical centring.
pub fn draw_glyph_button(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    palette: &CardPalette,
    style: &UiStyle,
    state: GlyphButtonState,
) {
    let fill = if state.active || state.pressed {
        Some(palette.selection)
    } else if state.hovered && state.enabled {
        Some(palette.hover)
    } else {
        None
    };
    if let Some(fill) = fill {
        canvas.fill_rounded_rect(rect, CornerRadii::uniform(CARD_BTN_RADIUS), fill);
    }
    let colour = if state.enabled {
        palette.ink
    } else {
        palette.ink_dim
    };
    let mut text_style = TextStyle::new(CARD_GLYPH_SIZE, colour);
    text_style.family = style.font_family.clone();
    let layout = canvas.pango_layout_logical(glyph, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let dx = ((metrics.ink_x + metrics.ink_width / 2.0)
        - (metrics.logical_x + metrics.logical_width / 2.0))
        .round();
    let margin_end = if dx > 0.0 { dx * 2.0 } else { 0.0 };
    let content = Rect::new(
        rect.x + CARD_BTN_PAD_X,
        rect.y + CARD_BTN_PAD_Y,
        (rect.width - 2.0 * CARD_BTN_PAD_X).max(0.0),
        (rect.height - 2.0 * CARD_BTN_PAD_Y).max(0.0),
    );
    let label = Rect::new(
        content.x,
        content.y,
        (content.width - margin_end).max(0.0),
        content.height,
    );
    let x = label.x + ((label.width - metrics.logical_width) / 2.0).floor();
    let y = label.y + ((label.height - metrics.ink_height) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

/// Paint the header hairline and every control.
pub fn draw_header(
    canvas: &Canvas,
    layout: &CardHeaderLayout,
    palette: &CardPalette,
    style: &UiStyle,
    state: &CardHeaderState,
) {
    canvas.fill_rect(
        Rect::new(layout.rect.x, layout.hairline_y, layout.rect.width, 1.0),
        palette.hairline,
    );
    for placement in layout.leading.iter().chain(layout.trailing.iter()) {
        let control = &placement.control;
        let control_state = CardHeaderState {
            hovered: (state.hovered == Some(control.id)).then_some(control.id),
            pressed: (state.pressed == Some(control.id)).then_some(control.id),
            focused: (state.focused == Some(control.id)).then_some(control.id),
        };
        let button_state = GlyphButtonState {
            hovered: control_state.hovered.is_some(),
            pressed: control_state.pressed.is_some(),
            focused: control_state.focused.is_some(),
            enabled: control.enabled,
            active: control.active,
        };
        draw_glyph_button(
            canvas,
            placement.rect,
            &control.glyph,
            palette,
            style,
            button_state,
        );
    }
}

/// Paint a plain title in the header's title slot.
pub fn draw_title(
    canvas: &Canvas,
    layout: &CardHeaderLayout,
    title: &str,
    palette: &CardPalette,
    style: &UiStyle,
) {
    if layout.title.width <= 0.0 || title.is_empty() {
        return;
    }
    let mut text_style = TextStyle::new(palette.font_size, palette.ink);
    text_style.family = style.font_family.clone();
    text_style.weight = TextStyleWeight::SemiBold;
    let pango_layout = canvas.pango_layout_logical(title, &text_style);
    let metrics = canvas.layout_metrics(&pango_layout);
    let x = layout.title.x;
    let y = layout.title.y + ((layout.title.height - metrics.ink_height) / 2.0).floor();
    canvas.draw_layout(x, y, &pango_layout);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_slots_place_leading_title_and_trailing_controls() {
        let spec = CardHeaderSpec::new()
            .leading(HeaderControl::new(WidgetId(1), glyph::BACK, "back"))
            .leading(HeaderControl::new(WidgetId(2), glyph::FORWARD, "forward"))
            .trailing(HeaderControl::new(WidgetId(3), glyph::RELOAD, "reload"));
        let layout = layout_header(620.0, &spec);
        assert_eq!(layout.leading.len(), 2);
        assert_eq!(layout.trailing.len(), 1);
        assert_eq!(layout.leading[0].rect, Rect::new(10.0, 6.0, 54.0, 34.0));
        assert_eq!(layout.leading[1].rect, Rect::new(66.0, 6.0, 54.0, 34.0));
        assert_eq!(layout.trailing[0].rect, Rect::new(556.0, 6.0, 54.0, 34.0));
        assert_eq!(layout.title.x, 122.0);
        assert_eq!(layout.title.width, 432.0);
        assert_eq!(layout.hairline_y, 44.0);
        assert_eq!(header_hit_regions(&layout).len(), 3);
    }

    #[test]
    fn header_with_no_controls_gives_title_the_content_width() {
        let layout = layout_header(400.0, &CardHeaderSpec::new());
        assert_eq!(layout.title, Rect::new(10.0, 6.0, 380.0, 34.0));
    }

    #[test]
    fn header_controls_drop_when_the_row_cannot_fit_them() {
        let spec = CardHeaderSpec::new()
            .leading(HeaderControl::new(WidgetId(1), glyph::BACK, "back"))
            .trailing(HeaderControl::new(WidgetId(2), glyph::FORWARD, "forward"));
        let layout = layout_header(100.0, &spec);
        assert_eq!(layout.leading.len(), 1);
        assert_eq!(layout.trailing.len(), 0);
        assert_eq!(layout.leading[0].rect, Rect::new(10.0, 6.0, 54.0, 34.0));
        assert_eq!(layout.title.width, 24.0);
    }

    #[test]
    fn header_title_clip_keeps_ascender_tops() {
        use crate::test_support::{assert_vertical_ink_clip_keeps_pixels, builtin_style};
        use tinshell_draw::TextStyle;

        let style = builtin_style();
        let palette = CardPalette::from_style(&style);
        let layout = layout_header(420.0, &CardHeaderSpec::new());
        let mut text_style = TextStyle::new(palette.font_size, palette.ink);
        text_style.family = style.font_family.clone();
        text_style.weight = TextStyleWeight::SemiBold;
        for scale in [1.0, 2.0] {
            assert_vertical_ink_clip_keeps_pixels(
                "header title",
                scale,
                "wallpapers",
                &text_style,
                layout.title,
                true,
                |canvas| draw_title(canvas, &layout, "wallpapers", &palette, &style),
            );
        }
    }
}
