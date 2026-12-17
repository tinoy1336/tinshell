//! Notification centre grouping, geometry, keyboard handling and rendering.

use tinshell_ui::{HeadlessSurface, Key, Modifiers, RenderTarget, ScrollState, UiError};

use crate::card::{
    CardImageOptions, CardVariant, CardVisualState, GROUP_HEADER_HEIGHT, layout_card, paint_card,
};
use crate::notifd::NotificationEntry;
use crate::paint::{PaintAlign, Rect2};
use crate::style::{CONTROL_GLOW_ALPHA, NotificationStyle};

/// Centre horizontal/vertical padding from CSS.
pub const CENTRE_PAD: f64 = 8.0;
pub const WIDGET_MARGIN_X: f64 = 8.0;
pub const WIDGET_MARGIN_Y: f64 = 4.0;
pub const WIDGET_PAD: f64 = 8.0;
pub const LIST_MARGIN_X: f64 = 8.0;
pub const LIST_BOTTOM_PAD: f64 = 16.0;
pub const CONTROL_BOX: f64 = 28.0;
pub const CONTROL_FONT_SIZE: f64 = 16.0;
pub const CENTRE_TITLE_LABEL: &str = "Notifications";
pub const CENTRE_EMPTY_LABEL: &str = "No Notifications";

/// Glyph codepoints for the centre controls.
pub const GLYPH_DND_ON: &str = "\u{f009b}";
pub const GLYPH_DND_OFF: &str = "\u{f009c}";
pub const GLYPH_CLEAR_ALL: &str = "\u{f039f}";

/// One history group in the centre.
#[derive(Debug, Clone, PartialEq)]
pub struct CentreGroup {
    pub key: String,
    pub name: String,
    pub items: Vec<NotificationEntry>,
}

/// Compute groups for the centre history.
pub fn compute_groups(history: &[NotificationEntry], grouped: bool) -> Vec<CentreGroup> {
    let name_of = |entry: &NotificationEntry| entry.app_label().to_string();
    if !grouped {
        let mut groups: Vec<CentreGroup> = history
            .iter()
            .map(|entry| CentreGroup {
                key: format!("n:{}", entry.id),
                name: name_of(entry),
                items: vec![entry.clone()],
            })
            .collect();
        groups.sort_by(|a, b| {
            let at = a.items.first().map(|e| e.time).unwrap_or(0);
            let bt = b.items.first().map(|e| e.time).unwrap_or(0);
            bt.cmp(&at)
        });
        return groups;
    }
    let mut groups: Vec<CentreGroup> = Vec::new();
    for entry in history {
        let name = name_of(entry);
        let key = name.to_lowercase();
        if let Some(group) = groups.iter_mut().find(|group| group.key == key) {
            group.items.push(entry.clone());
        } else {
            groups.push(CentreGroup {
                key,
                name,
                items: vec![entry.clone()],
            });
        }
    }
    groups.sort_by(|a, b| {
        let at = a.items.first().map(|e| e.time).unwrap_or(0);
        let bt = b.items.first().map(|e| e.time).unwrap_or(0);
        bt.cmp(&at)
    });
    groups
}

/// Interactive regions in the centre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CentreHit {
    DndToggle,
    ClearAll,
    ClearInhibitors,
    GroupHeader(String),
    GroupClear(String),
    Row(u32),
    Action { id: u32, index: usize },
    Close(u32),
    Card { id: u32 },
}

/// Action produced by a centre click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CentreAction {
    ToggleDnd,
    ClearAll,
    ClearInhibitors,
    ToggleGroup(String),
    ClearGroup(String),
    InvokeDefault(u32),
    Forget(u32),
    Action { id: u32, index: usize },
    None,
}

/// Action produced by a centre key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CentreKeyAction {
    Hide,
    None,
    InvokeDefault(u32),
    Forget(u32),
    CloseAll,
    ToggleDnd,
    Action { id: u32, action_id: String },
}

#[derive(Debug, Clone, PartialEq)]
struct HitRegion {
    rect: Rect2,
    hit: CentreHit,
}

#[derive(Debug, Clone, PartialEq)]
struct GroupLayout {
    key: String,
    header: Rect2,
    card_entries: Vec<(u32, f64, f64)>,
    expanded: bool,
}

/// Centre panel state and geometry.
#[derive(Debug, Clone)]
pub struct CentreState {
    pub visible: bool,
    pub grouping_on: bool,
    pub expanded_key: Option<String>,
    pub selected_id: Option<u32>,
    pub scroll: ScrollState,
    pub groups: Vec<CentreGroup>,
    pub applied_height: f64,
    pub scroller_cap: f64,
    pub list_natural: f64,
    pub list_top: f64,
    pub viewport: Rect2,
    pub panel: Rect2,
    pub inhibitors_height: f64,
    pub title_rect: Rect2,
    pub inhibitors_rect: Option<Rect2>,
    pub hovered_hit: Option<CentreHit>,
    pub inhibitors_count: usize,
    pub dnd: bool,
    pub list_alloc: f64,
    fixed_hits: Vec<HitRegion>,
    content_hits: Vec<HitRegion>,
    group_layouts: Vec<GroupLayout>,
    last_group_sizes: Vec<(String, usize)>,
}

macro_rules! paint_control_glyph {
    ($cr:expr, $rect:expr, $glyph:expr, $style:expr, $hovered:expr, $rest:expr) => {{
        let cr = $cr;
        let rect = $rect;
        let style = $style;
        let hovered = $hovered;
        let cx = rect.x + rect.width / 2.0;
        let cy = rect.y + rect.height / 2.0;
        if hovered {
            paint_halo!(
                cr,
                cx,
                cy,
                rect.width / 2.0,
                style.accent,
                CONTROL_GLOW_ALPHA
            );
        }
        let colour = if hovered { style.ink } else { $rest };
        paint_text!(
            cr,
            rect,
            $glyph,
            crate::centre::CONTROL_FONT_SIZE,
            colour,
            PaintAlign::Centre
        );
    }};
}

macro_rules! paint_centre_panel {
    ($cr:expr, $centre:expr, $style:expr, $now_sec:expr) => {{
        let cr = $cr;
        let centre = $centre;
        let style = $style;
        let now_sec = $now_sec;
        paint_rounded!(cr, centre.panel, style.radius, style.card_fill(false));

        if let Some(rect) = centre.inhibitors_rect {
            let inner_y = rect.y + crate::centre::WIDGET_MARGIN_Y + crate::centre::WIDGET_PAD;
            let label_rect = crate::paint::Rect2::new(
                rect.x + crate::centre::WIDGET_PAD + 8.0,
                inner_y,
                rect.width - crate::centre::WIDGET_PAD * 2.0 - crate::centre::CONTROL_BOX - 8.0,
                crate::centre::CONTROL_BOX,
            );
            paint_text!(
                cr,
                label_rect,
                &format!("Inhibitors {}", centre.inhibitors_count),
                14.0,
                style.ink,
                PaintAlign::Left
            );
            let clear = crate::paint::Rect2::new(
                rect.right() - crate::centre::WIDGET_PAD - crate::centre::CONTROL_BOX,
                inner_y,
                crate::centre::CONTROL_BOX,
                crate::centre::CONTROL_BOX,
            );
            paint_control_glyph!(
                cr,
                clear,
                crate::centre::GLYPH_CLEAR_ALL,
                style,
                centre.hovered_hit == Some(crate::centre::CentreHit::ClearInhibitors),
                style.muted
            );
        }

        let inner_y =
            centre.title_rect.y + crate::centre::WIDGET_MARGIN_Y + crate::centre::WIDGET_PAD;
        let label_rect = crate::paint::Rect2::new(
            centre.title_rect.x + crate::centre::WIDGET_PAD + 8.0,
            inner_y,
            centre.title_rect.width
                - crate::centre::WIDGET_PAD * 2.0
                - crate::centre::CONTROL_BOX * 2.0
                - 8.0,
            crate::centre::CONTROL_BOX,
        );
        paint_text!(
            cr,
            label_rect,
            crate::centre::CENTRE_TITLE_LABEL,
            14.0,
            style.ink,
            PaintAlign::Left
        );
        let clear_all = crate::paint::Rect2::new(
            centre.title_rect.right() - crate::centre::WIDGET_PAD - crate::centre::CONTROL_BOX,
            inner_y,
            crate::centre::CONTROL_BOX,
            crate::centre::CONTROL_BOX,
        );
        let dnd_rect = crate::paint::Rect2::new(
            clear_all.x - crate::centre::CONTROL_BOX,
            inner_y,
            crate::centre::CONTROL_BOX,
            crate::centre::CONTROL_BOX,
        );
        let dnd_colour = if centre.dnd {
            style.accent
        } else {
            style.muted
        };
        paint_control_glyph!(
            cr,
            dnd_rect,
            if centre.dnd {
                crate::centre::GLYPH_DND_ON
            } else {
                crate::centre::GLYPH_DND_OFF
            },
            style,
            centre.hovered_hit == Some(crate::centre::CentreHit::DndToggle),
            dnd_colour
        );
        paint_control_glyph!(
            cr,
            clear_all,
            crate::centre::GLYPH_CLEAR_ALL,
            style,
            centre.hovered_hit == Some(crate::centre::CentreHit::ClearAll),
            style.muted
        );

        let _ = cr.save();
        cr.rectangle(
            centre.viewport.x,
            centre.viewport.y,
            centre.viewport.width,
            centre.viewport.height,
        );
        cr.clip();
        if centre.groups.is_empty() {
            paint_text!(
                cr,
                centre.viewport,
                crate::centre::CENTRE_EMPTY_LABEL,
                style.body_font_size,
                style.muted.with_alpha(0.5),
                PaintAlign::Centre
            );
        } else {
            let offset = centre.scroll.offset;
            let card_width = centre.viewport.width;
            for group in &centre.groups {
                let Some(layout) = centre
                    .group_layouts
                    .iter()
                    .find(|layout| layout.key == group.key)
                else {
                    continue;
                };
                if group.items.len() == 1 {
                    let entry = &group.items[0];
                    if let Some((_, top, height)) = layout.card_entries.first() {
                        let y = centre.list_top + top - offset;
                        if y + height >= centre.viewport.y && y <= centre.viewport.bottom() {
                            let card = layout_card(
                                entry,
                                entry.live,
                                CardVariant::Centre,
                                style,
                                now_sec,
                                card_width,
                                centre.viewport.x,
                                y,
                                CardImageOptions {
                                    popup_image_size: None,
                                    sender_image_present: entry.image.is_some(),
                                },
                            );
                            let visual = centre.card_visual(entry.id);
                            paint_card!(cr, &card, entry, style, now_sec, &visual);
                        }
                    }
                    continue;
                }
                let header_y = layout.header.y - offset;
                let header_rect = crate::paint::Rect2::new(
                    centre.viewport.x,
                    header_y,
                    card_width,
                    crate::card::GROUP_HEADER_HEIGHT,
                );
                let hovered_header = centre.hovered_hit
                    == Some(crate::centre::CentreHit::GroupHeader(group.key.clone()));
                if hovered_header {
                    paint_rounded!(cr, header_rect, 12.0, style.hover_bg);
                }
                let icon = crate::paint::Rect2::new(
                    header_rect.x + 12.0,
                    header_rect.y + (crate::card::GROUP_HEADER_HEIGHT - 28.0) / 2.0,
                    28.0,
                    28.0,
                );
                paint_circle!(cr, icon.x + 14.0, icon.y + 14.0, 14.0, style.action_bg);
                let initial = group.name.chars().next().unwrap_or('?').to_string();
                paint_text!(cr, icon, initial, 12.0, style.muted, PaintAlign::Centre);
                let clear = crate::paint::Rect2::new(
                    header_rect.right() - 12.0 - crate::centre::CONTROL_BOX,
                    header_rect.y
                        + (crate::card::GROUP_HEADER_HEIGHT - crate::centre::CONTROL_BOX) / 2.0,
                    crate::centre::CONTROL_BOX,
                    crate::centre::CONTROL_BOX,
                );
                let chevron = crate::paint::Rect2::new(
                    clear.x - 16.0,
                    header_rect.y,
                    16.0,
                    crate::card::GROUP_HEADER_HEIGHT,
                );
                let count = crate::paint::Rect2::new(
                    chevron.x - 40.0,
                    header_rect.y,
                    36.0,
                    crate::card::GROUP_HEADER_HEIGHT,
                );
                let label = crate::paint::Rect2::new(
                    icon.right() + 8.0,
                    header_rect.y,
                    (count.x - icon.right() - 16.0).max(1.0),
                    crate::card::GROUP_HEADER_HEIGHT,
                );
                paint_text!(cr, label, &group.name, 12.0, style.ink, PaintAlign::Left);
                paint_text!(
                    cr,
                    count,
                    &group.items.len().to_string(),
                    12.0,
                    style.muted,
                    PaintAlign::Right
                );
                paint_text!(
                    cr,
                    chevron,
                    if layout.expanded { "▾" } else { "▸" },
                    12.0,
                    style.muted,
                    PaintAlign::Centre
                );
                paint_control_glyph!(
                    cr,
                    clear,
                    crate::centre::GLYPH_CLEAR_ALL,
                    style,
                    centre.hovered_hit
                        == Some(crate::centre::CentreHit::GroupClear(group.key.clone())),
                    style.muted
                );
                if layout.expanded {
                    for entry in &group.items {
                        let Some((_, top, height)) = layout
                            .card_entries
                            .iter()
                            .find(|(id, _, _)| *id == entry.id)
                        else {
                            continue;
                        };
                        let y = centre.list_top + top - offset;
                        if y + height < centre.viewport.y || y > centre.viewport.bottom() {
                            continue;
                        }
                        let card = layout_card(
                            entry,
                            entry.live,
                            CardVariant::Centre,
                            style,
                            now_sec,
                            card_width,
                            centre.viewport.x,
                            y,
                            CardImageOptions {
                                popup_image_size: None,
                                sender_image_present: entry.image.is_some(),
                            },
                        );
                        let visual = centre.card_visual(entry.id);
                        paint_card!(cr, &card, entry, style, now_sec, &visual);
                    }
                }
            }
        }
        let _ = cr.restore();
        // Thin scrollbar thumb when the list overflows.
        if centre.scroll.content > centre.scroll.viewport && centre.scroll.viewport > 0.0 {
            let ratio = (centre.scroll.viewport / centre.scroll.content).clamp(0.0, 1.0);
            let height = (centre.scroll.viewport * ratio)
                .max(12.0)
                .min(centre.scroll.viewport);
            let travel = (centre.scroll.viewport - height).max(0.0);
            let max_offset = centre.scroll.max_offset();
            let y = if max_offset > 0.0 {
                centre.viewport.y + travel * (centre.scroll.offset / max_offset).clamp(0.0, 1.0)
            } else {
                centre.viewport.y
            };
            paint_rounded!(
                cr,
                crate::paint::Rect2::new(centre.viewport.right() - 2.0, y, 2.0, height),
                1.0,
                style.ink_faint()
            );
        }
    }};
}

impl CentreState {
    pub fn new(grouping_on: bool) -> Self {
        Self {
            visible: false,
            grouping_on,
            expanded_key: None,
            selected_id: None,
            scroll: ScrollState::default(),
            groups: Vec::new(),
            applied_height: 0.0,
            scroller_cap: 0.0,
            list_natural: 0.0,
            list_top: 0.0,
            viewport: Rect2::default(),
            panel: Rect2::default(),
            inhibitors_height: 0.0,
            title_rect: Rect2::default(),
            inhibitors_rect: None,
            hovered_hit: None,
            inhibitors_count: 0,
            dnd: false,
            list_alloc: 0.0,
            fixed_hits: Vec::new(),
            content_hits: Vec::new(),
            group_layouts: Vec::new(),
            last_group_sizes: Vec::new(),
        }
    }

    pub fn set_grouping(&mut self, grouping_on: bool) {
        if self.grouping_on != grouping_on {
            self.grouping_on = grouping_on;
            self.expanded_key = None;
            self.last_group_sizes.clear();
        }
    }

    /// Recompute groups, panel height, scroll bounds and hit regions.
    pub fn sync(
        &mut self,
        history: &[NotificationEntry],
        style: &NotificationStyle,
        now_sec: i64,
        inhibitors_count: usize,
        dnd: bool,
    ) {
        self.inhibitors_count = inhibitors_count;
        self.dnd = dnd;
        let next_groups = compute_groups(history, self.grouping_on);
        for group in &next_groups {
            if group.items.len() <= 1 {
                continue;
            }
            let old_len = self
                .last_group_sizes
                .iter()
                .find(|(key, _)| key == &group.key)
                .map(|(_, len)| *len);
            if old_len.is_none_or(|len| group.items.len() > len) {
                self.expanded_key = Some(group.key.clone());
                break;
            }
        }
        self.last_group_sizes = next_groups
            .iter()
            .map(|group| (group.key.clone(), group.items.len()))
            .collect();
        self.groups = next_groups;

        if let Some(selected) = self.selected_id
            && !history.iter().any(|entry| entry.id == selected)
        {
            self.selected_id = None;
        }

        let width = style.centre_width.round();
        let min_height = style.centre_min_height.round();
        let max_height = style.centre_max_height.round();
        let content_width = (width - CENTRE_PAD * 2.0).max(1.0);
        let list_width = (content_width - LIST_MARGIN_X * 2.0).max(1.0);
        let card_width = list_width;

        let mut y = CENTRE_PAD;
        self.inhibitors_height = if inhibitors_count > 0 {
            let height = WIDGET_MARGIN_Y * 2.0 + WIDGET_PAD * 2.0 + CONTROL_BOX;
            let rect = Rect2::new(
                CENTRE_PAD + WIDGET_MARGIN_X,
                y,
                (width - CENTRE_PAD * 2.0 - WIDGET_MARGIN_X * 2.0).max(1.0),
                height,
            );
            self.inhibitors_rect = Some(rect);
            y += height;
            height
        } else {
            self.inhibitors_rect = None;
            0.0
        };
        let title_height = WIDGET_MARGIN_Y * 2.0 + WIDGET_PAD * 2.0 + CONTROL_BOX;
        self.title_rect = Rect2::new(
            CENTRE_PAD + WIDGET_MARGIN_X,
            y,
            (width - CENTRE_PAD * 2.0 - WIDGET_MARGIN_X * 2.0).max(1.0),
            title_height,
        );
        y += title_height;
        let list_top_content = y;

        let mut content_y = 0.0;
        let mut group_layouts = Vec::new();
        let mut content_hits = Vec::new();
        for group in &self.groups {
            if group.items.len() == 1 {
                let entry = &group.items[0];
                let layout = layout_card(
                    entry,
                    entry.live,
                    CardVariant::Centre,
                    style,
                    now_sec,
                    card_width,
                    CENTRE_PAD + LIST_MARGIN_X,
                    list_top_content + content_y,
                    CardImageOptions {
                        popup_image_size: None,
                        sender_image_present: entry.image.is_some(),
                    },
                );
                let card_h = layout.card.height;
                push_card_hits(&layout, card_h, &mut content_hits);
                group_layouts.push(GroupLayout {
                    key: group.key.clone(),
                    header: layout.card,
                    card_entries: vec![(entry.id, content_y, card_h)],
                    expanded: true,
                });
                content_y += card_h + 8.0;
            } else {
                let expanded = self.expanded_key.as_deref() == Some(group.key.as_str());
                let header = Rect2::new(
                    CENTRE_PAD + LIST_MARGIN_X,
                    list_top_content + content_y,
                    card_width,
                    GROUP_HEADER_HEIGHT,
                );
                content_hits.push(HitRegion {
                    rect: header,
                    hit: CentreHit::GroupHeader(group.key.clone()),
                });
                content_hits.push(HitRegion {
                    rect: Rect2::new(
                        header.right() - 12.0 - CONTROL_BOX,
                        header.y,
                        12.0 + CONTROL_BOX,
                        header.height,
                    ),
                    hit: CentreHit::GroupClear(group.key.clone()),
                });
                let mut card_entries = Vec::new();
                let mut used = GROUP_HEADER_HEIGHT;
                if expanded {
                    for entry in &group.items {
                        let layout = layout_card(
                            entry,
                            entry.live,
                            CardVariant::Centre,
                            style,
                            now_sec,
                            card_width,
                            CENTRE_PAD + LIST_MARGIN_X,
                            list_top_content + content_y + used,
                            CardImageOptions {
                                popup_image_size: None,
                                sender_image_present: entry.image.is_some(),
                            },
                        );
                        let card_h = layout.card.height;
                        push_card_hits(&layout, card_h, &mut content_hits);
                        card_entries.push((entry.id, content_y + used, card_h));
                        used += card_h + 4.0;
                    }
                    used += 4.0;
                }
                group_layouts.push(GroupLayout {
                    key: group.key.clone(),
                    header,
                    card_entries,
                    expanded,
                });
                content_y += used + 8.0;
            }
        }
        let empty_height = 65.0;
        self.list_natural = if self.groups.is_empty() {
            empty_height + 8.0
        } else {
            content_y + 8.0
        };
        self.scroller_cap = (max_height - LIST_BOTTOM_PAD).max(120.0);
        self.list_top = list_top_content;
        let scroller_height = self.list_natural.min(self.scroller_cap);
        let natural_height =
            CENTRE_PAD * 2.0 + self.inhibitors_height + title_height + scroller_height;
        let upper = min_height.max(max_height);
        self.applied_height = natural_height
            .clamp(min_height.min(upper), max_height)
            .round();
        self.panel = Rect2::new(0.0, 0.0, width, self.applied_height);
        let viewport_height =
            (self.applied_height - CENTRE_PAD * 2.0 - self.inhibitors_height - title_height)
                .max(0.0);
        self.viewport = Rect2::new(
            CENTRE_PAD + LIST_MARGIN_X,
            list_top_content,
            card_width,
            viewport_height,
        );
        self.scroll.resize(self.list_natural, viewport_height);
        self.list_alloc = viewport_height;
        self.group_layouts = group_layouts;
        self.content_hits = content_hits;
        self.fixed_hits.clear();
        if let Some(rect) = self.inhibitors_rect {
            let inner_y = rect.y + WIDGET_MARGIN_Y + WIDGET_PAD;
            let clear = Rect2::new(
                rect.right() - WIDGET_PAD - CONTROL_BOX,
                inner_y,
                CONTROL_BOX,
                CONTROL_BOX,
            );
            self.fixed_hits.push(HitRegion {
                rect: clear,
                hit: CentreHit::ClearInhibitors,
            });
        }
        let inner_y = self.title_rect.y + WIDGET_MARGIN_Y + WIDGET_PAD;
        let clear_all = Rect2::new(
            self.title_rect.right() - WIDGET_PAD - CONTROL_BOX,
            inner_y,
            CONTROL_BOX,
            CONTROL_BOX,
        );
        let dnd = Rect2::new(clear_all.x - CONTROL_BOX, inner_y, CONTROL_BOX, CONTROL_BOX);
        self.fixed_hits.push(HitRegion {
            rect: clear_all,
            hit: CentreHit::ClearAll,
        });
        self.fixed_hits.push(HitRegion {
            rect: dnd,
            hit: CentreHit::DndToggle,
        });
    }

    /// Topmost hit at frame coordinates.
    pub fn hit_test(&self, x: f64, y: f64) -> Option<CentreHit> {
        for region in self.fixed_hits.iter().rev() {
            if region.rect.contains(x, y) {
                return Some(region.hit.clone());
            }
        }
        if self.viewport.contains(x, y) {
            let content_y = y + self.scroll.offset;
            for region in self.content_hits.iter().rev() {
                if region.rect.contains(x, content_y) {
                    return Some(region.hit.clone());
                }
            }
        }
        None
    }

    pub fn click(&mut self, x: f64, y: f64) -> CentreAction {
        match self.hit_test(x, y) {
            Some(CentreHit::DndToggle) => CentreAction::ToggleDnd,
            Some(CentreHit::ClearAll) => CentreAction::ClearAll,
            Some(CentreHit::ClearInhibitors) => CentreAction::ClearInhibitors,
            Some(CentreHit::GroupHeader(key)) => CentreAction::ToggleGroup(key),
            Some(CentreHit::GroupClear(key)) => CentreAction::ClearGroup(key),
            Some(CentreHit::Action { id, index }) => CentreAction::Action { id, index },
            Some(CentreHit::Close(id)) => CentreAction::Forget(id),
            Some(CentreHit::Card { id }) | Some(CentreHit::Row(id)) => {
                CentreAction::InvokeDefault(id)
            }
            None => CentreAction::None,
        }
    }

    /// Update the hovered hit for one pointer position.
    pub fn hover_at(&mut self, x: f64, y: f64) {
        self.hovered_hit = self.hit_test(x, y);
    }

    pub fn toggle_group(&mut self, key: &str) {
        if self.expanded_key.as_deref() == Some(key) {
            self.expanded_key = None;
        } else {
            self.expanded_key = Some(key.to_string());
        }
    }

    /// Entries the list currently renders in order.
    pub fn visible_ids(&self) -> Vec<u32> {
        let mut ids = Vec::new();
        for group in &self.groups {
            if group.items.len() == 1 || self.expanded_key.as_deref() == Some(group.key.as_str()) {
                for entry in &group.items {
                    ids.push(entry.id);
                }
            }
        }
        ids
    }

    pub fn move_selection(&mut self, delta: i32) {
        let visible = self.visible_ids();
        if visible.is_empty() {
            return;
        }
        let current = self
            .selected_id
            .and_then(|id| visible.iter().position(|candidate| *candidate == id));
        let mut next = match current {
            Some(index) => index as i32 + delta,
            None => {
                if delta > 0 {
                    0
                } else {
                    visible.len() as i32 - 1
                }
            }
        };
        let len = visible.len() as i32;
        next = ((next % len) + len) % len;
        let id = visible[next as usize];
        self.selected_id = Some(id);
        self.scroll_to(id);
    }

    pub fn jump_to(&mut self, start: bool) {
        let visible = self.visible_ids();
        if visible.is_empty() {
            return;
        }
        let id = if start {
            visible[0]
        } else {
            visible[visible.len() - 1]
        };
        self.selected_id = Some(id);
        self.scroll_to(id);
    }

    fn scroll_to(&mut self, id: u32) {
        let Some((_, top, height)) = self
            .group_layouts
            .iter()
            .flat_map(|layout| layout.card_entries.iter())
            .find(|(entry_id, _, _)| *entry_id == id)
            .cloned()
        else {
            return;
        };
        let page = self.scroll.viewport;
        if page <= 0.0 {
            return;
        }
        let bottom = top + height;
        let mut value = self.scroll.offset;
        if top < value {
            value = top;
        } else if bottom > value + page {
            value += bottom - (value + page);
        }
        self.scroll.offset = value.clamp(0.0, self.scroll.max_offset());
    }

    pub fn scroll_by(&mut self, dy: f64) -> bool {
        self.scroll.scroll_by(dy)
    }

    /// Map a key press to a centre action.
    pub fn handle_key(&self, key: Key, modifiers: Modifiers) -> CentreKeyAction {
        let selected = self.selected_id;
        match key {
            Key::Escape => CentreKeyAction::Hide,
            Key::Enter => match selected {
                Some(id) => CentreKeyAction::InvokeDefault(id),
                None => CentreKeyAction::None,
            },
            Key::Delete | Key::Backspace => match selected {
                Some(id) => CentreKeyAction::Forget(id),
                None => CentreKeyAction::None,
            },
            Key::Character('c' | 'C') if modifiers.shift => CentreKeyAction::CloseAll,
            Key::Character('d' | 'D') if modifiers.shift => CentreKeyAction::ToggleDnd,
            Key::Character('1'..='9') => {
                let digit = match key {
                    Key::Character(ch) => ch.to_digit(10).unwrap_or(0),
                    _ => 0,
                };
                let index = digit.saturating_sub(1) as usize;
                let entry = selected.and_then(|id| self.history_entry(id));
                match entry.and_then(|entry| entry.actions.get(index)) {
                    Some(action) if !action.id.is_empty() => CentreKeyAction::Action {
                        id: selected.unwrap_or(0),
                        action_id: action.id.clone(),
                    },
                    _ => CentreKeyAction::None,
                }
            }
            _ => CentreKeyAction::None,
        }
    }

    /// Apply a centre key while mutating navigation and selection.
    pub fn apply_key(&mut self, key: Key, modifiers: Modifiers) -> CentreKeyAction {
        match key {
            Key::Down => {
                self.move_selection(1);
                CentreKeyAction::None
            }
            Key::Tab if !modifiers.shift => {
                self.move_selection(1);
                CentreKeyAction::None
            }
            Key::Up | Key::Tab => {
                self.move_selection(-1);
                CentreKeyAction::None
            }
            Key::Home => {
                self.jump_to(true);
                CentreKeyAction::None
            }
            Key::End => {
                self.jump_to(false);
                CentreKeyAction::None
            }
            _ => self.handle_key(key, modifiers),
        }
    }

    fn history_entry(&self, id: u32) -> Option<&NotificationEntry> {
        self.groups
            .iter()
            .flat_map(|group| group.items.iter())
            .find(|entry| entry.id == id)
    }

    /// Debug summary for `notifications debug centre`.
    pub fn debug(
        &self,
        history: &[NotificationEntry],
        style: &NotificationStyle,
        dnd: bool,
    ) -> String {
        let visible = self.visible_ids();
        let selected = self
            .selected_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "none".to_string());
        let visible_ids = if visible.is_empty() {
            "none".to_string()
        } else {
            visible
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        };
        let live = history.iter().filter(|entry| entry.live).count();
        let child_heights = self
            .group_layouts
            .iter()
            .take(4)
            .map(|layout| layout.header.height.round() as i64)
            .map(|height| height.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let scroller_height = self.list_natural.min(self.scroller_cap);
        format!(
            "centre visible={} size={:.0}x{:.0}\npanel min={} max={} applied={:.0}\nlist value={:.0} page={:.0} upper={:.0} maxContent={:.0}\nlist alloc={:.0} natural={:.0} childH={}\nselected={} visibleIds={}\nentries={} live={} visible={} groups={} grouping={} dnd={}",
            self.visible,
            self.panel.width,
            self.panel.height,
            style.centre_min_height.round(),
            style.centre_max_height.round(),
            self.applied_height,
            self.scroll.offset,
            self.scroll.viewport,
            scroller_height,
            self.scroller_cap,
            self.list_alloc,
            self.list_natural,
            child_heights,
            selected,
            visible_ids,
            history.len(),
            live,
            visible.len(),
            self.groups.len(),
            self.grouping_on,
            dnd
        )
    }

    /// Render the centre panel to an ARGB32 surface.
    pub fn render_surface(
        &self,
        _history: &[NotificationEntry],
        style: &NotificationStyle,
        now_sec: i64,
        scale: f64,
    ) -> Result<cairo::ImageSurface, UiError> {
        let width = self.panel.width.max(1.0);
        let height = self.panel.height.max(1.0);
        let target = RenderTarget::new(width, height, scale);
        HeadlessSurface::render(target, |canvas| {
            let cr = canvas.context();
            paint_centre_panel!(cr, self, style, now_sec);
        })
    }

    /// Render the centre panel to PNG bytes.
    pub fn render_png(
        &self,
        _history: &[NotificationEntry],
        style: &NotificationStyle,
        now_sec: i64,
        scale: f64,
    ) -> Result<Vec<u8>, UiError> {
        let width = self.panel.width.max(1.0);
        let height = self.panel.height.max(1.0);
        let target = RenderTarget::new(width, height, scale);
        HeadlessSurface::render_png(target, |canvas| {
            let cr = canvas.context();
            paint_centre_panel!(cr, self, style, now_sec);
        })
    }

    fn card_visual(&self, id: u32) -> CardVisualState {
        let mut visual = CardVisualState {
            selected: self.selected_id == Some(id),
            row_hovered: matches!(
                &self.hovered_hit,
                Some(CentreHit::Row(hit)) | Some(CentreHit::Card { id: hit }) if *hit == id
            ),
            ..CardVisualState::default()
        };
        if let Some(CentreHit::Close(hit)) = &self.hovered_hit
            && *hit == id
        {
            visual.close_hovered = true;
        }
        if let Some(CentreHit::Action { id: hit, index }) = &self.hovered_hit
            && *hit == id
        {
            visual.hovered_action = Some(*index);
        }
        visual
    }
}

fn push_card_hits(layout: &crate::card::CardLayout, card_height: f64, hits: &mut Vec<HitRegion>) {
    hits.push(HitRegion {
        rect: Rect2::new(layout.card.x, layout.card.y, layout.card.width, card_height),
        hit: CentreHit::Row(layout.entry_id),
    });
    hits.push(HitRegion {
        rect: Rect2::new(layout.card.x, layout.card.y, layout.card.width, card_height),
        hit: CentreHit::Card {
            id: layout.entry_id,
        },
    });
    for (index, action) in layout.actions.iter().enumerate() {
        hits.push(HitRegion {
            rect: action.rect,
            hit: CentreHit::Action {
                id: layout.entry_id,
                index,
            },
        });
    }
    hits.push(HitRegion {
        rect: layout.close,
        hit: CentreHit::Close(layout.entry_id),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use tinshell_config::ConfigStore;
    use tinshell_services::{NotificationAction, Urgency};

    fn style() -> NotificationStyle {
        NotificationStyle::from_config(&ConfigStore::new(
            "/tmp/finn-centre-test-never-written.json",
            config::schema(),
            config::defaults(),
        ))
    }

    fn entry(id: u32, app: &str, time: i64) -> NotificationEntry {
        NotificationEntry {
            id,
            app_name: app.into(),
            app_icon: String::new(),
            desktop_entry: None,
            summary: format!("summary-{id}"),
            body: format!("body-{id}"),
            urgency: Urgency::Normal,
            live: true,
            time,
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
    fn grouping_on_builds_app_groups_and_off_flattens_entries() {
        let history = vec![
            entry(3, "Chat", 3_000),
            entry(2, "Mail", 2_000),
            entry(1, "Chat", 1_000),
        ];
        let grouped = compute_groups(&history, true);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].name, "Chat");
        assert_eq!(grouped[0].items.len(), 2);
        assert_eq!(grouped[1].name, "Mail");
        let flat = compute_groups(&history, false);
        assert_eq!(flat.len(), 3);
        assert_eq!(flat[0].key, "n:3");
        assert_eq!(flat[1].key, "n:2");
        assert_eq!(flat[2].key, "n:1");
    }

    #[test]
    fn centre_geometry_respects_min_max_and_centre_width() {
        let style = style();
        let mut centre = CentreState::new(true);
        let empty: Vec<NotificationEntry> = vec![];
        centre.sync(&empty, &style, 4_000, 0, false);
        assert_eq!(centre.panel.width, 500.0);
        assert_eq!(centre.panel.height, 220.0);
        assert!(centre.groups.is_empty());
        let one = vec![entry(1, "Chat", 1_000)];
        centre.sync(&one, &style, 4_000, 0, false);
        assert!((220.0..=600.0).contains(&centre.panel.height));
        let many: Vec<NotificationEntry> = (1..=20)
            .map(|id| entry(id, "Chat", 1_000 + i64::from(id)))
            .collect();
        centre.sync(&many, &style, 4_000, 0, false);
        assert_eq!(centre.panel.height, 600.0);
        assert!(centre.list_natural > centre.viewport.height);
        assert!(centre.scroll.max_offset() > 0.0);
    }

    #[test]
    fn group_auto_expands_when_new_entries_arrive() {
        let style = style();
        let mut centre = CentreState::new(true);
        let first = vec![entry(1, "Chat", 1_000)];
        centre.sync(&first, &style, 2_000, 0, false);
        assert!(centre.expanded_key.is_none());
        let second = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 1_000)];
        centre.sync(&second, &style, 3_000, 0, false);
        assert_eq!(centre.expanded_key.as_deref(), Some("chat"));
        assert_eq!(centre.visible_ids(), vec![2, 1]);
        centre.toggle_group("chat");
        assert!(centre.expanded_key.is_none());
        assert!(centre.visible_ids().is_empty());
        centre.toggle_group("chat");
        assert_eq!(centre.visible_ids(), vec![2, 1]);
    }

    #[test]
    fn scroll_clamps_and_keyboard_navigation_wraps() {
        let style = style();
        let mut centre = CentreState::new(false);
        let history = vec![
            entry(3, "Chat", 3_000),
            entry(2, "Mail", 2_000),
            entry(1, "Chat", 1_000),
        ];
        centre.sync(&history, &style, 4_000, 0, false);
        centre.move_selection(1);
        assert_eq!(centre.selected_id, Some(3));
        centre.move_selection(1);
        assert_eq!(centre.selected_id, Some(2));
        centre.move_selection(-1);
        assert_eq!(centre.selected_id, Some(3));
        centre.move_selection(-1);
        assert_eq!(centre.selected_id, Some(1));
        centre.jump_to(false);
        assert_eq!(centre.selected_id, Some(1));
        centre.jump_to(true);
        assert_eq!(centre.selected_id, Some(3));
        assert!(!centre.scroll_by(-10.0));
        assert!(!centre.scroll_by(0.0));
    }

    #[test]
    fn keys_map_to_hide_actions_and_modifiers() {
        let style = style();
        let mut centre = CentreState::new(false);
        let history = vec![entry(1, "Chat", 1_000)];
        centre.sync(&history, &style, 2_000, 0, false);
        centre.selected_id = Some(1);
        assert_eq!(
            centre.apply_key(Key::Escape, Modifiers::default()),
            CentreKeyAction::Hide
        );
        assert_eq!(
            centre.apply_key(Key::Enter, Modifiers::default()),
            CentreKeyAction::InvokeDefault(1)
        );
        assert_eq!(
            centre.apply_key(Key::Delete, Modifiers::default()),
            CentreKeyAction::Forget(1)
        );
        assert_eq!(
            centre.apply_key(
                Key::Character('c'),
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                }
            ),
            CentreKeyAction::CloseAll
        );
        assert_eq!(
            centre.apply_key(
                Key::Character('d'),
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                }
            ),
            CentreKeyAction::ToggleDnd
        );
        assert_eq!(
            centre.handle_key(Key::Character('2'), Modifiers::default()),
            CentreKeyAction::None
        );
        assert_eq!(
            centre.handle_key(Key::Character('1'), Modifiers::default()),
            CentreKeyAction::Action {
                id: 1,
                action_id: "open".into()
            }
        );
        assert_eq!(
            centre.handle_key(Key::Function(1), Modifiers::default()),
            CentreKeyAction::None
        );
    }

    #[test]
    fn clicks_hit_controls_groups_and_cards() {
        let style = style();
        let mut centre = CentreState::new(true);
        let history = vec![
            entry(2, "Chat", 2_000),
            entry(1, "Chat", 1_000),
            entry(3, "Mail", 1_500),
        ];
        centre.sync(&history, &style, 3_000, 2, false);
        let title = centre.title_rect;
        let clear_x = title.right() - WIDGET_PAD - CONTROL_BOX / 2.0;
        let dnd_x = clear_x - CONTROL_BOX;
        let y = title.y + WIDGET_MARGIN_Y + WIDGET_PAD + CONTROL_BOX / 2.0;
        assert_eq!(centre.click(dnd_x, y), CentreAction::ToggleDnd);
        assert_eq!(centre.click(clear_x, y), CentreAction::ClearAll);
        let inhibitors = centre.inhibitors_rect.unwrap();
        let clear_inhibitors_x = inhibitors.right() - WIDGET_PAD - CONTROL_BOX / 2.0;
        let inhibitors_y = inhibitors.y + WIDGET_MARGIN_Y + WIDGET_PAD + CONTROL_BOX / 2.0;
        assert_eq!(
            centre.click(clear_inhibitors_x, inhibitors_y),
            CentreAction::ClearInhibitors
        );
        let chat_header = centre
            .group_layouts
            .iter()
            .find(|layout| layout.key == "chat")
            .unwrap()
            .header;
        let header_y = chat_header.y - centre.scroll.offset + 5.0;
        assert_eq!(
            centre.click(centre.viewport.x + 20.0, header_y),
            CentreAction::ToggleGroup("chat".into())
        );
        assert_eq!(
            centre.click(centre.viewport.right() - 20.0, header_y),
            CentreAction::ClearGroup("chat".into())
        );
        centre.hover_at(dnd_x, y);
        assert_eq!(centre.hovered_hit, Some(CentreHit::DndToggle));
    }

    #[test]
    fn debug_summary_has_documented_lines() {
        let style = style();
        let mut centre = CentreState::new(true);
        let history = vec![entry(1, "Chat", 1_000)];
        centre.sync(&history, &style, 2_000, 0, false);
        let text = centre.debug(&history, &style, true);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6);
        assert!(lines[0].starts_with("centre visible=false size=500x"));
        assert!(lines[1].starts_with("panel min=220 max=600 applied="));
        assert!(lines[2].contains("maxContent=584"));
        assert!(lines[3].contains("natural="));
        assert!(lines[4].contains("selected=none visibleIds=1"));
        assert_eq!(
            lines[5],
            "entries=1 live=1 visible=1 groups=1 grouping=true dnd=true"
        );
    }

    #[test]
    fn centre_render_png_is_deterministic_and_tracks_states() {
        let style = style();
        let mut centre = CentreState::new(false);
        let history = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 1_000)];
        centre.sync(&history, &style, 3_000, 1, false);
        let first = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
        let again = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
        assert_eq!(first, again);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
        centre.selected_id = Some(2);
        let selected = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
        assert_ne!(first, selected);
        centre.hover_at(
            centre.title_rect.right() - WIDGET_PAD - CONTROL_BOX / 2.0,
            centre.title_rect.y + WIDGET_MARGIN_Y + WIDGET_PAD + CONTROL_BOX / 2.0,
        );
        let hovered = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
        assert_ne!(selected, hovered);
    }

    #[test]
    fn grouped_render_covers_collapsed_and_expanded_states() {
        let style = style();
        let mut centre = CentreState::new(true);
        let history = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 1_000)];
        centre.sync(&history, &style, 3_000, 0, false);
        let expanded = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
        let expanded_height = centre.panel.height;
        centre.toggle_group("chat");
        let history_clone = history.clone();
        centre.sync(&history_clone, &style, 3_000, 0, false);
        let collapsed = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
        assert_ne!(expanded, collapsed);
        assert!(centre.panel.height <= expanded_height);
        // Scrolled content renders deterministically at an offset.
        let many: Vec<NotificationEntry> = (1..=12)
            .map(|id| entry(id, "Mail", 1_000 + i64::from(id)))
            .collect();
        let mut flat = CentreState::new(false);
        flat.sync(&many, &style, 4_000, 0, false);
        flat.scroll_by(120.0);
        let scrolled = flat.render_png(&many, &style, 4_000, 1.0).unwrap();
        assert_eq!(
            scrolled,
            flat.render_png(&many, &style, 4_000, 1.0).unwrap()
        );
        assert!(flat.scroll.offset > 0.0);
    }
}
