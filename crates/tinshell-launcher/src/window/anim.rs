use super::*;

impl LauncherWindow {
    pub(super) fn list_pitch(&self, store: &ConfigStore) -> f64 {
        let Some(first) = self.results.first() else {
            return ROW_PITCH_FALLBACK_PX;
        };
        self.block_height(first, store)
    }

    pub(super) fn viewport_row_count(&self, store: &ConfigStore) -> usize {
        viewport_rows(config::list_height(store), self.results.len())
    }

    pub(super) fn viewport_height(&self, store: &ConfigStore) -> f64 {
        let pitch = self.list_pitch(store);
        viewport_pixels(config::list_height(store), pitch)
    }

    pub fn follow_selection_with_config(&mut self, store: &ConfigStore) {
        if self.results.is_empty() {
            return;
        }
        let viewport = self.viewport_row_count(store);
        let base = self.scroll_target.unwrap_or(self.scroll_offset);
        let target = offset_for_selection(self.selected, base, viewport, self.results.len());
        self.scroll_target = Some(target);
        self.scroll_offset = target;
        self.scroll_anim = None;
    }

    pub(super) fn follow_selection_animated(&mut self, store: &ConfigStore) {
        if self.results.is_empty() {
            return;
        }
        let viewport = self.viewport_row_count(store);
        let base = self.scroll_target.unwrap_or(self.scroll_offset);
        let target = offset_for_selection(self.selected, base, viewport, self.results.len());
        self.scroll_target = Some(target);
        let now = self.anim_clock_ms;
        let from = self.scroll_position_at(now);
        self.scroll_offset = from;
        if (target - from).abs() < 0.001 {
            self.scroll_offset = target;
            self.scroll_anim = None;
            return;
        }
        self.scroll_anim = Some(ScrollAnimation {
            from,
            to: target,
            started_ms: now,
            duration_ms: SCROLL_ANIM_MS,
        });
    }

    pub(super) fn scroll_position_at(&self, now_ms: u64) -> f64 {
        let Some(anim) = self.scroll_anim else {
            return self.scroll_offset;
        };
        let elapsed = now_ms.saturating_sub(anim.started_ms);
        if elapsed >= anim.duration_ms {
            return anim.to;
        }
        let t = elapsed as f64 / anim.duration_ms.max(1) as f64;
        anim.from + (anim.to - anim.from) * ease_out_cubic(t)
    }

    pub(super) fn advance_scroll(&mut self, now_ms: u64) {
        let Some(anim) = self.scroll_anim else {
            return;
        };
        let elapsed = now_ms.saturating_sub(anim.started_ms);
        if elapsed >= anim.duration_ms {
            self.scroll_offset = anim.to;
            self.scroll_anim = None;
        } else {
            let t = elapsed as f64 / anim.duration_ms.max(1) as f64;
            self.scroll_offset = anim.from + (anim.to - anim.from) * ease_out_cubic(t);
        }
    }

    pub(super) fn current_height_at(&self, now_ms: u64) -> f64 {
        let Some(anim) = self.height_anim else {
            return self.height;
        };
        let elapsed = now_ms.saturating_sub(anim.started_ms);
        if elapsed >= anim.duration_ms {
            return anim.to;
        }
        let t = elapsed as f64 / anim.duration_ms.max(1) as f64;
        animated_height(anim.from, anim.to, t)
    }

    pub(super) fn retarget_height(&mut self, store: &ConfigStore) {
        let width = self
            .card_width_hint()
            .unwrap_or_else(|| config::card_width(store, 1280.0));
        self.retarget_height_for_width(store, width);
    }

    /// Retarget the animated card height for a known outer card width.
    pub(crate) fn retarget_height_for_width(&mut self, store: &ConfigStore, width: f64) {
        let target = crate::v1_render::target_height_for_width(self, store, width);
        let now = self.anim_clock_ms;
        if !self.height_initialized || self.height <= 0.0 {
            self.height = target;
            self.height_initialized = true;
            self.height_anim = None;
            return;
        }
        let current = self.current_height_at(now);
        if self
            .height_anim
            .as_ref()
            .is_some_and(|anim| (anim.to - target).abs() < 0.5)
        {
            self.height = current;
            return;
        }
        if (target - current).abs() < 1.0 {
            self.height = target;
            self.height_anim = None;
            return;
        }
        self.height = current;
        self.height_anim = Some(HeightAnimation {
            from: current,
            to: target,
            started_ms: now,
            duration_ms: HEIGHT_ANIM_MS,
        });
    }

    pub(super) fn advance_height(&mut self, now_ms: u64) {
        let Some(anim) = self.height_anim else {
            return;
        };
        let elapsed = now_ms.saturating_sub(anim.started_ms);
        if elapsed >= anim.duration_ms {
            self.height = anim.to;
            self.height_anim = None;
        } else {
            let t = elapsed as f64 / anim.duration_ms.max(1) as f64;
            self.height = animated_height(anim.from, anim.to, t);
        }
    }

    /// Current animated card height for the live layer surface.
    pub fn current_height(&self) -> f64 {
        self.height
    }

    /// Fingerprint of every visible field that can change a painted frame.
    pub fn visual_fingerprint(&self, store: &ConfigStore) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.visible.hash(&mut hasher);
        self.focused.hash(&mut hasher);
        self.show_cursor.hash(&mut hasher);
        self.busy.hash(&mut hasher);
        self.ctrl_held.hash(&mut hasher);
        self.v1_reference_glyphs.hash(&mut hasher);
        self.input.text().hash(&mut hasher);
        self.input.cursor().hash(&mut hasher);
        self.entry_selection().hash(&mut hasher);
        self.selected.hash(&mut hasher);
        self.emoji_selected.hash(&mut hasher);
        self.emoji_scroll_row.hash(&mut hasher);
        self.hovered_row.hash(&mut hasher);
        self.hovered_prime.hash(&mut hasher);
        self.hovered_emoji.hash(&mut hasher);
        self.scroll_offset.to_bits().hash(&mut hasher);
        self.spinner_angle().to_bits().hash(&mut hasher);
        self.cursor_blink_opacity().to_bits().hash(&mut hasher);
        self.pending_glyphs.hash(&mut hasher);
        self.results.len().hash(&mut hasher);
        for row in &self.results {
            row.title.hash(&mut hasher);
            row.description.hash(&mut hasher);
            row.icon.hash(&mut hasher);
            row.preview.hash(&mut hasher);
            row.run_prime.is_some().hash(&mut hasher);
            row.emoji_entries.len().hash(&mut hasher);
            for entry in &row.emoji_entries {
                entry.glyph.hash(&mut hasher);
            }
        }
        config::hover_colour(store).hash(&mut hasher);
        config::selection_colour(store).hash(&mut hasher);
        config::accent_colour(store).hash(&mut hasher);
        config::list_height(store).hash(&mut hasher);
        config::emoji_columns(store).hash(&mut hasher);
        config::emoji_visible_rows(store).hash(&mut hasher);
        config::emoji_glyph_size(store).to_bits().hash(&mut hasher);
        hasher.finish()
    }

    /// Current spinner rotation in radians.
    pub fn spinner_angle(&self) -> f64 {
        self.spinner.angle()
    }

    /// Advance all frame-driven window animations to `now_ms`.
    pub fn tick(&mut self, now_ms: u64) {
        self.anim_clock_ms = now_ms;
        self.advance_height(now_ms);
        self.advance_scroll(now_ms);
        self.spinner.advance(self.busy, now_ms);
        if let Some(deadline) = self.noninteractive_deadline_ms
            && now_ms >= deadline
        {
            self.noninteractive_deadline_ms = None;
            if self.visible && !self.busy {
                let query = self.input.text().trim().to_string();
                if !query.is_empty()
                    && self.combiner.query().trim() == query
                    && rows_settle_history(&self.results)
                {
                    self.record_noninteractive_history(&query);
                }
            }
        }
    }

    /// Earliest animation deadline in monotonic milliseconds.
    pub fn next_animation_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        if !self.visible {
            return None;
        }
        let mut next: Option<u64> = None;
        let mut merge = |deadline: Option<u64>| {
            if let Some(deadline) = deadline {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        };
        merge(self.height_anim.and_then(|anim| {
            frame_deadline(
                anim.started_ms,
                now_ms,
                anim.started_ms.saturating_add(anim.duration_ms),
            )
        }));
        merge(self.scroll_anim.and_then(|anim| {
            frame_deadline(
                anim.started_ms,
                now_ms,
                anim.started_ms.saturating_add(anim.duration_ms),
            )
        }));
        merge(
            self.flick_list
                .next_deadline_ms(now_ms as f64, 60.0)
                .map(|deadline| deadline.ceil().max(now_ms as f64) as u64),
        );
        merge(
            self.flick_emoji
                .next_deadline_ms(now_ms as f64, 60.0)
                .map(|deadline| deadline.ceil().max(now_ms as f64) as u64),
        );
        merge(self.spinner.next_deadline_ms(now_ms, self.busy));
        merge(self.noninteractive_deadline_ms);
        if self.focused && self.show_cursor && self.entry_selection().is_none() {
            merge(tinshell_draw::caret::next_deadline(
                now_ms,
                self.cursor_blink_origin_ms,
            ));
        }
        next
    }

    pub fn emoji_grid_rows_for(&self, store: &ConfigStore) -> usize {
        self.emoji_grid_rows(store)
    }

    pub fn apply_list_scroll(&mut self, unit: ScrollUnit, dy: f64, store: &ConfigStore) -> bool {
        let decision = scroll_decision(unit, dy, self.emoji_grid_active());
        match decision {
            ScrollDecision::Ignore => true,
            ScrollDecision::Continuous => false,
            ScrollDecision::Step(steps) => {
                if self.results.is_empty() {
                    return false;
                }
                self.selected = step_selection(self.selected, steps, self.results.len());
                self.follow_selection_animated(store);
                true
            }
        }
    }

    pub fn apply_emoji_scroll(&mut self, unit: ScrollUnit, dy: f64, store: &ConfigStore) -> bool {
        let decision = scroll_decision(unit, dy, false);
        match decision {
            ScrollDecision::Ignore => true,
            ScrollDecision::Continuous => false,
            ScrollDecision::Step(steps) => {
                let rows = self.emoji_grid_rows_for(store);
                let visible = config::emoji_visible_rows(store);
                let next = clamp_offset(self.emoji_scroll_row as f64 + steps as f64, rows, visible);
                self.emoji_scroll_row = next as usize;
                true
            }
        }
    }
}
