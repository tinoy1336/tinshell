use super::*;

impl ChooserWindow {
    /// Open the sibling-directory popup for one breadcrumb separator arrow.
    pub fn open_breadcrumb_popup(&mut self, arrow_index: usize) {
        let display = self.display_path.as_deref().unwrap_or(&self.path);
        let Some(menu) = open_breadcrumb_popup_for_path(display, arrow_index) else {
            return;
        };
        self.hover_breadcrumb_row = None;
        self.closing_breadcrumb_popup = None;
        self.menu_frost_cache.borrow_mut().take();
        self.breadcrumb_fade = Some(PopupFade::opening(self.now_ms));
        self.breadcrumb_popup = Some(menu);
        let layout = crate::render::ChooserLayout::compute(self).breadcrumb_popup;
        if let (Some(menu), Some(layout)) = (self.breadcrumb_popup.as_mut(), layout) {
            reveal_breadcrumb_popup_current(menu, &layout);
        }
    }

    /// Close the sibling popup, retaining a closing copy for the fade timeline.
    pub fn close_breadcrumb_popup(&mut self) {
        let layout = crate::render::ChooserLayout::compute(self).breadcrumb_popup;
        let Some(menu) = self.breadcrumb_popup.take() else {
            self.breadcrumb_fade = None;
            self.hover_breadcrumb_row = None;
            return;
        };
        if let Some(layout) = layout {
            self.closing_breadcrumb_popup =
                Some(closing_breadcrumb_popup(menu, layout, self.now_ms));
        }
        self.breadcrumb_fade = None;
        self.hover_breadcrumb_row = None;
    }

    pub fn breadcrumb_popup_interactive(&self) -> bool {
        breadcrumb_popup_interactive(
            self.breadcrumb_popup.as_ref(),
            self.breadcrumb_fade.as_ref(),
        )
    }

    pub fn breadcrumb_popup_layout(&self) -> Option<BreadcrumbPopupLayout> {
        crate::render::ChooserLayout::compute(self).breadcrumb_popup
    }

    pub fn tick_breadcrumb_popup(&mut self, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        let phase_before = self.breadcrumb_fade.map(|fade| fade.phase);
        let closing_before = self
            .closing_breadcrumb_popup
            .as_ref()
            .map(|closing| closing.fade.phase);
        let dismissed = tick_breadcrumb_popup_fade(
            &mut self.breadcrumb_fade,
            &mut self.closing_breadcrumb_popup,
            now_ms,
        );
        let phase_changed = self.breadcrumb_fade.map(|fade| fade.phase) != phase_before
            || self
                .closing_breadcrumb_popup
                .as_ref()
                .map(|closing| closing.fade.phase)
                != closing_before;
        if dismissed && self.breadcrumb_popup.is_none() {
            self.menu_frost_cache.borrow_mut().take();
        }
        phase_changed || dismissed
    }
}
