//! Notification centre grouping, geometry, keyboard handling and rendering.

#[allow(unused_imports)]
use tinshell_ui::{HeadlessSurface, Key, Modifiers, RenderTarget, ScrollState, UiError};

use crate::notifd::NotificationEntry;
use crate::paint::Rect2;
use crate::style::NotificationStyle;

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

fn centre_content_hits(layout: &crate::v1_render::CentreLayout) -> Vec<HitRegion> {
    let mut content_hits = Vec::new();
    for header in &layout.headers {
        content_hits.push(HitRegion {
            rect: Rect2::new(16.0, header.y, 428.0, 48.0),
            hit: CentreHit::GroupHeader(header.key.clone()),
        });
        content_hits.push(HitRegion {
            rect: Rect2::new(444.0, header.y + 6.0, 28.0, 36.0),
            hit: CentreHit::GroupClear(header.key.clone()),
        });
    }
    for card in &layout.cards {
        let id = card.entry.id;
        let card_rect = Rect2::new(16.0, card.y, 468.0, card.height);
        let row_height = card.height + if card.in_group { 4.0 } else { 8.0 };
        content_hits.push(HitRegion {
            rect: Rect2::new(16.0, card.y, 468.0, row_height),
            hit: CentreHit::Row(id),
        });
        content_hits.push(HitRegion {
            rect: card_rect,
            hit: CentreHit::Card { id },
        });
        for (index, action) in card.actions.iter().enumerate() {
            content_hits.push(HitRegion {
                rect: action.rect,
                hit: CentreHit::Action { id, index },
            });
        }
        content_hits.push(HitRegion {
            rect: Rect2::new(456.0, card.y + 6.0, 22.0, 22.0),
            hit: CentreHit::Close(id),
        });
    }
    content_hits
}

fn centre_fixed_hits(layout: &crate::v1_render::CentreLayout) -> Vec<HitRegion> {
    let title_glyph_y = if layout.inhibitors > 0 { 72.0 } else { 20.0 };
    let mut fixed_hits = Vec::new();
    if layout.inhibitors > 0 {
        fixed_hits.push(HitRegion {
            rect: Rect2::new(448.0, 20.0, 28.0, 28.0),
            hit: CentreHit::ClearInhibitors,
        });
    }
    fixed_hits.push(HitRegion {
        rect: Rect2::new(420.0, title_glyph_y, 28.0, 28.0),
        hit: CentreHit::DndToggle,
    });
    fixed_hits.push(HitRegion {
        rect: Rect2::new(448.0, title_glyph_y, 28.0, 28.0),
        hit: CentreHit::ClearAll,
    });
    fixed_hits
}

/// Interactive regions in the centre.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

/// Centre panel state and geometry in the rendered v1 scene and surface.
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
    scene_height: f64,
    surface_height: f64,
    scale_x: f64,
    scale_y: f64,
    header_present: bool,
    list_clip_bottom: f64,
    list_top_scene: f64,
    fixed_hits: Vec<HitRegion>,
    content_hits: Vec<HitRegion>,
    pub(crate) card_layouts: Vec<(u32, f64, f64)>,
    last_group_sizes: Vec<(String, usize)>,
    retained_scene_height: Option<f64>,
    retained_history: Option<Vec<NotificationEntry>>,
    last_synced_history: Vec<NotificationEntry>,
    expanded_seen: std::collections::BTreeSet<String>,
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
            scene_height: 220.0,
            surface_height: 204.0,
            scale_x: 1.0,
            scale_y: 1.0,
            header_present: false,
            list_clip_bottom: 212.0,
            list_top_scene: 60.0,
            fixed_hits: Vec::new(),
            content_hits: Vec::new(),
            card_layouts: Vec::new(),
            last_group_sizes: Vec::new(),
            retained_scene_height: None,
            retained_history: None,
            last_synced_history: Vec::new(),
            expanded_seen: std::collections::BTreeSet::new(),
        }
    }

    pub(crate) fn chevron_down_for(&self, key: &str) -> bool {
        self.expanded_seen.contains(key)
    }

    /// Cached surface size computed by the last `sync`.
    pub fn render_size(&self) -> (f64, f64) {
        if self.panel.width > 0.0 && self.panel.height > 0.0 {
            (self.panel.width, self.panel.height)
        } else {
            (
                crate::v1_render::CENTRE_TARGET_WIDTH,
                self.scene_height.max(1.0),
            )
        }
    }

    pub(crate) fn retained_scene_height(&self) -> Option<f64> {
        self.retained_scene_height
    }

    pub fn clear_retained_height(&mut self) {
        self.retained_scene_height = None;
        self.retained_history = None;
    }

    pub fn set_grouping(&mut self, grouping_on: bool) {
        if self.grouping_on != grouping_on {
            self.grouping_on = grouping_on;
            self.expanded_key = None;
            self.last_group_sizes.clear();
            self.expanded_seen.clear();
        }
    }

    /// Recompute groups, panel height, scroll bounds and hit regions.
    pub fn sync(
        &mut self,
        history: &[NotificationEntry],
        style: &NotificationStyle,
        _now_sec: i64,
        inhibitors_count: usize,
        dnd: bool,
    ) {
        self.inhibitors_count = inhibitors_count;
        self.dnd = dnd;
        if let Some(retained_history) = &self.retained_history
            && retained_history.as_slice() != history
        {
            self.clear_retained_height();
        }
        let next_groups = compute_groups(history, self.grouping_on);
        self.expand_newest_group(&next_groups);
        self.groups = next_groups;

        if let Some(selected) = self.selected_id
            && !history.iter().any(|entry| entry.id == selected)
        {
            self.selected_id = None;
        }

        let layout = crate::v1_render::centre_layout(self, history, style);
        if !layout.cards.is_empty() {
            self.retained_scene_height = None;
            self.retained_history = None;
        }
        self.last_synced_history = history.to_vec();
        self.apply_layout(&layout);
    }

    fn expand_newest_group(&mut self, next_groups: &[CentreGroup]) {
        for group in next_groups {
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
                self.expanded_seen.insert(group.key.clone());
                break;
            }
        }
        self.last_group_sizes = next_groups
            .iter()
            .map(|group| (group.key.clone(), group.items.len()))
            .collect();
    }

    fn apply_layout(&mut self, layout: &crate::v1_render::CentreLayout) {
        let (target_width, target_height) =
            crate::v1_render::centre_target_size(layout.scene_height);
        let (sx, sy) = crate::v1_render::centre_scale(layout.scene_height);
        self.scene_height = layout.scene_height;
        self.surface_height = target_height;
        self.scale_x = sx;
        self.scale_y = sy;
        self.header_present = !layout.headers.is_empty();
        self.inhibitors_height = if layout.inhibitors > 0 { 52.0 } else { 0.0 };
        self.inhibitors_rect = (layout.inhibitors > 0)
            .then(|| Rect2::new(448.0 * sx, 20.0 * sy, 28.0 * sx, 28.0 * sy));
        self.applied_height = target_height.round();
        self.panel = Rect2::new(0.0, 0.0, target_width, target_height);
        let title_y = if layout.inhibitors > 0 { 72.0 } else { 20.0 };
        self.title_rect = Rect2::new(16.0 * sx, title_y * sy, 468.0 * sx, 28.0 * sy);
        self.list_top_scene = layout.list_top;
        self.list_top = layout.list_top * sy;
        self.list_clip_bottom = (layout.scene_height - 8.0).max(layout.list_top);
        let list_clip_height = (self.list_clip_bottom - layout.list_top).max(0.0);
        self.viewport = Rect2::new(
            8.0 * sx,
            layout.list_top * sy,
            484.0 * sx,
            list_clip_height * sy,
        );
        let card_heights: Vec<f64> = layout.cards.iter().map(|card| card.height).collect();
        let total_cards: f64 = card_heights.iter().sum();
        let scene_content = if layout.cards.is_empty() {
            0.0
        } else if layout.headers.is_empty() {
            let gaps = layout.cards.len().saturating_sub(1) as f64 * 8.0;
            total_cards + gaps + 70.0
        } else {
            layout.list_box + 10.0
        };
        let scene_page = (layout.scene_height - layout.list_top - 8.0).max(1.0);
        self.list_natural = scene_content;
        self.list_alloc = list_clip_height * sy;
        self.scroller_cap = crate::v1_render::centre_target_size(600.0).1;
        self.scroll.resize(scene_content, scene_page);
        self.card_layouts = layout
            .cards
            .iter()
            .map(|card| (card.entry.id, card.y, card.height))
            .collect();
        self.content_hits = centre_content_hits(layout);
        self.fixed_hits = centre_fixed_hits(layout);
    }

    /// Map one v1 scene point into surface coordinates.
    #[cfg(test)]
    pub(crate) fn scene_point(&self, x: f64, y: f64) -> (f64, f64) {
        (x * self.scale_x, y * self.scale_y)
    }

    /// Topmost hit at surface coordinates, mapped through the v1 scene scale.
    pub fn hit_test(&self, x: f64, y: f64) -> Option<CentreHit> {
        if self.scale_x <= 0.0 || self.scale_y <= 0.0 {
            return None;
        }
        let scene_x = x / self.scale_x;
        let scene_y = y / self.scale_y;
        for region in self.fixed_hits.iter().rev() {
            if region.rect.contains(scene_x, scene_y) {
                return Some(region.hit.clone());
            }
        }
        if self.viewport.contains(x, y) {
            let content_y = scene_y + self.scroll.offset;
            for region in self.content_hits.iter().rev() {
                if region.rect.contains(scene_x, content_y) {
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
            self.retained_scene_height = Some(self.scene_height);
            self.retained_history = Some(self.last_synced_history.clone());
        } else {
            self.expanded_key = Some(key.to_string());
            self.expanded_seen.insert(key.to_string());
            self.retained_scene_height = None;
            self.retained_history = None;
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
            .card_layouts
            .iter()
            .find(|(entry_id, _, _)| *entry_id == id)
            .copied()
        else {
            return;
        };
        let visible_top = self.list_top_scene;
        let visible_bottom = self.list_clip_bottom;
        if visible_bottom <= visible_top {
            return;
        }
        let bottom = top + height;
        let mut value = self.scroll.offset;
        if top < value + visible_top {
            value = top - visible_top;
        } else if bottom > value + visible_bottom {
            value += bottom - (value + visible_bottom);
        }
        self.scroll.offset = value.clamp(0.0, self.scroll.max_offset());
    }

    pub fn scroll_by(&mut self, dy: f64) -> bool {
        self.scroll.scroll_by(dy)
    }

    /// Scroll from a surface-space wheel or drag delta.
    pub fn scroll_frame_by(&mut self, dy: f64) -> bool {
        if self.scale_y <= 0.0 {
            return false;
        }
        self.scroll_by(dy / self.scale_y)
    }

    /// Advance one kinetic frame and apply its surface-space delta through
    /// the centre's vertical scale while clamping to the scroll bounds.
    pub fn advance_flick(
        &mut self,
        flick: &mut tinshell_ui::scroll::FlickScroll,
        now_ms: f64,
    ) -> bool {
        if !flick.is_active() {
            return false;
        }
        let scale = if self.scale_y > 0.0 {
            self.scale_y
        } else {
            1.0
        };
        let mut state = self.scroll;
        let moved = flick.advance(now_ms, |_dx, dy| {
            let before = state.offset;
            state.scroll_by(dy / scale);
            (0.0, (state.offset - before) * scale)
        });
        if (state.offset - self.scroll.offset).abs() > f64::EPSILON {
            self.scroll.offset = state.offset;
        }
        moved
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
            .card_layouts
            .iter()
            .take(4)
            .map(|(_, _, height)| height.round() as i64)
            .map(|height| height.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let (target_width, target_height) = crate::v1_render::centre_target_size(self.scene_height);
        let (min_width, min_height) = crate::v1_render::centre_target_size(style.centre_min_height);
        let (_, max_height) = crate::v1_render::centre_target_size(style.centre_max_height);
        let scene_page = (self.scene_height - self.list_top_scene - 8.0).max(1.0);
        let scroller_height = self.list_natural.min(self.scroller_cap);
        let _ = min_width;
        format!(
            "centre visible={} size={:.0}x{:.0} scene={:.0}x{:.0}\npanel min={:.0} max={:.0} applied={:.0}\nlist value={:.0} page={:.0} upper={:.0} maxContent={:.0}\nlist alloc={:.0} natural={:.0} childH={}\nselected={} visibleIds={}\nentries={} live={} visible={} groups={} grouping={} dnd={}",
            self.visible,
            target_width,
            target_height,
            crate::v1_render::CENTRE_SCENE_WIDTH,
            self.scene_height,
            min_height,
            max_height,
            self.applied_height,
            self.scroll.offset,
            scene_page,
            scroller_height,
            self.scroller_cap,
            self.viewport.height,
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
        history: &[NotificationEntry],
        style: &NotificationStyle,
        now_sec: i64,
        scale: f64,
    ) -> Result<cairo::ImageSurface, UiError> {
        crate::v1_render::render_centre_surface(self, history, style, now_sec, scale)
    }

    /// Render the centre panel to PNG bytes.
    pub fn render_png(
        &self,
        history: &[NotificationEntry],
        style: &NotificationStyle,
        now_sec: i64,
        scale: f64,
    ) -> Result<Vec<u8>, UiError> {
        crate::v1_render::render_centre_png(self, history, style, now_sec, scale)
    }
}

#[cfg(test)]
#[path = "centre_tests.rs"]
mod tests;
