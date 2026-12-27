use super::*;

impl BrowserWindow {
    /// Poll the background preview worker.
    pub fn poll_preview(&mut self) -> bool {
        if self.destroyed {
            return false;
        }
        self.preview.poll_loading()
    }

    /// Next preview loading or animation deadline for this window.
    pub fn preview_deadline_ms(&self) -> Option<u64> {
        if self.destroyed {
            return None;
        }
        let visible = self.focused && self.preview.enabled;
        self.preview.next_deadline_ms_for(visible)
    }

    /// Reveal a hovered header control or root path tooltip after the delay.
    pub fn update_tooltip(&mut self) {
        if let Some(control) = self.hover_control {
            self.path_tooltip = None;
            if self.tooltip == Some(control) {
                return;
            }
            if self
                .tooltip_since
                .is_some_and(|since| since.elapsed() >= Duration::from_millis(350))
            {
                self.tooltip = Some(control);
            }
            return;
        }
        self.tooltip = None;
        let Some(index) = self.hover_segment else {
            self.path_tooltip = None;
            return;
        };
        let is_home = matches!(
            self.path_bar.items().get(index),
            Some(tinshell_ui::card::PathBarItem::Segment(segment)) if segment.target == "/"
        );
        if !is_home {
            self.path_tooltip = None;
            return;
        }
        if self.path_tooltip == Some(index) {
            return;
        }
        if self
            .path_tooltip_since
            .is_some_and(|since| since.elapsed() >= Duration::from_millis(350))
        {
            self.path_tooltip = Some(index);
        }
    }

    /// Cancel every kinetic glide for this window.
    pub fn cancel_flicks(&mut self) {
        self.flicks.cancel_all();
    }

    /// Advance kinetic glides and return true when a scroll offset moved.
    pub fn advance_flicks(&mut self, now_ms: u64) -> bool {
        if self.destroyed || !self.flicks.is_active() {
            return false;
        }
        let layout = crate::render::compute_layout(self);
        let now = now_ms as f64;
        let mut moved = false;
        let path_max = layout.path_scroll.max_offset;
        if self.flicks.path.is_active() {
            let mut offset = self
                .path_scroll
                .unwrap_or(layout.path_scroll.offset)
                .clamp(0.0, path_max);
            let before = offset;
            self.flicks.path.advance(now, |dx, dy| {
                let delta = if dx != 0.0 { dx } else { dy };
                let next = (offset + delta).clamp(0.0, path_max);
                let applied = next - offset;
                offset = next;
                (
                    if dx != 0.0 { applied } else { 0.0 },
                    if dy != 0.0 { applied } else { 0.0 },
                )
            });
            if (offset - before).abs() > f64::EPSILON {
                self.path_scroll = Some(offset);
                self.hover_segment = None;
                self.path_tooltip = None;
                self.close_breadcrumb_menu();
                moved = true;
            }
        }
        if let Some(menu_layout) = layout.breadcrumb_menu.clone()
            && let Some(menu) = self.breadcrumb_menu.as_mut()
        {
            let mut vertical = menu.scroll_offset;
            let mut horizontal = menu.horizontal_scroll_offset;
            let (max_v, max_h) = (menu_layout.max_scroll, menu_layout.max_horizontal_scroll);
            let before = (vertical, horizontal);
            let _ = self.flicks.breadcrumb.advance(now, |dx, dy| {
                let mut applied_x = 0.0;
                let mut applied_y = 0.0;
                if dx != 0.0 && max_h > 0.0 {
                    let next = (horizontal + dx).clamp(0.0, max_h);
                    applied_x = next - horizontal;
                    horizontal = next;
                }
                if dy != 0.0 {
                    let next = (vertical + dy).clamp(0.0, max_v);
                    applied_y = next - vertical;
                    vertical = next;
                }
                (applied_x, applied_y)
            });
            if (vertical - before.0).abs() > f64::EPSILON
                || (horizontal - before.1).abs() > f64::EPSILON
            {
                menu.scroll_offset = vertical;
                menu.horizontal_scroll_offset = horizontal;
                moved = true;
            }
        }
        if self.flicks.listing.is_active() {
            let before = self.scroll.offset;
            let _ = self
                .flicks
                .listing
                .advance_scroll_state(&mut self.scroll, now);
            if (self.scroll.offset - before).abs() > f64::EPSILON {
                self.hover_row = None;
                self.note_listing_scrollbar_activity(now_ms);
                moved = true;
            }
        }
        if self.flicks.details.is_active()
            && let Some(preview_layout) = layout.preview.as_ref()
        {
            let viewport = preview_layout
                .details
                .map(|rect| rect.height)
                .unwrap_or(0.0);
            self.preview
                .details_scroll
                .resize(preview_layout.details_content_height, viewport);
            let before = self.preview.details_scroll.offset;
            let _ = self
                .flicks
                .details
                .advance_scroll_state(&mut self.preview.details_scroll, now);
            if (self.preview.details_scroll.offset - before).abs() > f64::EPSILON {
                moved = true;
            }
        }
        moved
    }

    /// Next kinetic frame or gesture-release deadline for this window.
    pub fn flick_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.flicks.next_deadline_ms(now_ms, 60.0)
    }

    /// Advance the directory monitor, debounce timer and loading ellipsis.
    pub fn tick(&mut self, now_ms: u64, hub: &ListingHub) {
        if self.destroyed {
            return;
        }
        self.advance_flicks(now_ms);
        self.now_ms = now_ms;
        if self.footer_flash.tick(now_ms) {
            self.update_status();
        }
        let dismissed = tinshell_ui::path_navigator::tick_breadcrumb_popup_fade(
            &mut self.breadcrumb_fade,
            &mut self.closing_breadcrumb_menu,
            now_ms,
        );
        if dismissed && self.breadcrumb_menu.is_none() {
            self.menu_frost_cache.borrow_mut().take();
        }
        if let Some(fade) = self.confirm_fade.as_mut() {
            fade.tick(now_ms);
        }
        let mut close_confirmation = false;
        if let Some(closing) = self.closing_confirmation.as_mut() {
            closing.fade.tick(now_ms);
            close_confirmation =
                closing.fade.phase == tinshell_ui::popup_surface::PopupFadePhase::Closed;
        }
        if close_confirmation {
            self.closing_confirmation = None;
            if self.pending_confirmation.is_none() {
                self.confirm_frost_cache.borrow_mut().take();
            }
        }
        self.preview.tick_loading(now_ms);
        let animation_visible = self.focused && self.preview.enabled;
        self.preview.tick_animation(now_ms, animation_visible);
        self.tick_drop_pulse(now_ms);
        self.listing_scrollbar.tick(now_ms as f64);
        self.update_tooltip();
        if self.monitor.changed(now_ms) {
            self.debounce.schedule(now_ms);
        }
        if self.debounce.due(now_ms) {
            self.reload(hub);
        }
    }

    /// Apply live config, state and preview settings to this window.
    pub fn sync_live(
        &mut self,
        policy: SortPolicy,
        show_hidden: bool,
        preview_settings: PreviewSettings,
        trash: TrashConfig,
    ) {
        if self.destroyed {
            return;
        }
        let view_changed = self.policy != policy || self.show_hidden != show_hidden;
        let preview_changed = self.preview_settings != preview_settings;
        self.policy = policy;
        self.show_hidden = show_hidden;
        self.trash = trash;
        self.preview_settings = preview_settings;
        if view_changed {
            self.rerender();
        } else if preview_changed {
            self.sync_preview_layout();
            self.follow_preview();
            self.update_status();
        }
    }

    pub fn set_show_hidden(&mut self, show_hidden: bool) {
        if self.show_hidden == show_hidden {
            return;
        }
        self.show_hidden = show_hidden;
        self.rerender();
    }

    pub(crate) fn sync_preview_layout(&mut self) {
        self.preview
            .sync_layout(self.preview_session, self.preview_settings);
    }

    pub(crate) fn follow_preview(&mut self) {
        if !self.preview.enabled {
            self.preview.clear();
            return;
        }
        let selected = self.selected().cloned();
        self.preview.follow(selected.as_ref());
    }

    /// Re-filter and sort the cached listing, then restore selection.
    pub fn rerender(&mut self) {
        if self.destroyed {
            return;
        }
        let prev_path = self.selected().map(|entry| entry.path.clone());
        let consume_restore = !self.loading;
        let restore_path = if consume_restore {
            self.pending_selection_path.clone()
        } else {
            None
        };
        let restore_row = if consume_restore {
            self.pending_selection_row
        } else {
            None
        };
        let visible = self.policy.visible_columns();
        if !visible.contains(&self.order.key) {
            self.order.key = SortKey::Name;
        }
        self.rows.clear();
        self.rows.extend(
            self.items
                .iter()
                .filter(|entry| self.show_hidden || !entry.hidden)
                .cloned(),
        );
        let order = self.order;
        let policy = self.policy;
        self.rows
            .sort_by(|left, right| policy.compare(left, right, order));
        self.rows_revision = self.rows_revision.wrapping_add(1);
        self.sync_preview_layout();
        let mut next = None;
        if let Some(target) = self.pending_reveal.take() {
            next = self.rows.iter().position(|entry| entry.path == target);
        }
        if next.is_none()
            && let Some(target) = restore_path.as_deref()
        {
            next = self.rows.iter().position(|entry| entry.path == target);
        }
        if next.is_none()
            && let Some(row) = restore_row
            && !self.rows.is_empty()
        {
            next = Some(row.min(self.rows.len() - 1));
        }
        if next.is_none()
            && let Some(prev) = prev_path
        {
            next = self.rows.iter().position(|entry| entry.path == prev);
        }
        if next.is_none() && !self.rows.is_empty() {
            next = Some(0);
        }
        self.selection = next;
        self.picked.clear();
        self.selection_anchor = None;
        if let Some(entry) = next.and_then(|index| self.rows.get(index)) {
            self.picked.insert(entry.path.clone());
            self.selection_anchor = Some(entry.path.clone());
        }
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.hover_row = None;
        self.update_scroll_bounds();
        if consume_restore {
            self.pending_selection_path = None;
            self.pending_selection_row = None;
            if let Some(offset) = self.pending_scroll_offset.take() {
                self.scroll.scroll_to(offset.max(0.0));
            }
        }
        self.follow_preview();
        if consume_restore {
            let item = self.pending_preview_item.take();
            if self.preview.enabled
                && let Some(item) = item
                && let Some(entry) = self.rows.iter().find(|entry| entry.path == item).cloned()
            {
                self.preview.follow(Some(&entry));
            }
        }
        self.update_status();
    }

    pub(super) fn viewport_height(&self) -> f64 {
        (self.height - HEADER_HEIGHT - STATUS_HEIGHT - COLUMN_HEADER_HEIGHT).max(0.0)
    }

    /// Wake the auto-retractible listing scrollbar after scroll activity.
    pub fn note_listing_scrollbar_activity(&mut self, now_ms: u64) {
        self.listing_scrollbar.note_activity(now_ms as f64);
    }

    /// Update listing scrollbar hover/proximity state at `now_ms`.
    pub fn set_listing_scrollbar_pointer(&mut self, near: bool, hovered: bool, now_ms: u64) {
        self.listing_scrollbar_hovered = near || hovered;
        self.listing_scrollbar
            .set_pointer(near, hovered, now_ms as f64);
    }

    /// Test pointer proximity against the listing slim scrollbar strip.
    pub(crate) fn update_listing_scrollbar_pointer(&mut self, x: f64, y: f64, now_ms: u64) {
        let near = crate::render::compute_layout(self)
            .list
            .is_some_and(|list| {
                let viewport = crate::render::listing_scrollbar_viewport(list);
                let zone = self.listing_scrollbar.hover_rect(viewport);
                x >= zone.x && x < zone.right() && y >= zone.y && y < zone.bottom()
            });
        self.set_listing_scrollbar_pointer(near, near, now_ms);
    }

    pub fn listing_scrollbar_hovered(&self) -> bool {
        self.listing_scrollbar_hovered
    }

    /// Next deadline that advances or hides the shared listing scrollbar.
    pub fn listing_scrollbar_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.listing_scrollbar
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    /// Scroll the listing and show the shared scrollbar for the idle window.
    pub(crate) fn scroll_listing_by(&mut self, dy: f64, now_ms: u64) -> bool {
        let moved = self.scroll.scroll_by(dy);
        if moved {
            self.hover_row = None;
            self.note_listing_scrollbar_activity(now_ms);
        }
        moved
    }

    pub(super) fn update_scroll_bounds(&mut self) {
        let content = self.rows.len() as f64 * ROW_HEIGHT;
        let viewport = self.viewport_height();
        self.scroll.resize(content, viewport);
    }
}
