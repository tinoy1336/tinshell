//! Popup overlay stack, exit transitions, input region and rendering.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tinshell_ui::{HeadlessSurface, RenderTarget, UiError};

use crate::card::{CardImageOptions, CardLayout, CardVariant, CardVisualState, layout_card};
use crate::notifd::NotificationEntry;
use crate::paint::Rect2;
use crate::style::NotificationStyle;

macro_rules! paint_exit_card {
    ($cr:expr, $layout:expr, $entry:expr, $style:expr, $now_sec:expr, $state:expr, $slot:expr) => {{
        let cr = $cr;
        let _ = cr.save();
        cr.rectangle($slot.x, $slot.y, $slot.width, $slot.height);
        cr.clip();
        $crate::card::paint_card!(cr, $layout, $entry, $style, $now_sec, $state);
        let _ = cr.restore();
    }};
}

/// Top margin of the popup column.
pub const POPUP_MARGIN_TOP: f64 = 8.0;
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

    pub(crate) fn active_cards(&self) -> Vec<(u32, u64)> {
        self.cards
            .iter()
            .map(|card| (card.id, card.created_ms))
            .collect()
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
        self.image_sizes.retain(|id, _| ids.contains(id));
        self.image_sources.retain(|id, _| ids.contains(id));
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

    fn image_options(&self, entry: &NotificationEntry) -> CardImageOptions {
        CardImageOptions {
            popup_image_size: entry
                .image
                .as_ref()
                .and_then(|_| self.image_sizes.get(&entry.id).copied()),
            sender_image_present: false,
        }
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
                let layout = layout_card(
                    &entry,
                    true,
                    CardVariant::Popup,
                    style,
                    now_ms.div_euclid(1000) as i64,
                    style.popup_width,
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
        let mut height = 0.0;
        for card in &self.cards {
            if let Some(entry) = entries.iter().find(|entry| entry.id == card.id) {
                let layout = layout_card(
                    entry,
                    true,
                    CardVariant::Popup,
                    style,
                    now_sec,
                    style.popup_width,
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
        self.column = Rect2::new(0.0, POPUP_MARGIN_TOP, style.popup_width, height.max(0.0));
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
        let width = style.popup_width;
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
            let layout = layout_card(
                entry,
                true,
                CardVariant::Popup,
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
            let layout = layout_card(
                &card.entry,
                true,
                CardVariant::Popup,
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
        let frame = self.frame(entries, style, now_ms, surface_width);
        let target = RenderTarget::new(surface_width.max(1.0), surface_height.max(1.0), scale);
        let now_sec = now_ms.div_euclid(1000) as i64;
        HeadlessSurface::render(target, |canvas| {
            crate::v1_render::paint_popups_with(
                canvas,
                self,
                entries,
                style,
                now_ms,
                surface_width,
            );
            let cr = canvas.context();
            for exiting in &frame.exiting {
                paint_exit_card!(
                    cr,
                    &exiting.layout,
                    &exiting.entry,
                    style,
                    now_sec,
                    &exiting.visual,
                    exiting.slot_rect
                );
            }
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
        let frame = self.frame(entries, style, now_ms, surface_width);
        let target = RenderTarget::new(surface_width.max(1.0), surface_height.max(1.0), scale);
        let now_sec = now_ms.div_euclid(1000) as i64;
        HeadlessSurface::render_png(target, |canvas| {
            crate::v1_render::paint_popups_with(
                canvas,
                self,
                entries,
                style,
                now_ms,
                surface_width,
            );
            let cr = canvas.context();
            for exiting in &frame.exiting {
                paint_exit_card!(
                    cr,
                    &exiting.layout,
                    &exiting.entry,
                    style,
                    now_sec,
                    &exiting.visual,
                    exiting.slot_rect
                );
            }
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
        assert_eq!(frame.cards[0].layout.card.y, 8.0);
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
}
