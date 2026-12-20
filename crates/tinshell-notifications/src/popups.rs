//! Popup overlay stack, exit transitions, input region and rendering.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tinshell_ui::{HeadlessSurface, RenderTarget, UiError};

use crate::card::{
    ActionLayout, CardImageOptions, CardLayout, CardVariant, CardVisualState, card_action_buttons,
    copy_code, plain_body, thumbnail_box,
};
use crate::notifd::NotificationEntry;
use crate::paint::{Rect2, measure_text_width, wrap_text};
use crate::parity::DEFAULT_FONT_SIZE;
use crate::style::NotificationStyle;

/// Top margin of the popup column.
pub const POPUP_MARGIN_TOP: f64 = 0.0;
/// Header row height inside a popup card.
pub(crate) const POPUP_HEADER_HEIGHT: f64 = 31.0;
/// Body text top offset from the card top.
pub(crate) const POPUP_BODY_TOP: f64 = 47.0;
/// Popup action button height.
pub(crate) const POPUP_BUTTON_HEIGHT: f64 = 39.0;
/// Horizontal space taken by the popup thumbnail and its gap.
pub(crate) const POPUP_IMAGE_SHIFT: f64 = 93.0;
/// Thumbnail box drawn in a popup card; kept fixed to the captured geometry.
pub(crate) const POPUP_IMAGE_BOX: (f64, f64) = (81.0, 54.0);
/// Extra time a collapsed slot stays before it is dropped.
pub const COLLAPSE_LINGER_MS: u64 = 40;
/// Minimum swipe threshold in logical pixels.
pub const SWIPE_MIN_PX: f64 = 80.0;

/// One active popup card.
#[derive(Debug, Clone, PartialEq)]
pub struct PopupCardState {
    pub id: u32,
    pub created_ms: u64,
}

/// One card collapsing out of the stack.
#[derive(Debug, Clone, PartialEq)]
pub struct ExitingCard {
    pub id: u32,
    pub entry: NotificationEntry,
    pub started_ms: u64,
    pub duration_ms: u64,
    pub slot_height: f64,
}

/// Width of one popup card, preserving the captured v1 variants.
pub(crate) fn popup_card_width(
    entry: &NotificationEntry,
    style: &NotificationStyle,
    has_image: bool,
) -> f64 {
    if has_image {
        if entry.is_critical() { 420.0 } else { 445.0 }
    } else if entry.urgency == tinshell_services::Urgency::Low
        && card_action_buttons(entry, true, style).is_empty()
    {
        377.0
    } else {
        360.0
    }
}

/// Plain body used for both layout measurement and popup painting.
pub(crate) fn popup_display_body(entry: &NotificationEntry) -> String {
    let plain = plain_body(&entry.body);
    if plain.is_empty() {
        entry.body.clone()
    } else {
        plain
    }
}

fn popup_body_height(text: &str, style: &NotificationStyle, width: f64) -> f64 {
    if text.trim().is_empty() {
        return 0.0;
    }
    let lines = wrap_text(text, style.body_font_size, width).len();
    if lines <= 1 {
        18.0
    } else {
        lines as f64 * 18.0 - 1.0
    }
}

/// Lay out one popup card with v1 auto height: header, wrapped body, action
/// rows and optional thumbnail. Returns absolute surface coordinates.
#[allow(clippy::too_many_arguments)]
pub(crate) fn popup_card_layout(
    entry: &NotificationEntry,
    live: bool,
    style: &NotificationStyle,
    column_width: f64,
    origin_x: f64,
    origin_y: f64,
    options: CardImageOptions,
) -> CardLayout {
    let card_width = column_width.max(80.0);
    let thumb = options
        .popup_image_size
        .filter(|_| entry.image.is_some())
        .map(|(w, h)| thumbnail_box(w, h, style.thumbnail_size));
    let has_image = thumb.is_some();
    let shift = if has_image { POPUP_IMAGE_SHIFT } else { 0.0 };
    let header_x = origin_x + 12.0 + shift;
    let header_width = (card_width - 24.0 - shift).max(1.0);
    let head = Rect2::new(header_x, origin_y + 6.0, header_width, POPUP_HEADER_HEIGHT);
    let header_icon = Rect2::new(origin_x + 20.0 + shift, origin_y + 12.0, 18.0, 18.0);
    let app_name = Rect2::new(
        origin_x + 46.0 + shift,
        origin_y + 6.0,
        51.0,
        POPUP_HEADER_HEIGHT,
    );
    let summary = Rect2::new(
        origin_x + 105.0 + shift,
        origin_y + 6.0,
        (card_width - 234.0 - shift).max(1.0),
        POPUP_HEADER_HEIGHT,
    );
    let time = Rect2::new(
        origin_x + card_width - 122.0,
        origin_y + 6.0,
        85.0,
        POPUP_HEADER_HEIGHT,
    );
    let close = Rect2::new(origin_x + card_width - 28.0, origin_y + 6.0, 22.0, 31.0);
    let body_width = (card_width - 48.0 - shift).max(1.0);
    let body_text = popup_display_body(entry);
    let body_height = popup_body_height(&body_text, style, body_width);
    let body = Rect2::new(
        origin_x + 24.0 + shift,
        origin_y + POPUP_BODY_TOP,
        body_width,
        body_height,
    );

    let buttons = card_action_buttons(entry, live, style);
    let copy_slots = usize::from(copy_code(entry, style).is_some());
    let action_slots = if live { entry.actions.len() } else { 0 } + copy_slots;
    let has_action_row = !buttons.is_empty() || action_slots > 0;
    let max_per_line = action_slots.max(buttons.len()).clamp(1, 7);
    let row_inner_width = (card_width - 40.0 - shift).max(1.0);
    let start_x = origin_x + 20.0 + shift;
    let mut x = start_x;
    let mut line_y = body.bottom() + 8.0 + 4.0;
    let mut placed = 0usize;
    let mut actions = Vec::new();
    for button in buttons {
        let natural = measure_text_width(&button.label, DEFAULT_FONT_SIZE) + 16.0;
        let button_width = natural.ceil().max(24.0).min(row_inner_width);
        if placed >= max_per_line
            || (placed > 0 && x + button_width > start_x + row_inner_width + 0.01)
        {
            line_y += POPUP_BUTTON_HEIGHT + 4.0;
            x = start_x;
            placed = 0;
        }
        actions.push(ActionLayout {
            button,
            rect: Rect2::new(x, line_y, button_width, POPUP_BUTTON_HEIGHT),
        });
        x += button_width + 4.0;
        placed += 1;
    }
    let action_row_height = if has_action_row {
        let lines = if actions.is_empty() {
            0
        } else {
            let first_y = actions[0].rect.y;
            let last_y = actions.last().map(|a| a.rect.y).unwrap_or(first_y);
            ((last_y - first_y) / (POPUP_BUTTON_HEIGHT + 4.0)).round() as usize + 1
        };
        4.0 + lines as f64 * POPUP_BUTTON_HEIGHT + lines.saturating_sub(1) as f64 * 4.0 + 8.0
    } else {
        0.0
    };
    let inner_height = 49.0 + body_height + action_row_height;
    let thumb_height = thumb.map(|(_, h)| h).unwrap_or(0.0);
    let card_height = 12.0 + inner_height.max(thumb_height);
    let card = Rect2::new(origin_x, origin_y, card_width, card_height);
    let body_row_height = inner_height.max(0.0);
    let main = Rect2::new(header_x, origin_y + 39.0, header_width, body_row_height);
    let body_image = thumb.map(|(w, h)| Rect2::new(origin_x + 12.0, origin_y + 6.0, w, h));
    CardLayout {
        entry_id: entry.id,
        card,
        head,
        header_icon,
        app_name: Some(app_name),
        summary,
        time,
        close,
        main,
        sender_image: None,
        text_box: Rect2::new(body.x, body.y, body.width, body.height),
        body,
        progress: None,
        body_image,
        actions,
        variant: CardVariant::Popup,
    }
}

/// Pointer target inside the popup stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupTarget {
    Card,
    Close,
    Action(usize),
}

/// Hovered target on one popup card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupHover {
    pub card_id: u32,
    pub target: PopupTarget,
}

/// Popup overlay state.
#[derive(Debug, Clone, Default)]
pub struct PopupSurfaceState {
    cards: Vec<PopupCardState>,
    exiting: Vec<ExitingCard>,
    pub visible: bool,
    pub column: Rect2,
    pub hovered: Option<PopupHover>,
    pub swipe: Option<(u32, f64)>,
    pub image_sizes: BTreeMap<u32, (u32, u32)>,
    image_sources: BTreeMap<u32, String>,
    known: BTreeMap<u32, NotificationEntry>,
}

/// Rendered active card in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct PopupCardFrame {
    pub id: u32,
    pub layout: CardLayout,
    pub visual: CardVisualState,
    pub entry: NotificationEntry,
}

/// Rendered collapsing card in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ExitingFrame {
    pub id: u32,
    pub layout: CardLayout,
    pub visual: CardVisualState,
    pub entry: NotificationEntry,
    pub slot_rect: Rect2,
}

/// One input-region rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Computed popup frame.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PopupFrame {
    pub visible: bool,
    pub cards: Vec<PopupCardFrame>,
    pub exiting: Vec<ExitingFrame>,
    pub column: Rect2,
    pub input_region: Option<InputRect>,
}

impl PopupSurfaceState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn card_ids(&self) -> Vec<u32> {
        self.cards.iter().map(|card| card.id).collect()
    }

    pub fn exiting_ids(&self) -> Vec<u32> {
        self.exiting.iter().map(|card| card.id).collect()
    }

    pub fn set_image_size(&mut self, id: u32, width: u32, height: u32) {
        self.image_sizes.insert(id, (width, height));
    }

    /// Decode the dimensions of each active card's image so the popup
    /// thumbnail keeps its aspect. Missing or undecodable files leave no box.
    pub fn resolve_images(&mut self, entries: &[NotificationEntry], style: &NotificationStyle) {
        let ids: BTreeSet<u32> = entries.iter().map(|entry| entry.id).collect();
        self.image_sizes
            .retain(|id, _| ids.contains(id) || self.known.contains_key(id));
        self.image_sources
            .retain(|id, _| ids.contains(id) || self.known.contains_key(id));
        let cap = (style.thumbnail_size * 2.0).max(1.0) as i32;
        for entry in entries {
            let Some(path) = entry.image.as_deref().filter(|path| !path.is_empty()) else {
                self.image_sizes.remove(&entry.id);
                self.image_sources.remove(&entry.id);
                continue;
            };
            if self.image_sources.get(&entry.id).map(String::as_str) == Some(path) {
                continue;
            }
            match tinshell_ui::image::load_still_capped(Path::new(path), cap, cap) {
                Ok(surface) => {
                    self.image_sources.insert(entry.id, path.to_string());
                    self.image_sizes.insert(
                        entry.id,
                        (
                            u32::try_from(surface.width()).unwrap_or(0).max(1),
                            u32::try_from(surface.height()).unwrap_or(0).max(1),
                        ),
                    );
                }
                Err(_) => {
                    self.image_sources.remove(&entry.id);
                    self.image_sizes.remove(&entry.id);
                }
            }
        }
    }

    pub(crate) fn image_options(&self, entry: &NotificationEntry) -> CardImageOptions {
        CardImageOptions {
            popup_image_size: entry
                .image
                .as_ref()
                .and_then(|_| self.image_sizes.get(&entry.id).copied()),
            sender_image_present: false,
        }
    }

    fn column_width(&self, entries: &[NotificationEntry], style: &NotificationStyle) -> f64 {
        entries
            .iter()
            .map(|entry| {
                popup_card_width(
                    entry,
                    style,
                    self.image_options(entry).popup_image_size.is_some(),
                )
            })
            .chain(self.exiting.iter().map(|card| {
                popup_card_width(
                    &card.entry,
                    style,
                    self.image_options(&card.entry).popup_image_size.is_some(),
                )
            }))
            .fold(style.popup_width, f64::max)
    }

    /// Reconcile active cards with the store's popup order. New ids enter,
    /// missing ids start collapsing, and spent collapses are dropped.
    pub fn reconcile(
        &mut self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
    ) {
        let ids: Vec<u32> = entries.iter().map(|entry| entry.id).collect();
        for entry in entries {
            self.known.insert(entry.id, entry.clone());
        }
        let before: Vec<u32> = self.cards.iter().map(|card| card.id).collect();
        let removal_width = entries
            .iter()
            .map(|entry| {
                popup_card_width(
                    entry,
                    style,
                    self.image_options(entry).popup_image_size.is_some(),
                )
            })
            .chain(
                before
                    .iter()
                    .filter_map(|id| self.known.get(id))
                    .map(|entry| {
                        popup_card_width(
                            entry,
                            style,
                            self.image_options(entry).popup_image_size.is_some(),
                        )
                    }),
            )
            .chain(self.exiting.iter().map(|card| {
                popup_card_width(
                    &card.entry,
                    style,
                    self.image_options(&card.entry).popup_image_size.is_some(),
                )
            }))
            .fold(style.popup_width, f64::max);
        let kept: Vec<PopupCardState> = self
            .cards
            .drain(..)
            .filter(|card| ids.contains(&card.id))
            .collect();
        // Start exits for cards that disappeared from the active order.
        for old_id in before {
            if ids.contains(&old_id) || self.exiting.iter().any(|card| card.id == old_id) {
                continue;
            }
            if let Some(entry) = self.known.get(&old_id).cloned() {
                let layout = popup_card_layout(
                    &entry,
                    true,
                    style,
                    removal_width,
                    0.0,
                    0.0,
                    self.image_options(&entry),
                );
                self.exiting.push(ExitingCard {
                    id: old_id,
                    entry,
                    started_ms: now_ms,
                    duration_ms: style.transition_ms.max(0.0).round() as u64,
                    slot_height: layout.card.height + style.popup_spacing,
                });
            }
        }
        let mut next_cards = Vec::new();
        for id in ids {
            if let Some(existing) = kept.iter().find(|card| card.id == id) {
                next_cards.push(existing.clone());
            } else {
                next_cards.push(PopupCardState {
                    id,
                    created_ms: now_ms,
                });
            }
        }
        self.cards = next_cards;
        self.tick(now_ms);
        self.known.retain(|id, _| {
            self.cards.iter().any(|card| card.id == *id)
                || self.exiting.iter().any(|card| card.id == *id)
        });
        self.sync_column(entries, style, now_ms);
    }

    /// Drop collapses whose linger window has elapsed.
    pub fn tick(&mut self, now_ms: u64) {
        self.exiting.retain(|card| {
            now_ms
                < card
                    .started_ms
                    .saturating_add(card.duration_ms + COLLAPSE_LINGER_MS)
        });
        self.visible = !self.cards.is_empty() || !self.exiting.is_empty();
        self.known.retain(|id, _| {
            self.cards.iter().any(|card| card.id == *id)
                || self.exiting.iter().any(|card| card.id == *id)
        });
        if let Some((id, _)) = self.swipe
            && !self.cards.iter().any(|card| card.id == id)
        {
            self.swipe = None;
        }
    }

    fn sync_column(
        &mut self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
    ) {
        let width = self.column_width(entries, style);
        let mut height = 0.0;
        for card in &self.cards {
            if let Some(entry) = entries.iter().find(|entry| entry.id == card.id) {
                let layout = popup_card_layout(
                    entry,
                    true,
                    style,
                    width,
                    0.0,
                    0.0,
                    self.image_options(entry),
                );
                height += layout.card.height + style.popup_spacing;
            }
        }
        for card in &self.exiting {
            let t = if card.duration_ms == 0 {
                1.0
            } else {
                ((now_ms.saturating_sub(card.started_ms)) as f64 / card.duration_ms as f64)
                    .clamp(0.0, 1.0)
            };
            height += card.slot_height * (1.0 - t);
        }
        self.column = Rect2::new(0.0, POPUP_MARGIN_TOP, width, height.max(0.0));
    }

    /// Compute one frame in output coordinates for an output width.
    pub fn frame(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        surface_width: f64,
    ) -> PopupFrame {
        let width = self.column_width(entries, style);
        let column_x = ((surface_width - width) / 2.0).max(0.0).round();
        let mut frame = PopupFrame {
            visible: self.visible,
            ..PopupFrame::default()
        };
        let mut y = POPUP_MARGIN_TOP;
        for card_state in &self.cards {
            let Some(entry) = entries.iter().find(|entry| entry.id == card_state.id) else {
                continue;
            };
            let layout = popup_card_layout(
                entry,
                true,
                style,
                width,
                column_x,
                y,
                self.image_options(entry),
            );
            let transition = style.transition_ms.max(0.0);
            let elapsed = now_ms.saturating_sub(card_state.created_ms) as f64;
            let t = if transition <= 0.0 {
                1.0
            } else {
                (elapsed / transition).clamp(0.0, 1.0)
            };
            let alpha = 1.0 - (1.0 - t) * (1.0 - t);
            let mut visual = CardVisualState {
                opacity: alpha,
                ..CardVisualState::default()
            };
            if let Some(swipe_id) = self.swipe
                && swipe_id.0 == entry.id
            {
                let threshold = SWIPE_MIN_PX.max((width / 3.0).round());
                visual.swipe_fade = (1.0 - swipe_id.1.abs() / threshold).max(0.3);
            }
            if let Some(hover) = self.hovered
                && hover.card_id == entry.id
            {
                match hover.target {
                    PopupTarget::Card => {}
                    PopupTarget::Close => visual.close_hovered = true,
                    PopupTarget::Action(index) => visual.hovered_action = Some(index),
                }
            }
            frame.cards.push(PopupCardFrame {
                id: entry.id,
                layout: layout.clone(),
                visual,
                entry: entry.clone(),
            });
            y += layout.card.height + style.popup_spacing;
        }
        for card in &self.exiting {
            let t = if card.duration_ms == 0 {
                1.0
            } else {
                ((now_ms.saturating_sub(card.started_ms)) as f64 / card.duration_ms as f64)
                    .clamp(0.0, 1.0)
            };
            let slot_height = card.slot_height * (1.0 - t);
            let layout = popup_card_layout(
                &card.entry,
                true,
                style,
                width,
                column_x,
                y,
                self.image_options(&card.entry),
            );
            let visual = CardVisualState {
                opacity: if card.duration_ms == 0 { 0.0 } else { 1.0 - t },
                translate_y: -(card.slot_height * t),
                ..CardVisualState::default()
            };
            frame.exiting.push(ExitingFrame {
                id: card.id,
                layout,
                visual,
                entry: card.entry.clone(),
                slot_rect: Rect2::new(column_x, y, width, slot_height.max(0.0)),
            });
            y += slot_height;
        }
        frame.column = Rect2::new(column_x, POPUP_MARGIN_TOP, width, y - POPUP_MARGIN_TOP);
        frame.input_region = frame.visible.then(|| InputRect {
            x: frame.column.x.round() as i32,
            y: frame.column.y.round() as i32,
            width: frame.column.width.round() as i32,
            height: frame.column.height.round() as i32,
        });
        frame
    }

    /// Stable layer-shell height for the popup stack: top margin, active cards
    /// and full collapsing slots until they are dropped.
    pub fn layer_surface_height(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        surface_width: f64,
    ) -> u32 {
        let frame = self.frame(entries, style, now_ms, surface_width);
        let mut height = POPUP_MARGIN_TOP;
        for card in &frame.cards {
            height += card.layout.card.height + style.popup_spacing;
        }
        for card in &self.exiting {
            height += card.slot_height;
        }
        height.ceil().max(1.0) as u32
    }

    /// Map one pointer position to a popup target.
    pub fn hit_test(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        surface_width: f64,
        x: f64,
        y: f64,
    ) -> Option<PopupHover> {
        let frame = self.frame(entries, style, now_ms, surface_width);
        for card in frame.cards.iter().rev() {
            if !card.layout.card.contains(x, y) {
                continue;
            }
            if card.layout.close.contains(x, y) {
                return Some(PopupHover {
                    card_id: card.id,
                    target: PopupTarget::Close,
                });
            }
            for (index, action) in card.layout.actions.iter().enumerate() {
                if action.rect.contains(x, y) {
                    return Some(PopupHover {
                        card_id: card.id,
                        target: PopupTarget::Action(index),
                    });
                }
            }
            return Some(PopupHover {
                card_id: card.id,
                target: PopupTarget::Card,
            });
        }
        None
    }

    /// Set swipe fade progress from a horizontal drag offset.
    pub fn set_swipe(&mut self, id: u32, dx: f64, style: &NotificationStyle) {
        let threshold = SWIPE_MIN_PX.max((style.popup_width / 3.0).round());
        let fade = (1.0 - dx.abs() / threshold).max(0.3);
        self.swipe = Some((id, dx));
        let _ = fade;
    }

    /// True when a released swipe passes the dismiss threshold.
    pub fn swipe_passes(dx: f64, style: &NotificationStyle) -> bool {
        let threshold = SWIPE_MIN_PX.max((style.popup_width / 3.0).round());
        dx.abs() >= threshold
    }

    /// Render the popup stack to an ARGB32 surface.
    #[allow(clippy::too_many_arguments)]
    pub fn render_surface(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        scale: f64,
        surface_width: f64,
        surface_height: f64,
    ) -> Result<cairo::ImageSurface, UiError> {
        let target = RenderTarget::new(surface_width.max(1.0), surface_height.max(1.0), scale);
        HeadlessSurface::render(target, |canvas| {
            crate::v1_render::paint_popups_with(
                canvas,
                self,
                entries,
                style,
                now_ms,
                surface_width,
            );
        })
    }

    /// Render the popup stack to PNG bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn render_png(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        scale: f64,
        surface_width: f64,
        surface_height: f64,
    ) -> Result<Vec<u8>, UiError> {
        let target = RenderTarget::new(surface_width.max(1.0), surface_height.max(1.0), scale);
        HeadlessSurface::render_png(target, |canvas| {
            crate::v1_render::paint_popups_with(
                canvas,
                self,
                entries,
                style,
                now_ms,
                surface_width,
            );
        })
    }
}

/// Render one popup card phase standalone for comparison tests.
pub fn render_popup_card_phase(
    entry: &NotificationEntry,
    style: &NotificationStyle,
    now_ms: u64,
    surface_width: f64,
    surface_height: f64,
    scale: f64,
) -> Result<Vec<u8>, UiError> {
    let mut state = PopupSurfaceState::new();
    let created = now_ms.saturating_sub(style.transition_ms.max(0.0).round() as u64);
    state.reconcile(std::slice::from_ref(entry), style, created);
    state.render_png(
        std::slice::from_ref(entry),
        style,
        now_ms,
        scale,
        surface_width,
        surface_height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::notifd::HintValue;
    use tinshell_config::ConfigStore;
    use tinshell_services::{NotificationAction, Urgency};

    fn style() -> NotificationStyle {
        NotificationStyle::from_config(&ConfigStore::new(
            "/tmp/finn-popup-test-never-written.json",
            config::schema(),
            config::defaults(),
        ))
    }

    fn entry(id: u32, summary: &str) -> NotificationEntry {
        NotificationEntry {
            id,
            app_name: "Chat".into(),
            app_icon: String::new(),
            desktop_entry: None,
            summary: summary.into(),
            body: "body".into(),
            urgency: Urgency::Normal,
            live: true,
            time: 1_000,
            actions: vec![NotificationAction {
                id: "open".into(),
                label: "Open".into(),
            }],
            hints: Default::default(),
            image: None,
            resident: false,
            transient: false,
            expire_timeout: -1,
            sender: None,
            category: None,
            sound_name: None,
            sound_file: None,
            suppress_sound: false,
            x: 0,
            y: 0,
        }
    }

    #[test]
    fn reconcile_keeps_newest_first_and_starts_exits() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let entries = vec![entry(2, "two"), entry(1, "one")];
        state.reconcile(&entries, &style, 1_000);
        assert!(state.visible);
        assert_eq!(state.card_ids(), vec![2, 1]);
        assert_eq!(state.exiting_ids(), Vec::<u32>::new());
        let frame = state.frame(&entries, &style, 1_200, 800.0);
        assert_eq!(frame.cards.len(), 2);
        assert_eq!(frame.cards[0].visual.opacity, 1.0);
        assert_eq!(frame.cards[0].layout.card.y, 0.0);
        assert!(frame.cards[1].layout.card.y > frame.cards[0].layout.card.bottom() - 1.0);
        let region = frame.input_region.unwrap();
        assert_eq!(region.width, 360);
        assert_eq!(region.x, 220);

        // Remove the newest card: it exits first and the column stays visible.
        let remaining = vec![entry(1, "one")];
        state.reconcile(&remaining, &style, 2_000);
        assert_eq!(state.card_ids(), vec![1]);
        assert_eq!(state.exiting_ids(), vec![2]);
        let exit_start = state.frame(&remaining, &style, 2_000, 800.0);
        assert_eq!(exit_start.exiting.len(), 1);
        assert_eq!(exit_start.exiting[0].visual.opacity, 1.0);
        let exit_half = state.frame(&remaining, &style, 2_100, 800.0);
        assert!((exit_half.exiting[0].visual.opacity - 0.5).abs() < 1e-9);
        assert!(exit_half.exiting[0].slot_rect.height < exit_start.exiting[0].slot_rect.height);
        state.reconcile(&remaining, &style, 2_240);
        assert!(state.exiting_ids().is_empty());
        assert!(state.visible);
        state.reconcile(&[], &style, 3_000);
        state.tick(3_300);
        assert!(!state.visible);
    }

    #[test]
    fn visibility_tracks_cards_and_exits() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        assert!(!state.visible);
        state.reconcile(&[], &style, 0);
        assert!(!state.visible);
        state.reconcile(&[entry(1, "one")], &style, 100);
        assert!(state.visible);
        state.reconcile(&[], &style, 200);
        assert!(state.visible);
        assert!(!state.exiting_ids().is_empty());
        state.tick(500);
        assert!(!state.visible);
    }

    #[test]
    fn hit_test_routes_close_action_and_card() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let entries = vec![entry(1, "one")];
        state.reconcile(&entries, &style, 1_000);
        let frame = state.frame(&entries, &style, 1_500, 800.0);
        let card = &frame.cards[0].layout;
        let close = Rect2::new(
            card.close.x + card.close.width / 2.0,
            card.close.y + card.close.height / 2.0,
            1.0,
            1.0,
        );
        assert_eq!(
            state.hit_test(&entries, &style, 1_500, 800.0, close.x, close.y),
            Some(PopupHover {
                card_id: 1,
                target: PopupTarget::Close
            })
        );
        let action = &card.actions[0].rect;
        assert_eq!(
            state.hit_test(
                &entries,
                &style,
                1_500,
                800.0,
                action.x + 2.0,
                action.y + 2.0
            ),
            Some(PopupHover {
                card_id: 1,
                target: PopupTarget::Action(0)
            })
        );
        let body = Rect2::new(card.body.x + 2.0, card.body.y + 2.0, 1.0, 1.0);
        assert_eq!(
            state.hit_test(&entries, &style, 1_500, 800.0, body.x, body.y),
            Some(PopupHover {
                card_id: 1,
                target: PopupTarget::Card
            })
        );
        assert_eq!(
            state.hit_test(&entries, &style, 1_500, 800.0, 5.0, 5.0),
            None
        );
    }

    #[test]
    fn swipe_threshold_and_fade_rules_apply() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let entries = vec![entry(1, "one")];
        state.reconcile(&entries, &style, 1_000);
        assert!(!PopupSurfaceState::swipe_passes(119.0, &style));
        assert!(PopupSurfaceState::swipe_passes(120.0, &style));
        state.set_swipe(1, -120.0, &style);
        let frame = state.frame(&entries, &style, 1_500, 800.0);
        assert_eq!(frame.cards[0].visual.swipe_fade, 0.3);
    }

    #[test]
    fn render_states_are_deterministic_and_distinct() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let mut noti = entry(1, "Screenshot saved");
        noti.image = Some("fake-image".into());
        noti.hints.insert("value".into(), HintValue::Int(75));
        state.set_image_size(1, 160, 90);
        let entries = vec![noti.clone()];
        state.reconcile(&entries, &style, 1_000);
        let first = state
            .render_png(&entries, &style, 1_000, 1.0, 800.0, 400.0)
            .unwrap();
        let again = state
            .render_png(&entries, &style, 1_000, 1.0, 800.0, 400.0)
            .unwrap();
        assert_eq!(first, again);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
        let mid_entry = state
            .render_png(&entries, &style, 1_100, 1.0, 800.0, 400.0)
            .unwrap();
        assert_ne!(first, mid_entry);
        state.hovered = Some(PopupHover {
            card_id: 1,
            target: PopupTarget::Close,
        });
        let hover = state
            .render_png(&entries, &style, 1_200, 1.0, 800.0, 400.0)
            .unwrap();
        assert_ne!(mid_entry, hover);
        let mut critical = noti.clone();
        critical.urgency = Urgency::Critical;
        let critical_png =
            render_popup_card_phase(&critical, &style, 1_200, 800.0, 400.0, 1.0).unwrap();
        assert_ne!(hover, critical_png);
    }

    #[test]
    fn exit_phase_render_clips_the_collapsing_card() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let entries = vec![entry(1, "one")];
        state.reconcile(&entries, &style, 1_000);
        let full = state
            .render_png(&entries, &style, 1_200, 1.0, 800.0, 400.0)
            .unwrap();
        state.reconcile(&[], &style, 2_000);
        let half_exit = state
            .render_png(&[], &style, 2_100, 1.0, 800.0, 400.0)
            .unwrap();
        assert_eq!(
            half_exit,
            state
                .render_png(&[], &style, 2_100, 1.0, 800.0, 400.0)
                .unwrap()
        );
        assert_ne!(full, half_exit);
        let frame = state.frame(&[], &style, 2_100, 800.0);
        assert_eq!(frame.cards.len(), 0);
        assert_eq!(frame.exiting.len(), 1);
        assert!(frame.exiting[0].visual.opacity < 1.0);
        assert!(frame.input_region.is_some());
    }

    fn with_body(mut noti: NotificationEntry, body: &str, actions: bool) -> NotificationEntry {
        noti.body = body.into();
        if !actions {
            noti.actions.clear();
        }
        noti
    }

    fn alpha_at(png: &[u8], x: i32, y: i32) -> u8 {
        let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(png)).unwrap();
        let stride = surface.stride() as usize;
        let mut alpha = 0u8;
        surface
            .with_data(|data| {
                alpha = data[y as usize * stride + x as usize * 4 + 3];
            })
            .unwrap();
        alpha
    }

    #[test]
    fn three_stacked_popups_size_to_content_and_hit_painted_rects() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let short = with_body(entry(3, "short"), "one line", false);
        let multiline = with_body(entry(2, "long"), "line one\nline two\nline three", false);
        let with_action = with_body(entry(1, "action"), "one line", true);
        let entries = vec![short, multiline, with_action];
        state.reconcile(&entries, &style, 1_000);
        let frame = state.frame(&entries, &style, 1_500, 800.0);
        assert_eq!(frame.cards.len(), 3);
        let heights: Vec<f64> = frame
            .cards
            .iter()
            .map(|card| card.layout.card.height)
            .collect();
        assert_eq!(heights, vec![79.0, 114.0, 130.0]);
        for index in 1..frame.cards.len() {
            let previous = frame.cards[index - 1].layout.card;
            let current = frame.cards[index].layout.card;
            assert_eq!(current.y, previous.bottom() + style.popup_spacing);
        }
        let last = frame.cards.last().unwrap().layout.card;
        let layer_height = state.layer_surface_height(&entries, &style, 1_500, 800.0);
        assert_eq!(layer_height as f64, last.bottom() + style.popup_spacing);
        let region = frame.input_region.unwrap();
        assert_eq!(region.x, 220);
        assert_eq!(region.width, 360);
        assert_eq!(region.height, layer_height as i32);

        for card in &frame.cards {
            let layout = &card.layout;
            let body = Rect2::new(layout.body.x + 2.0, layout.body.y + 2.0, 1.0, 1.0);
            assert_eq!(
                state.hit_test(&entries, &style, 1_500, 800.0, body.x, body.y),
                Some(PopupHover {
                    card_id: card.id,
                    target: PopupTarget::Card
                })
            );
            let close_x = layout.close.x + layout.close.width / 2.0;
            let close_y = layout.close.y + layout.close.height / 2.0;
            assert_eq!(
                state.hit_test(&entries, &style, 1_500, 800.0, close_x, close_y),
                Some(PopupHover {
                    card_id: card.id,
                    target: PopupTarget::Close
                })
            );
        }
        let action = &frame.cards[2].layout.actions[0].rect;
        assert_eq!(
            state.hit_test(
                &entries,
                &style,
                1_500,
                800.0,
                action.x + 2.0,
                action.y + 2.0
            ),
            Some(PopupHover {
                card_id: 1,
                target: PopupTarget::Action(0)
            })
        );

        let png = state
            .render_png(&entries, &style, 1_500, 1.0, 800.0, f64::from(layer_height))
            .unwrap();
        let column_x = frame.column.x as i32;
        for card in &frame.cards {
            let rect = card.layout.card;
            let inside_y = (rect.bottom() - 2.0) as i32;
            assert!(alpha_at(&png, column_x + 180, inside_y) >= 120);
        }
        for index in 0..frame.cards.len() - 1 {
            let bottom = frame.cards[index].layout.card.bottom() as i32;
            let gap_y = bottom + (style.popup_spacing / 2.0) as i32;
            assert!(alpha_at(&png, column_x + 180, gap_y) < 100);
        }
    }

    #[test]
    fn replacement_add_remove_and_exit_recompute_stack_slots() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let first = with_body(entry(2, "first"), "one line", false);
        let second = with_body(entry(1, "second"), "one line", false);
        let entries = vec![first.clone(), second.clone()];
        state.reconcile(&entries, &style, 1_000);
        let before = state.frame(&entries, &style, 1_500, 800.0);
        assert_eq!(before.cards[0].layout.card.height, 79.0);
        assert_eq!(before.cards[1].layout.card.y, 87.0);
        let height_before = state.layer_surface_height(&entries, &style, 1_500, 800.0);

        let replaced = with_body(entry(2, "first"), "one\ntwo\nthree\nfour\nfive\nsix", false);
        let entries = vec![replaced, second.clone()];
        state.reconcile(&entries, &style, 2_000);
        let after = state.frame(&entries, &style, 2_500, 800.0);
        assert!(after.cards[0].layout.card.height > 79.0);
        assert_eq!(
            after.cards[1].layout.card.y,
            after.cards[0].layout.card.bottom() + style.popup_spacing
        );
        let height_after = state.layer_surface_height(&entries, &style, 2_500, 800.0);
        assert!(height_after > height_before);
        assert_eq!(
            f64::from(height_after),
            after.cards[1].layout.card.bottom() + style.popup_spacing
        );

        let remaining = vec![second.clone()];
        state.reconcile(&remaining, &style, 3_000);
        assert_eq!(state.card_ids(), vec![1]);
        assert_eq!(state.exiting_ids(), vec![2]);
        let exiting_height = after.cards[0].layout.card.height;
        let exiting = state.frame(&remaining, &style, 3_000, 800.0);
        assert_eq!(exiting.exiting.len(), 1);
        assert_eq!(exiting.exiting[0].slot_rect.y, 87.0);
        assert_eq!(
            exiting.exiting[0].slot_rect.height,
            exiting_height + style.popup_spacing
        );
        let exit_height = state.layer_surface_height(&remaining, &style, 3_000, 800.0);
        assert_eq!(
            f64::from(exit_height),
            87.0 + exiting_height + style.popup_spacing
        );
        let mid = state.frame(&remaining, &style, 3_100, 800.0);
        assert!(mid.exiting[0].slot_rect.height < exiting.exiting[0].slot_rect.height);
        assert_eq!(
            state.layer_surface_height(&remaining, &style, 3_100, 800.0),
            exit_height
        );
        let later = 3_000 + style.transition_ms.max(0.0).round() as u64 + COLLAPSE_LINGER_MS;
        state.reconcile(&remaining, &style, later);
        assert!(state.exiting_ids().is_empty());
        let settled = state.frame(&remaining, &style, later, 800.0);
        assert_eq!(settled.cards.len(), 1);
        assert_eq!(settled.cards[0].layout.card.y, 0.0);
        assert_eq!(
            state.layer_surface_height(&remaining, &style, later, 800.0),
            87
        );
    }

    #[test]
    fn entrance_keeps_stack_slots_and_layer_height_stable() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let entries = vec![
            with_body(entry(2, "new"), "one line", false),
            with_body(entry(1, "old"), "line one\nline two", true),
        ];
        state.reconcile(&entries, &style, 1_000);
        let start = state.frame(&entries, &style, 1_000, 800.0);
        assert_eq!(start.cards[0].visual.opacity, 0.0);
        assert_eq!(start.cards[1].layout.card.y, 87.0);
        let layer_height = state.layer_surface_height(&entries, &style, 1_000, 800.0);
        let mid = state.frame(&entries, &style, 1_100, 800.0);
        assert!(mid.cards[0].visual.opacity > 0.0);
        assert!(mid.cards[0].visual.opacity < 1.0);
        assert_eq!(mid.cards[1].layout.card.y, 87.0);
        assert_eq!(
            state.layer_surface_height(&entries, &style, 1_100, 800.0),
            layer_height
        );
    }

    #[test]
    fn action_buttons_wrap_and_grow_card_height() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let mut noti = entry(1, "actions");
        noti.actions = (0..4)
            .map(|index| tinshell_services::NotificationAction {
                id: format!("action-{index}"),
                label: format!("Action {index}"),
            })
            .collect();
        let entries = vec![noti];
        state.reconcile(&entries, &style, 1_000);
        let frame = state.frame(&entries, &style, 1_500, 800.0);
        let layout = &frame.cards[0].layout;
        assert_eq!(layout.actions.len(), 4);
        let row_top = layout.actions[0].rect.y;
        assert!(
            layout
                .actions
                .iter()
                .any(|action| action.rect.y > row_top + 20.0)
        );
        let max_bottom = layout
            .actions
            .iter()
            .map(|action| action.rect.bottom())
            .fold(0.0f64, f64::max);
        assert!(layout.card.bottom() >= max_bottom + 14.0);
        let action = layout.actions.last().unwrap().rect;
        assert_eq!(
            state.hit_test(
                &entries,
                &style,
                1_500,
                800.0,
                action.x + 2.0,
                action.y + 2.0
            ),
            Some(PopupHover {
                card_id: 1,
                target: PopupTarget::Action(3)
            })
        );
    }

    #[test]
    fn tall_image_grows_card_height_beyond_text_content() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let mut noti = with_body(entry(1, "image"), "one line", false);
        noti.image = Some("fake-image".into());
        state.set_image_size(1, 40, 160);
        let entries = vec![noti];
        state.resolve_images(&entries, &style);
        state.set_image_size(1, 40, 160);
        state.reconcile(&entries, &style, 1_000);
        let frame = state.frame(&entries, &style, 1_500, 800.0);
        let layout = &frame.cards[0].layout;
        assert_eq!(layout.body_image.map(|rect| rect.height), Some(80.0));
        assert_eq!(layout.card.height, 12.0 + 80.0);
        assert_eq!(
            state.layer_surface_height(&entries, &style, 1_500, 800.0),
            100
        );
    }
}
