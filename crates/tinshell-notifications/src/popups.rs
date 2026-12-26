//! Popup overlay stack, exit transitions, input region and rendering.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tinshell_ui::{HeadlessSurface, RenderTarget, TextStyleWeight, UiError};
use tinshell_window::{InputRegion, RectI};

use crate::card::{
    ActionButton, ActionLayout, CardImageOptions, CardLayout, CardVariant, CardVisualState,
    action_button_width, card_action_buttons, copy_code, plain_body, relative_time, thumbnail_box,
};
use crate::notifd::NotificationEntry;
use crate::paint::{Rect2, measure_text_width_weight, measure_wrapped_height};
use crate::style::NotificationStyle;

/// Top margin of the popup column, matching the v1 column's 8 px inset.
pub const POPUP_MARGIN_TOP: f64 = 8.0;
/// Popup action button height.
pub(crate) const POPUP_BUTTON_HEIGHT: f64 = 32.0;
/// Extra time a collapsed slot stays before it is dropped.
pub const COLLAPSE_LINGER_MS: u64 = 40;
/// Frame interval for popup entrance and exit transitions.
pub const FRAME_INTERVAL_MS: u64 = 16;
/// Minimum swipe threshold in logical pixels.
pub const SWIPE_MIN_PX: f64 = 80.0;

const POPUP_CARD_PAD_X: f64 = 12.0;
const POPUP_CARD_PAD_Y: f64 = 6.0;
const POPUP_HEAD_PAD_X: f64 = 8.0;
const POPUP_HEAD_MARGIN_BOTTOM: f64 = 2.0;
const POPUP_HEAD_GAP: f64 = 8.0;
const POPUP_HEADER_ICON: f64 = 18.0;
const POPUP_CLOSE_ALLOC_WIDTH: f64 = 8.0;
const POPUP_HEADER_HEIGHT: f64 = 22.0;
const POPUP_MAIN_TOP: f64 = 30.0;
const POPUP_MAIN_PAD: f64 = 8.0;
const POPUP_TEXT_PAD_X: f64 = 4.0;
const POPUP_BODY_TOP: f64 = 38.0;
const POPUP_THUMB_GAP: f64 = 12.0;
const POPUP_ACTION_PAD_TOP: f64 = 4.0;
const POPUP_ACTION_PAD_BOTTOM: f64 = 8.0;
const POPUP_ACTION_PAD_X: f64 = 8.0;
const POPUP_ACTION_GAP: f64 = 4.0;
const POPUP_MAX_CHARS: usize = 30;
const POPUP_MAX_ACTION_COLUMNS: usize = 7;

fn frame_deadline(origin_ms: u64, now_ms: u64, end_ms: u64) -> Option<u64> {
    if now_ms >= end_ms {
        return None;
    }
    if now_ms < origin_ms {
        return Some(origin_ms.min(end_ms));
    }
    let steps = now_ms.saturating_sub(origin_ms) / FRAME_INTERVAL_MS + 1;
    Some(
        origin_ms
            .saturating_add(steps.saturating_mul(FRAME_INTERVAL_MS))
            .min(end_ms),
    )
}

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

struct PopupButton {
    button: ActionButton,
    width: f64,
}

trait PopupButtonExt {
    fn action_row_natural(&self) -> f64;
    fn rows(&self, max_per_line: usize) -> Vec<Vec<usize>>;
}

impl PopupButtonExt for [PopupButton] {
    fn action_row_natural(&self) -> f64 {
        if self.is_empty() {
            return POPUP_ACTION_PAD_X * 2.0;
        }
        let max_per_line = self.len().clamp(1, POPUP_MAX_ACTION_COLUMNS);
        let mut widest = POPUP_ACTION_PAD_X * 2.0;
        for chunk in self.chunks(max_per_line) {
            let buttons: f64 = chunk.iter().map(|button| button.width).sum();
            let gaps = chunk.len().saturating_sub(1) as f64 * POPUP_ACTION_GAP;
            widest = widest.max(POPUP_ACTION_PAD_X * 2.0 + buttons + gaps);
        }
        widest
    }

    fn rows(&self, max_per_line: usize) -> Vec<Vec<usize>> {
        let columns = max_per_line.clamp(1, POPUP_MAX_ACTION_COLUMNS);
        self.iter()
            .enumerate()
            .fold(Vec::<Vec<usize>>::new(), |mut rows, (index, _)| {
                if index % columns == 0 {
                    rows.push(Vec::new());
                }
                if let Some(row) = rows.last_mut() {
                    row.push(index);
                }
                rows
            })
    }
}

fn popup_text_width(text: &str, size: f64, weight: TextStyleWeight) -> f64 {
    measure_text_width_weight(text, size, weight).ceil()
}

fn popup_max_chars_width(size: f64, weight: TextStyleWeight) -> f64 {
    let marker = "M".repeat(POPUP_MAX_CHARS);
    measure_text_width_weight(&marker, size, weight).ceil()
}

pub(crate) fn popup_app_name(entry: &NotificationEntry) -> String {
    let app = entry.app_name.trim();
    if !app.is_empty() {
        return app.to_string();
    }
    entry
        .desktop_entry
        .as_deref()
        .map(str::trim)
        .filter(|desktop| !desktop.is_empty())
        .unwrap_or("")
        .to_string()
}

fn popup_summary_natural_width(entry: &NotificationEntry, style: &NotificationStyle) -> f64 {
    if entry.summary.is_empty() {
        return 0.0;
    }
    let natural = popup_text_width(
        &entry.summary,
        style.summary_font_size,
        TextStyleWeight::Bold,
    );
    natural.min(popup_max_chars_width(
        style.summary_font_size,
        TextStyleWeight::Bold,
    ))
}

fn popup_header_natural_width(
    entry: &NotificationEntry,
    style: &NotificationStyle,
    now_sec: i64,
) -> f64 {
    let app_name = popup_app_name(entry);
    let mut widths = vec![POPUP_HEADER_ICON];
    if !app_name.is_empty() {
        widths.push(popup_text_width(&app_name, 12.0, TextStyleWeight::Normal));
    }
    widths.push(popup_summary_natural_width(entry, style));
    widths.push(popup_text_width(
        &relative_time(now_sec, entry.time),
        style.time_font_size,
        TextStyleWeight::Normal,
    ));
    widths.push(POPUP_CLOSE_ALLOC_WIDTH);
    let children: f64 = widths.iter().sum();
    let gaps = widths.len().saturating_sub(1) as f64 * POPUP_HEAD_GAP;
    POPUP_HEAD_PAD_X * 2.0 + children + gaps
}

fn popup_buttons(
    entry: &NotificationEntry,
    live: bool,
    style: &NotificationStyle,
) -> (Vec<PopupButton>, usize, bool) {
    let buttons = card_action_buttons(entry, live, style);
    let copy_slots = usize::from(copy_code(entry, style).is_some());
    let action_slots = if live { entry.actions.len() } else { 0 } + copy_slots;
    let has_action_row = !buttons.is_empty() || action_slots > 0;
    let max_per_line = action_slots
        .max(buttons.len())
        .clamp(1, POPUP_MAX_ACTION_COLUMNS);
    let measured = buttons
        .into_iter()
        .map(|button| {
            let width = action_button_width(&button.label);
            PopupButton { button, width }
        })
        .collect();
    (measured, max_per_line, has_action_row)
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

fn popup_card_natural_width(
    entry: &NotificationEntry,
    live: bool,
    style: &NotificationStyle,
    now_sec: i64,
    options: CardImageOptions,
) -> f64 {
    let thumb = options
        .popup_image_size
        .filter(|_| entry.image.is_some())
        .map(|(w, h)| thumbnail_box(w, h, style.thumbnail_size));
    let head_natural = popup_header_natural_width(entry, style, now_sec);
    let body_text = popup_display_body(entry);
    let body_trimmed = body_text.trim();
    let body_natural = if body_trimmed.is_empty() {
        0.0
    } else {
        popup_text_width(body_trimmed, style.body_font_size, TextStyleWeight::Normal).min(
            popup_max_chars_width(style.body_font_size, TextStyleWeight::Normal),
        )
    };
    let main_natural = POPUP_MAIN_PAD * 2.0 + POPUP_TEXT_PAD_X * 2.0 + body_natural;
    let (buttons, _, has_action_row) = popup_buttons(entry, live, style);
    let actions_natural = if has_action_row {
        buttons.action_row_natural()
    } else {
        0.0
    };
    let content_natural = head_natural.max(main_natural).max(actions_natural);
    let shift = thumb.map(|(w, _)| w + POPUP_THUMB_GAP).unwrap_or(0.0);
    let row_natural = shift + content_natural;
    (row_natural + POPUP_CARD_PAD_X * 2.0).max(style.popup_width)
}

/// Natural width of one popup card.
pub(crate) fn popup_card_width(
    entry: &NotificationEntry,
    style: &NotificationStyle,
    now_sec: i64,
    options: CardImageOptions,
) -> f64 {
    popup_card_natural_width(entry, true, style, now_sec, options)
}

/// Lay out one popup card with v1 auto height: header, wrapped body, action
/// rows and optional thumbnail. Returns absolute surface coordinates.
#[allow(clippy::too_many_arguments)]
pub(crate) fn popup_card_layout(
    entry: &NotificationEntry,
    live: bool,
    style: &NotificationStyle,
    now_sec: i64,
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
    let shift = thumb.map(|(w, _)| w + POPUP_THUMB_GAP).unwrap_or(0.0);
    let row_width = (card_width - POPUP_CARD_PAD_X * 2.0).max(1.0);
    let content_width = (row_width - shift).max(1.0);
    let content_x = origin_x + POPUP_CARD_PAD_X + shift;
    let head_x = content_x;
    let head_y = origin_y + POPUP_CARD_PAD_Y;
    let head = Rect2::new(head_x, head_y, content_width, POPUP_HEADER_HEIGHT);
    let inner_x = content_x + POPUP_HEAD_PAD_X;
    let header_icon = Rect2::new(
        inner_x,
        head_y + (POPUP_HEADER_HEIGHT - POPUP_HEADER_ICON) / 2.0,
        POPUP_HEADER_ICON,
        POPUP_HEADER_ICON,
    );

    let app_label = popup_app_name(entry);
    let mut cursor_x = inner_x + POPUP_HEADER_ICON + POPUP_HEAD_GAP;
    let app_name = if app_label.is_empty() {
        None
    } else {
        let width = popup_text_width(&app_label, 12.0, TextStyleWeight::Normal);
        let rect = Rect2::new(cursor_x, head_y, width, POPUP_HEADER_HEIGHT);
        cursor_x += width + POPUP_HEAD_GAP;
        Some(rect)
    };
    let time_text = relative_time(now_sec, entry.time);
    let time_width = popup_text_width(&time_text, style.time_font_size, TextStyleWeight::Normal);
    let close_x = origin_x + card_width - 28.0;
    let time_right = (origin_x + card_width - 28.0 - POPUP_HEAD_GAP).max(cursor_x);
    let time_x = (time_right - time_width).max(cursor_x);
    let time = Rect2::new(time_x, head_y, time_width, POPUP_HEADER_HEIGHT);
    let summary_right = (time_x - POPUP_HEAD_GAP).max(cursor_x);
    let summary = Rect2::new(
        cursor_x,
        head_y,
        (summary_right - cursor_x).max(1.0),
        POPUP_HEADER_HEIGHT,
    );
    let close = Rect2::new(close_x, origin_y + POPUP_CARD_PAD_Y, 22.0, 22.0);

    let main_y = origin_y + POPUP_MAIN_TOP;
    let body_width = (content_width - 24.0).max(1.0);
    let body_text = popup_display_body(entry);
    let body_trimmed = body_text.trim();
    let body_height = if body_trimmed.is_empty() {
        0.0
    } else {
        measure_wrapped_height(
            body_trimmed,
            style.body_font_size,
            TextStyleWeight::Normal,
            body_width,
        )
    };
    let main_height = body_height + POPUP_MAIN_PAD * 2.0;
    let body_x = origin_x + 24.0 + shift;
    let body = Rect2::new(body_x, origin_y + POPUP_BODY_TOP, body_width, body_height);

    let (buttons, max_per_line, has_action_row) = popup_buttons(entry, live, style);
    let action_rows = buttons.rows(max_per_line);
    let action_row_height = if has_action_row {
        let lines = action_rows.len() as f64;
        POPUP_ACTION_PAD_TOP
            + lines * POPUP_BUTTON_HEIGHT
            + (lines - 1.0).max(0.0) * POPUP_ACTION_GAP
            + POPUP_ACTION_PAD_BOTTOM
    } else {
        0.0
    };
    let actions_top = main_y + main_height;
    let start_x = origin_x + POPUP_CARD_PAD_X + POPUP_ACTION_PAD_X + shift;
    let mut actions = Vec::new();
    for (line_index, row) in action_rows.iter().enumerate() {
        let mut x = start_x;
        let line_y = actions_top
            + POPUP_ACTION_PAD_TOP
            + line_index as f64 * (POPUP_BUTTON_HEIGHT + POPUP_ACTION_GAP);
        for index in row {
            let button = &buttons[*index];
            actions.push(ActionLayout {
                button: button.button.clone(),
                rect: Rect2::new(x, line_y, button.width, POPUP_BUTTON_HEIGHT),
            });
            x += button.width + POPUP_ACTION_GAP;
        }
    }
    let content_height =
        POPUP_HEADER_HEIGHT + POPUP_HEAD_MARGIN_BOTTOM + main_height + action_row_height;
    let thumb_height = thumb.map(|(_, h)| h).unwrap_or(0.0);
    let row_height = content_height.max(thumb_height);
    let card_height = POPUP_CARD_PAD_Y * 2.0 + row_height;
    let card = Rect2::new(origin_x, origin_y, card_width, card_height);
    let main = Rect2::new(content_x, main_y, content_width, main_height);
    let body_image = thumb.map(|(w, h)| {
        Rect2::new(
            origin_x + POPUP_CARD_PAD_X,
            origin_y + POPUP_CARD_PAD_Y,
            w,
            h,
        )
    });
    CardLayout {
        entry_id: entry.id,
        card,
        head,
        header_icon,
        app_name,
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

    /// True while an active or collapsing card still has animation frames.
    pub fn has_animations(&self) -> bool {
        !self.cards.is_empty() || !self.exiting.is_empty()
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
            match crate::image_cache::load_still_capped(Path::new(path), cap, cap) {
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

    fn column_width(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_sec: i64,
    ) -> f64 {
        entries
            .iter()
            .map(|entry| popup_card_width(entry, style, now_sec, self.image_options(entry)))
            .chain(self.exiting.iter().map(|card| {
                popup_card_width(&card.entry, style, now_sec, self.image_options(&card.entry))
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
        let now_sec = now_ms.div_euclid(1000) as i64;
        let removal_width = entries
            .iter()
            .map(|entry| popup_card_width(entry, style, now_sec, self.image_options(entry)))
            .chain(
                before
                    .iter()
                    .filter_map(|id| self.known.get(id))
                    .map(|entry| {
                        popup_card_width(entry, style, now_sec, self.image_options(entry))
                    }),
            )
            .chain(self.exiting.iter().map(|card| {
                popup_card_width(&card.entry, style, now_sec, self.image_options(&card.entry))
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
                    now_sec,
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

    /// Earliest frame or drop deadline for active and exiting transitions.
    pub fn next_animation_deadline_ms(
        &self,
        style: &NotificationStyle,
        now_ms: u64,
    ) -> Option<u64> {
        let transition_ms = style.transition_ms.max(0.0).round() as u64;
        let mut next: Option<u64> = None;
        let mut merge = |deadline: u64| {
            next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
        };
        if transition_ms > 0 {
            for card in &self.cards {
                let end = card.created_ms.saturating_add(transition_ms);
                if let Some(deadline) = frame_deadline(card.created_ms, now_ms, end) {
                    merge(deadline);
                }
            }
        }
        for card in &self.exiting {
            let collapse_end = card.started_ms.saturating_add(card.duration_ms);
            let drop_ms = collapse_end.saturating_add(COLLAPSE_LINGER_MS);
            if let Some(deadline) = frame_deadline(card.started_ms, now_ms, collapse_end) {
                merge(deadline);
            } else if now_ms < drop_ms {
                merge(drop_ms);
            } else {
                merge(now_ms);
            }
        }
        next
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
        let now_sec = now_ms.div_euclid(1000) as i64;
        let width = self.column_width(entries, style, now_sec);
        let mut height = 0.0;
        for card in &self.cards {
            if let Some(entry) = entries.iter().find(|entry| entry.id == card.id) {
                let layout = popup_card_layout(
                    entry,
                    true,
                    style,
                    now_sec,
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
        let now_sec = now_ms.div_euclid(1000) as i64;
        let width = self.column_width(entries, style, now_sec);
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
                now_sec,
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
                now_sec,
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

    /// Layer-shell height for the current popup content: top margin, active
    /// cards and the visible part of any collapsing slots.
    pub fn layer_surface_height(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        surface_width: f64,
    ) -> u32 {
        let frame = self.frame(entries, style, now_ms, surface_width);
        frame.column.bottom().ceil().max(1.0) as u32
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

/// Rounded-rectangle blur region for the visible popup cards.
///
/// The compositor blurs the whole layer-surface box on a rectangular layer;
/// sending this region through `ext_background_effect_v1` limits the blur to
/// the cards' painted rounded shapes without corner or gap backing.
pub fn popup_blur_region(frame: &PopupFrame, radius: f64) -> InputRegion {
    let mut region = InputRegion::new();
    if !frame.visible {
        return region;
    }
    for card in &frame.cards {
        add_rounded_rect_region(&mut region, card.layout.card, radius);
    }
    for exiting in &frame.exiting {
        // Blur only the part of the collapsing card still inside its slot so
        // the vacated area below the shrinking card stays unblurred.
        let rect = Rect2::new(
            exiting.layout.card.x,
            exiting.layout.card.y + exiting.visual.translate_y,
            exiting.layout.card.width,
            exiting.layout.card.height,
        );
        add_rounded_rect_region_clipped(&mut region, rect, radius, exiting.slot_rect);
    }
    region
}

fn add_rounded_rect_region(region: &mut InputRegion, rect: Rect2, radius: f64) {
    add_rounded_rect_region_clipped(region, rect, radius, rect);
}

fn add_rounded_rect_region_clipped(
    region: &mut InputRegion,
    rect: Rect2,
    radius: f64,
    clip: Rect2,
) {
    let left = rect.x;
    let right = rect.right();
    let top = rect.y;
    let bottom = rect.bottom();
    if right <= left || bottom <= top || clip.right() <= clip.x || clip.bottom() <= clip.y {
        return;
    }
    let radius = radius.clamp(0.0, rect.width.min(rect.height) / 2.0);
    let clip_left = clip.x.ceil() as i32;
    let clip_right = clip.right().floor() as i32;
    let first_row = top.floor() as i32;
    let last_row = bottom.ceil() as i32;
    let mut run: Option<(i32, i32, i32, i32)> = None;
    for row in first_row..last_row {
        let cy = f64::from(row) + 0.5;
        if cy <= top || cy >= bottom || cy <= clip.y || cy >= clip.bottom() {
            continue;
        }
        let d = (cy - top).min(bottom - cy);
        let inset = if radius > 0.0 && d < radius {
            let dy = radius - d;
            radius - (radius * radius - dy * dy).max(0.0).sqrt()
        } else {
            0.0
        };
        let l = ((left + inset).ceil() as i32).max(clip_left);
        let rgt = ((right - inset).floor() as i32).min(clip_right);
        if rgt <= l {
            continue;
        }
        if let Some((rl, rr, _start, end)) = &mut run
            && *rl == l
            && *rr == rgt
            && *end == row
        {
            *end = row + 1;
            continue;
        }
        if let Some((rl, rr, start, end)) = run.take() {
            region.add(RectI::new(rl, start, rr - rl, end - start));
        }
        run = Some((l, rgt, row, row + 1));
    }
    if let Some((l, rgt, start, end)) = run {
        region.add(RectI::new(l, start, rgt - l, end - start));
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
    use crate::notifd::{HintValue, NotificationInput, NotificationStore};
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
        assert_eq!(frame.cards[0].layout.card.y, POPUP_MARGIN_TOP);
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
    fn frame_stepped_entrance_and_exit_follow_16ms_deadlines() {
        let style = style();
        let entry = entry(1, "one");
        let mut state = PopupSurfaceState::new();
        state.reconcile(std::slice::from_ref(&entry), &style, 1_000);
        let mut now = 1_000;
        let mut last_opacity = 0.0;
        let mut steps = 0;
        while let Some(deadline) = state.next_animation_deadline_ms(&style, now) {
            assert!(
                deadline > now,
                "deadline {deadline} must advance past {now}"
            );
            assert!(deadline - now <= FRAME_INTERVAL_MS);
            now = deadline;
            let frame = state.frame(std::slice::from_ref(&entry), &style, now, 800.0);
            let opacity = frame.cards[0].visual.opacity;
            assert!(opacity > last_opacity, "opacity did not advance at {now}");
            assert!(opacity <= 1.0);
            last_opacity = opacity;
            state.tick(now);
            steps += 1;
            assert!(steps < 100, "entrance transition did not settle");
        }
        assert_eq!(now, 1_200);
        assert_eq!(last_opacity, 1.0);
        assert_eq!(state.next_animation_deadline_ms(&style, now), None);

        state.reconcile(&[], &style, 2_000);
        assert_eq!(state.exiting_ids(), vec![1]);
        let start = state.frame(&[], &style, 2_000, 800.0);
        let start_height = start.exiting[0].slot_rect.height;
        let mut last_height = start_height;
        let mut last_opacity = start.exiting[0].visual.opacity;
        let mut now = 2_000;
        while let Some(deadline) = state.next_animation_deadline_ms(&style, now) {
            assert!(deadline > now);
            now = deadline;
            if !state.exiting_ids().is_empty() {
                let frame = state.frame(&[], &style, now, 800.0);
                let exiting = &frame.exiting[0];
                assert!(exiting.slot_rect.height <= last_height);
                assert!(exiting.visual.opacity <= last_opacity);
                last_height = exiting.slot_rect.height;
                last_opacity = exiting.visual.opacity;
            }
            state.tick(now);
        }
        assert_eq!(
            now,
            2_000 + style.transition_ms.round() as u64 + COLLAPSE_LINGER_MS
        );
        assert!(state.exiting_ids().is_empty());
        assert!(!state.visible);
        assert_eq!(last_height, 0.0);
        assert_eq!(last_opacity, 0.0);
    }

    #[test]
    fn zero_duration_transition_drops_after_collapse_linger() {
        let mut style = style();
        style.transition_ms = 0.0;
        let entry = entry(1, "one");
        let mut state = PopupSurfaceState::new();
        state.reconcile(std::slice::from_ref(&entry), &style, 1_000);
        assert_eq!(state.next_animation_deadline_ms(&style, 1_000), None);
        let frame = state.frame(std::slice::from_ref(&entry), &style, 1_000, 800.0);
        assert_eq!(frame.cards[0].visual.opacity, 1.0);
        state.reconcile(&[], &style, 2_000);
        assert_eq!(state.exiting_ids(), vec![1]);
        assert_eq!(
            state.next_animation_deadline_ms(&style, 2_000),
            Some(2_000 + COLLAPSE_LINGER_MS)
        );
        state.tick(2_000 + COLLAPSE_LINGER_MS);
        assert!(state.exiting_ids().is_empty());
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

    fn first_glyph_row(png: &[u8], scale: f64, body: Rect2, bg_x: f64) -> i32 {
        let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(png)).unwrap();
        let (width, height) = (surface.width(), surface.height());
        let stride = surface.stride() as usize;
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        surface
            .with_data(|data| {
                for y in 0..height {
                    let row = y as usize * stride;
                    pixels.extend_from_slice(&data[row..row + (width * 4) as usize]);
                }
            })
            .unwrap();
        let x0 = (body.x * scale).floor() as usize;
        let x1 = ((body.x + body.width) * scale).ceil() as usize;
        let y0 = (body.y * scale).floor() as usize;
        let bg_x = (bg_x * scale).floor() as usize;
        for dy in 0..((body.height * scale).ceil() as usize) {
            let y = y0 + dy;
            if y >= height as usize {
                break;
            }
            let bg = pixels[y * stride + bg_x * 4 + 3] as i32;
            for x in x0..x1.min(width as usize) {
                if pixels[y * stride + x * 4 + 3] as i32 - bg >= 4 {
                    return dy as i32;
                }
            }
        }
        -1
    }

    #[test]
    fn popup_body_first_line_ascenders_paint_fully_at_both_scales() {
        let body = "Relayed light rows: tall clues lie along the top.";
        for (body_size, max_top) in [(12.0, 2.5), (13.0, 3.0)] {
            let mut style = style();
            style.body_font_size = body_size;
            let entries = vec![with_body(entry(1, "Relayed summary"), body, false)];
            let mut state = PopupSurfaceState::new();
            state.reconcile(&entries, &style, 1_000);
            let frame = state.frame(&entries, &style, 1_500, 800.0);
            let layout = &frame.cards[0].layout;
            let body_height = measure_wrapped_height(
                body,
                style.body_font_size,
                TextStyleWeight::Normal,
                layout.body.width,
            );
            assert_eq!(layout.body.height, body_height);
            assert_eq!(layout.body.y - layout.card.y, POPUP_BODY_TOP);
            assert_eq!(layout.card.y, POPUP_MARGIN_TOP);
            assert_eq!(layout.card.height, body_height + 52.0);
            for scale in [1.0, 2.0] {
                let png = state
                    .render_png(&entries, &style, 1_500, scale, 800.0, 300.0)
                    .unwrap();
                let top = first_glyph_row(&png, scale, layout.body, layout.card.x + 8.0);
                assert!(top >= 0, "popup body painted no glyphs at {scale}x");
                assert!(
                    f64::from(top) <= max_top * scale,
                    "popup body first-line ascenders clipped at {scale}x: top row {top}"
                );
            }
        }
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
        assert_eq!(heights, vec![70.0, 104.0, 114.0]);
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
        assert_eq!(region.height, layer_height as i32 - POPUP_MARGIN_TOP as i32);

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

    #[allow(clippy::too_many_arguments)]
    fn live_entry(
        style: &NotificationStyle,
        app_name: &str,
        app_icon: &str,
        desktop_entry: Option<&str>,
        summary: &str,
        body: &str,
        actions: Vec<NotificationAction>,
        image: Option<&str>,
    ) -> NotificationEntry {
        let mut hints = std::collections::BTreeMap::new();
        if let Some(desktop) = desktop_entry {
            hints.insert(
                "desktop-entry".into(),
                HintValue::String(desktop.to_string()),
            );
        }
        if let Some(path) = image {
            hints.insert("image-path".into(), HintValue::String(path.to_string()));
        }
        let input = NotificationInput {
            app_name: app_name.into(),
            app_icon: app_icon.into(),
            summary: summary.into(),
            body: body.into(),
            actions,
            hints,
            expire_timeout: -1,
            ..NotificationInput::default()
        };
        let mut store = NotificationStore::new();
        store.accept(input, 1_000_000 - 120_000, style, false, false);
        store
            .popup_entries()
            .into_iter()
            .next()
            .cloned()
            .expect("accepted live entry")
    }

    #[test]
    fn live_notification_layout_matches_v1_metrics() {
        let style = style();
        let now_ms = 1_000_000;
        let image = format!("{}/testdata/fixture-image.png", env!("CARGO_MANIFEST_DIR"));
        type LiveCase<'a> = (
            &'a str,
            &'a str,
            Option<&'a str>,
            &'a str,
            &'a str,
            Vec<NotificationAction>,
            Option<&'a str>,
            (f64, f64),
        );
        let cases: [LiveCase; 5] = [
            (
                "notify-send",
                "",
                None,
                "Pi",
                "Hibernating the session to save power.",
                Vec::new(),
                None,
                (360.0, 70.0),
            ),
            (
                "notify-send",
                "",
                None,
                "A long wrapped body",
                "This notification carries a longer body that wraps across several lines in the popup card so we can check the dynamic height and the spacing below it.",
                vec![NotificationAction {
                    id: "open".into(),
                    label: "Open details".into(),
                }],
                None,
                (423.0, 165.0),
            ),
            (
                "notify-send",
                "",
                None,
                "Update available",
                "A new version is ready to install.",
                vec![
                    NotificationAction {
                        id: "default".into(),
                        label: "Open".into(),
                    },
                    NotificationAction {
                        id: "install".into(),
                        label: "Install now".into(),
                    },
                    NotificationAction {
                        id: "later".into(),
                        label: "Later".into(),
                    },
                ],
                None,
                (398.0, 114.0),
            ),
            (
                "Screenshot",
                "",
                None,
                "Captured",
                "Your screenshot was saved.",
                Vec::new(),
                Some(image.as_str()),
                (417.0, 70.0),
            ),
            (
                "Webmail",
                "",
                Some("firefox.desktop"),
                "New message",
                "A new message arrived in your inbox this morning.",
                Vec::new(),
                None,
                (360.0, 87.0),
            ),
        ];
        for (app, icon, desktop, summary, body, actions, image, (width, height)) in cases {
            let entry = live_entry(&style, app, icon, desktop, summary, body, actions, image);
            let mut state = PopupSurfaceState::new();
            state.resolve_images(std::slice::from_ref(&entry), &style);
            state.reconcile(std::slice::from_ref(&entry), &style, now_ms - 200);
            let frame = state.frame(std::slice::from_ref(&entry), &style, now_ms, 800.0);
            let layout = &frame.cards[0].layout;
            assert_eq!(layout.card.width, width, "{summary}");
            assert_eq!(layout.card.height, height, "{summary}");
            assert_eq!(layout.close.width, 22.0);
            assert_eq!(layout.close.height, 22.0);
            assert_eq!(layout.header_icon.y, layout.card.y + 8.0);
            if let Some(app_rect) = layout.app_name {
                assert_eq!(layout.summary.x, app_rect.right() + 8.0);
                assert!(app_rect.x >= layout.header_icon.right() + 8.0);
            }
            assert!(layout.summary.right() <= layout.time.x - 8.0 + 0.01);
            assert_eq!(
                f64::from(state.layer_surface_height(
                    std::slice::from_ref(&entry),
                    &style,
                    now_ms,
                    800.0
                )),
                height + style.popup_spacing + POPUP_MARGIN_TOP
            );
            if let Some(rect) = layout.body_image {
                assert_eq!((rect.width, rect.height), (81.0, 54.0));
                assert_eq!(rect.x, layout.card.x + 12.0);
            }
            if entry.actions.len() > 1 {
                assert_eq!(layout.actions[0].rect.width, 104.0);
                assert_eq!(layout.actions[1].rect.width, 56.0);
                assert_eq!(layout.actions[0].rect.x, layout.card.x + 20.0);
                assert_eq!(layout.actions[1].rect.x, layout.card.x + 128.0);
                assert_eq!(layout.actions[0].rect.height, 32.0);
            }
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
        assert_eq!(before.cards[0].layout.card.height, 70.0);
        assert_eq!(before.cards[1].layout.card.y, 86.0);
        let height_before = state.layer_surface_height(&entries, &style, 1_500, 800.0);

        let replaced = with_body(entry(2, "first"), "one\ntwo\nthree\nfour\nfive\nsix", false);
        let entries = vec![replaced, second.clone()];
        state.reconcile(&entries, &style, 2_000);
        let after = state.frame(&entries, &style, 2_500, 800.0);
        assert!(after.cards[0].layout.card.height > 70.0);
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
        assert_eq!(exiting.exiting[0].slot_rect.y, 86.0);
        assert_eq!(
            exiting.exiting[0].slot_rect.height,
            exiting_height + style.popup_spacing
        );
        let exit_height = state.layer_surface_height(&remaining, &style, 3_000, 800.0);
        assert_eq!(
            f64::from(exit_height),
            86.0 + exiting_height + style.popup_spacing
        );
        let mid = state.frame(&remaining, &style, 3_100, 800.0);
        assert!(mid.exiting[0].slot_rect.height < exiting.exiting[0].slot_rect.height);
        assert_eq!(
            state.layer_surface_height(&remaining, &style, 3_100, 800.0),
            mid.column.bottom().ceil() as u32
        );
        assert!(state.layer_surface_height(&remaining, &style, 3_100, 800.0) < exit_height);
        let later = 3_000 + style.transition_ms.max(0.0).round() as u64 + COLLAPSE_LINGER_MS;
        state.reconcile(&remaining, &style, later);
        assert!(state.exiting_ids().is_empty());
        let settled = state.frame(&remaining, &style, later, 800.0);
        assert_eq!(settled.cards.len(), 1);
        assert_eq!(settled.cards[0].layout.card.y, POPUP_MARGIN_TOP);
        assert_eq!(
            state.layer_surface_height(&remaining, &style, later, 800.0),
            86
        );
    }

    #[test]
    fn removal_reflows_remaining_cards_and_shrinks_layer_blur_and_input_regions() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let top = with_body(entry(2, "top"), "one line", false);
        let bottom = with_body(entry(1, "bottom"), "line one\nline two\nline three", false);
        let entries = vec![top.clone(), bottom.clone()];
        state.reconcile(&entries, &style, 1_000);
        let before = state.frame(&entries, &style, 1_000, 800.0);
        assert_eq!(before.cards[0].layout.card.y, POPUP_MARGIN_TOP);
        assert_eq!(before.cards[1].layout.card.y, 86.0);
        let layer_before = state.layer_surface_height(&entries, &style, 1_000, 800.0);
        assert_eq!(layer_before, 198);

        let remaining = vec![bottom.clone()];
        state.reconcile(&remaining, &style, 2_000);
        let start = state.frame(&remaining, &style, 2_000, 800.0);
        assert_eq!(start.cards[0].layout.card.y, POPUP_MARGIN_TOP);
        assert_eq!(start.cards[0].layout.card.height, 104.0);
        assert_eq!(start.exiting[0].slot_rect.y, 120.0);
        assert_eq!(
            state.layer_surface_height(&remaining, &style, 2_000, 800.0),
            198
        );

        let mid = state.frame(&remaining, &style, 2_100, 800.0);
        assert_eq!(mid.cards[0].layout.card.y, POPUP_MARGIN_TOP);
        assert_eq!(mid.exiting[0].slot_rect.y, 120.0);
        let slot_height = mid.exiting[0].slot_rect.height;
        assert!(slot_height > 0.0 && slot_height < 78.0);
        let layer_mid = state.layer_surface_height(&remaining, &style, 2_100, 800.0);
        assert_eq!(f64::from(layer_mid), 120.0 + slot_height);
        assert!(layer_mid < layer_before);
        let region = mid.input_region.unwrap();
        assert_eq!(region.height, layer_mid as i32 - POPUP_MARGIN_TOP as i32);
        assert_eq!(region.y + region.height, layer_mid as i32);

        let blur = popup_blur_region(&mid, style.radius);
        let active = mid.cards[0].layout.card;
        let cx = (active.x + active.width / 2.0) as i32;
        assert!(blur.contains(cx, (active.y + active.height / 2.0) as i32));
        let exiting = &mid.exiting[0];
        let visible_bottom =
            (exiting.layout.card.y + exiting.visual.translate_y + exiting.layout.card.height)
                .min(exiting.slot_rect.bottom());
        assert!(visible_bottom < exiting.slot_rect.bottom());
        let vacated_y = (visible_bottom + 1.0).floor() as i32;
        assert!(
            !blur.contains(cx, vacated_y),
            "blur kept vacated exit space at row {vacated_y}"
        );
        assert!(blur.contains(cx, (exiting.slot_rect.y + 2.0) as i32));

        state.reconcile(&remaining, &style, 2_200);
        let settled = state.frame(&remaining, &style, 2_200, 800.0);
        assert!(settled.exiting[0].slot_rect.height < 0.5);
        assert_eq!(
            state.layer_surface_height(&remaining, &style, 2_200, 800.0),
            120
        );
        let blur = popup_blur_region(&settled, style.radius);
        assert!(!blur.contains(cx, 150));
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
        assert_eq!(start.cards[1].layout.card.y, 86.0);
        let layer_height = state.layer_surface_height(&entries, &style, 1_000, 800.0);
        let mid = state.frame(&entries, &style, 1_100, 800.0);
        assert!(mid.cards[0].visual.opacity > 0.0);
        assert!(mid.cards[0].visual.opacity < 1.0);
        assert_eq!(mid.cards[1].layout.card.y, 86.0);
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
        noti.actions = (0..8)
            .map(|index| tinshell_services::NotificationAction {
                id: format!("action-{index}"),
                label: format!("Action {index}"),
            })
            .collect();
        let entries = vec![noti];
        state.reconcile(&entries, &style, 1_000);
        let frame = state.frame(&entries, &style, 1_500, 1440.0);
        let layout = &frame.cards[0].layout;
        assert_eq!(layout.card.width, 624.0);
        assert_eq!(layout.actions.len(), 8);
        let row_top = layout.actions[0].rect.y;
        assert_eq!(
            layout
                .actions
                .iter()
                .filter(|action| action.rect.y == row_top)
                .count(),
            7
        );
        assert_eq!(layout.actions[7].rect.y, row_top + 36.0);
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
                1440.0,
                action.x + 2.0,
                action.y + 2.0
            ),
            Some(PopupHover {
                card_id: 1,
                target: PopupTarget::Action(7)
            })
        );
    }

    #[test]
    fn live_close_button_is_a_22px_circle_with_inherited_button_font() {
        let style = style();
        let mut noti = with_body(entry(1, "one"), "one line", true);
        noti.actions[0].label = "Dismiss".into();
        let entries = vec![noti];
        let mut state = PopupSurfaceState::new();
        state.reconcile(&entries, &style, 1_000);
        let frame = state.frame(&entries, &style, 1_500, 800.0);
        let layout = &frame.cards[0].layout;
        assert_eq!(crate::parity::DEFAULT_FONT_SIZE, 13653.0 / 1024.0);
        assert_eq!((layout.close.width, layout.close.height), (22.0, 22.0));
        assert_eq!(
            (layout.actions[0].rect.width, layout.actions[0].rect.height),
            (72.0, 32.0)
        );
        let layer_height = f64::from(state.layer_surface_height(&entries, &style, 1_500, 800.0));
        let png = state
            .render_png(&entries, &style, 1_500, 2.0, 800.0, layer_height)
            .unwrap();
        let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(png)).unwrap();
        let stride = surface.stride() as usize;
        let x0 = (layout.close.x * 2.0).round() as usize;
        let y0 = ((layout.close.y) * 2.0).round() as usize;
        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut corner_alpha = 0u8;
        surface
            .with_data(|data| {
                corner_alpha = data[(y0 + 3) * stride + (x0 + 3) * 4 + 3];
                for y in y0..y0 + 44 {
                    for x in x0..x0 + 44 {
                        let alpha = data[y * stride + x * 4 + 3];
                        if (134..=160).contains(&alpha) {
                            min_x = min_x.min(x);
                            min_y = min_y.min(y);
                            max_x = max_x.max(x);
                            max_y = max_y.max(y);
                        }
                    }
                }
            })
            .unwrap();
        let width = max_x - min_x + 1;
        let height = max_y - min_y + 1;
        assert!(width >= 36 && height >= 36, "close fill {width}x{height}");
        assert!(
            width.abs_diff(height) <= 2,
            "close fill {width}x{height} is not circular"
        );
        assert!(
            corner_alpha <= 132,
            "close square corner must stay card fill, alpha {corner_alpha}"
        );
    }

    #[test]
    fn blur_region_follows_rounded_cards_without_corners_or_gaps() {
        let style = style();
        let mut state = PopupSurfaceState::new();
        let entries = vec![entry(2, "top"), entry(1, "bottom")];
        state.reconcile(&entries, &style, 1_000);
        let frame = state.frame(&entries, &style, 1_500, 800.0);
        let region = popup_blur_region(&frame, style.radius);
        assert!(!region.is_empty());
        let first = frame.cards[0].layout.card;
        let second = frame.cards[1].layout.card;
        let gap_y = ((first.bottom() + second.y) / 2.0).floor() as i32;
        let cx = (first.x + first.width / 2.0) as i32;
        assert!(!region.contains(cx, gap_y), "gap must stay outside blur");
        for card in [first, second] {
            let left = card.x.ceil() as i32;
            let top = card.y.round() as i32;
            let center = (card.x + card.width / 2.0) as i32;
            let bottom = card.bottom().round() as i32;
            assert!(region.contains(center, top + 2));
            assert!(region.contains(center, bottom - 3));
            assert!(
                !region.contains(left + 2, top + 2),
                "rounded corner must stay outside blur"
            );
        }
        for rect in region.rects() {
            assert!(rect.x >= first.x.ceil() as i32);
            assert!(f64::from(rect.x + rect.width) <= first.x + first.width + 1.0);
            assert!(rect.height > 0 && rect.width > 0);
        }
        let mut empty = PopupSurfaceState::new();
        empty.reconcile(&[], &style, 2_000);
        let empty_frame = empty.frame(&[], &style, 2_000, 800.0);
        assert!(popup_blur_region(&empty_frame, style.radius).is_empty());
        let plain = Rect2::new(10.0, 20.0, 100.0, 40.0);
        let mut square = tinshell_window::InputRegion::new();
        add_rounded_rect_region(&mut square, plain, 0.0);
        assert_eq!(square.rects().len(), 1);
        assert_eq!(square.rects()[0], RectI::new(10, 20, 100, 40));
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
            108
        );
    }
}
