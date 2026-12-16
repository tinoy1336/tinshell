//! Card action bar layout and button drawing.

use tinshell_draw::{Canvas, CornerRadii, Rect, TextStyle};

use crate::card::frame::{
    CARD_ACTION_BAR_HEIGHT, CARD_ACTION_HEIGHT, CARD_ACTION_PAD_SIDE, CARD_ACTION_PAD_TOP,
    CARD_BTN_RADIUS,
};
use crate::card::palette::CardPalette;
use crate::hit::{HitRegion, WidgetId};
use crate::style::UiStyle;
use crate::text::{TextAlign, draw_text, measure_text};

pub const CARD_ACTION_GAP: f64 = 8.0;
pub const CARD_ACTION_PAD_X: f64 = 16.0;
pub const CARD_ACTION_PAD_Y: f64 = 5.0;
pub const CARD_ACTION_FONT_SIZE: f64 = 23893.0 / 1024.0;

/// One label button at the bottom of a card.
#[derive(Debug, Clone, PartialEq)]
pub struct CardAction {
    pub id: WidgetId,
    pub label: String,
    pub primary: bool,
    pub enabled: bool,
}

impl CardAction {
    pub fn new(id: WidgetId, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            primary: false,
            enabled: true,
        }
    }

    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// One placed action button.
#[derive(Debug, Clone, PartialEq)]
pub struct CardActionPlacement {
    pub action: CardAction,
    pub rect: Rect,
}

/// Action bar geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct CardActionBarLayout {
    pub rect: Rect,
    pub buttons: Vec<CardActionPlacement>,
}

/// Lay buttons left to right with measured label widths.
pub fn layout_actions(
    width: f64,
    actions: &[CardAction],
    measure: impl Fn(&CardAction) -> f64,
) -> CardActionBarLayout {
    let y = CARD_ACTION_PAD_TOP;
    let mut x = CARD_ACTION_PAD_SIDE;
    let mut buttons = Vec::with_capacity(actions.len());
    for action in actions {
        let button_width = (measure(action) + CARD_ACTION_PAD_X * 2.0).max(48.0);
        if x + button_width > width.max(0.0) {
            break;
        }
        buttons.push(CardActionPlacement {
            action: action.clone(),
            rect: Rect::new(x, y, button_width, CARD_ACTION_HEIGHT),
        });
        x += button_width + CARD_ACTION_GAP;
    }
    CardActionBarLayout {
        rect: Rect::new(0.0, 0.0, width, CARD_ACTION_BAR_HEIGHT),
        buttons,
    }
}

/// Lay buttons using the shared Pango context inside a canvas.
pub fn layout_actions_for_canvas(
    canvas: &Canvas,
    style: &UiStyle,
    width: f64,
    actions: &[CardAction],
) -> CardActionBarLayout {
    let text_style = action_text_style(style, style.ink);
    layout_actions(width, actions, |action| {
        measure_text(canvas, &action.label, &text_style).logical_width
    })
}

fn action_text_style(style: &UiStyle, colour: impl Into<tinshell_draw::Paint>) -> TextStyle {
    let mut text_style = TextStyle::new(CARD_ACTION_FONT_SIZE, colour);
    text_style.family = style.font_family.clone();
    text_style
}

/// Focusable hit regions for every action button.
pub fn action_hit_regions(layout: &CardActionBarLayout) -> Vec<HitRegion> {
    layout
        .buttons
        .iter()
        .map(|placement| HitRegion::new(placement.action.id, placement.rect).focusable())
        .collect()
}

/// Per-frame interaction state for the action bar.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CardActionBarState {
    pub hovered: Option<WidgetId>,
    pub pressed: Option<WidgetId>,
    pub focused: Option<WidgetId>,
}

/// Paint the action bar background and buttons.
pub fn draw_actions(
    canvas: &Canvas,
    layout: &CardActionBarLayout,
    palette: &CardPalette,
    style: &UiStyle,
    state: &CardActionBarState,
) {
    canvas.fill_rect(
        Rect::new(
            layout.rect.x + CARD_ACTION_PAD_SIDE,
            layout.rect.y,
            (layout.rect.width - 2.0 * CARD_ACTION_PAD_SIDE).max(0.0),
            1.0,
        ),
        palette.hairline,
    );
    for placement in &layout.buttons {
        let action = &placement.action;
        let hovered = state.hovered == Some(action.id) && action.enabled;
        let pressed = state.pressed == Some(action.id) && action.enabled;
        let fill = if action.primary {
            if !action.enabled {
                palette.ink_dim
            } else if pressed || hovered {
                palette.accent_hover
            } else {
                palette.accent
            }
        } else if !action.enabled {
            palette.card
        } else if pressed || hovered {
            palette.hover
        } else {
            palette.card
        };
        if action.primary || hovered || pressed {
            canvas.fill_rounded_rect(placement.rect, CornerRadii::uniform(CARD_BTN_RADIUS), fill);
        }
        if state.focused == Some(action.id) && action.enabled {
            canvas.stroke_rounded_rect(
                placement.rect,
                CornerRadii::uniform(CARD_BTN_RADIUS),
                palette.accent,
                style.focus_ring,
            );
        }
        let colour = if !action.enabled {
            palette.ink_muted
        } else if action.primary {
            palette.primary_ink
        } else {
            palette.ink
        };
        let mut text_style = action_text_style(style, colour);
        if action.primary {
            text_style.weight = tinshell_draw::TextStyleWeight::SemiBold;
        }
        let content = Rect::new(
            placement.rect.x + CARD_ACTION_PAD_X,
            placement.rect.y + CARD_ACTION_PAD_Y,
            (placement.rect.width - 2.0 * CARD_ACTION_PAD_X).max(0.0),
            (placement.rect.height - 2.0 * CARD_ACTION_PAD_Y).max(0.0),
        );
        draw_text(
            canvas,
            content,
            &action.label,
            &text_style,
            TextAlign::Center,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_layout_places_measured_buttons_and_clips_overflow() {
        let actions = vec![
            CardAction::new(WidgetId(1), "Cancel"),
            CardAction::new(WidgetId(2), "Open").primary(),
        ];
        let layout = layout_actions(320.0, &actions, |action| action.label.len() as f64 * 8.0);
        assert_eq!(layout.rect.height, CARD_ACTION_BAR_HEIGHT);
        assert_eq!(layout.buttons.len(), 2);
        let first = &layout.buttons[0];
        assert_eq!(first.rect.x, 10.0);
        assert_eq!(first.rect.width, 6.0 * 8.0 + 32.0);
        let second = &layout.buttons[1];
        assert_eq!(
            second.rect.x,
            first.rect.x + first.rect.width + CARD_ACTION_GAP
        );
        assert_eq!(action_hit_regions(&layout).len(), 2);
        let narrow = layout_actions(100.0, &actions, |action| action.label.len() as f64 * 8.0);
        assert_eq!(narrow.buttons.len(), 1);
    }
}
