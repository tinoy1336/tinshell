use super::*;

impl ChooserWindow {
    pub(super) fn follow_current_item(&mut self) {
        if !self.preview_session.enabled {
            self.clear_preview();
            return;
        }
        let path = self.current_item_path();
        self.preview_path = path.clone();
        self.preview.follow(true, path.as_deref());
    }

    pub(super) fn clear_preview(&mut self) {
        self.preview_path = None;
        self.preview.clear();
    }
    pub fn toggle_preview(&mut self) {
        self.preview_session.toggle(&mut self.preview_store);
        self.preview_settings = self.preview_store.settings();
        self.follow_current_item();
    }

    pub fn preview_open(&mut self, path: &str) {
        if self.current_item_path().as_deref() == Some(path) {
            let _ = self.try_accept();
        }
    }

    pub fn divider_drag(&mut self, asked_width: f64) -> f64 {
        self.divider_drag_outcome(asked_width).width
    }

    /// Apply one shared divider drag step and report whether the pane folded.
    pub fn divider_drag_outcome(
        &mut self,
        asked_width: f64,
    ) -> tinshell_services::media_preview::DividerOutcome {
        let outcome = divider_drag(
            asked_width,
            &mut self.preview_session,
            &mut self.preview_store,
        );
        self.preview_settings = self.preview_store.settings();
        if outcome.folded {
            self.clear_preview();
        } else {
            self.follow_current_item();
        }
        outcome
    }

    /// Re-enable the preview while the held divider crosses back over the
    /// reopen threshold, matching Files snap-shut drag behaviour.
    pub fn reenable_preview(&mut self) {
        self.preview_session
            .set_enabled(true, &mut self.preview_store, false);
        self.preview_settings = self.preview_store.settings();
        self.follow_current_item();
    }

    /// Scroll the breadcrumb strip horizontally, clamped to its overflow.
    pub fn scroll_path_by(&mut self, delta: f64) -> bool {
        let layout = crate::render::ChooserLayout::compute(self);
        let max = layout.path_nav.path_scroll.max_offset;
        if max <= 0.0 {
            return false;
        }
        let current = layout.path_nav.path_scroll.offset;
        let next = (current + delta).clamp(0.0, max);
        let changed = (next - current).abs() > f64::EPSILON;
        self.path_scroll = Some(next);
        changed
    }

    /// Take the shared mode and width from the store and refresh the pane
    /// item. Returns true when the stored settings changed.
    pub fn sync_preview_settings(&mut self) -> bool {
        let settings = self.preview_store.settings();
        if self.preview_settings == settings {
            return false;
        }
        self.preview_settings = settings;
        if self.preview_session.enabled {
            self.follow_current_item();
        } else {
            self.clear_preview();
        }
        true
    }

    pub fn preview_width(&self) -> f64 {
        self.preview_store.settings().width.max(PREVIEW_MIN_WIDTH) as f64
    }

    /// Shared preview-store change counter for host fingerprinting.
    pub fn preview_revision(&self) -> u64 {
        self.preview_store.revision()
    }
}
