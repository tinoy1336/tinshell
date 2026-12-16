//! Shared card window primitives: frame, header, status line, actions, keys
//! and path bar.

pub mod actions;
pub mod frame;
pub mod header;
pub mod keys;
pub mod palette;
pub mod path_bar;
pub mod status;

pub use actions::{
    CARD_ACTION_FONT_SIZE, CARD_ACTION_GAP, CARD_ACTION_PAD_X, CARD_ACTION_PAD_Y, CardAction,
    CardActionBarLayout, CardActionBarState, CardActionPlacement, action_hit_regions, draw_actions,
    layout_actions, layout_actions_for_canvas,
};
pub use frame::{
    CARD_ACTION_BAR_HEIGHT, CARD_ACTION_HEIGHT, CARD_ACTION_PAD_BOTTOM, CARD_ACTION_PAD_SIDE,
    CARD_ACTION_PAD_TOP, CARD_BTN_GAP, CARD_BTN_HEIGHT, CARD_BTN_PAD_X, CARD_BTN_PAD_Y,
    CARD_BTN_RADIUS, CARD_BTN_WIDTH, CARD_GLYPH_SIZE, CARD_HEADER_CONTENT_HEIGHT,
    CARD_HEADER_HEIGHT, CARD_HEADER_PAD_BOTTOM, CARD_HEADER_PAD_SIDE, CARD_HEADER_PAD_TOP,
    CARD_MIN_HEIGHT, CARD_MIN_WIDTH, CARD_STATUS_FONT_SIZE, CARD_STATUS_HEIGHT,
    CARD_STATUS_PAD_BOTTOM, CARD_STATUS_PAD_SIDE, CARD_STATUS_PAD_TOP, CardFrame, CardFrameSpec,
    CardGeometry, draw_card_shell,
};
pub use header::{
    CardHeaderLayout, CardHeaderSpec, CardHeaderState, GlyphButtonState, HeaderControl,
    HeaderControlPlacement, draw_glyph_button, draw_header, draw_title, glyph, header_hit_regions,
    layout_header,
};
pub use keys::{CardKeyBinding, CardKeys};
pub use palette::{CardAppearance, CardPalette, parse_colour};
pub use path_bar::{PathBarItem, PathBarState, PathSegment, path_bar_items};
pub use status::{CardStatusBar, draw_status};
