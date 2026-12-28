//! Popover layout, hit map, tooltips and width/colour controls.

use super::*;

fn tool_mode_for_id(id: WidgetId) -> Option<ToolMode> {
    use crate::layout::ids;
    match id {
        ids::FREEHAND => Some(ToolMode::Freehand),
        ids::HIGHLIGHT => Some(ToolMode::Highlight),
        ids::ARROW => Some(ToolMode::Arrow),
        ids::RECT => Some(ToolMode::Rect),
        ids::ELLIPSE => Some(ToolMode::Ellipse),
        ids::TEXT => Some(ToolMode::Text),
        _ => None,
    }
}

impl EditorWindow {
    /// Layout for the current window size and tool-row scroll.
    pub fn layout(&self, width: f64, height: f64) -> crate::layout::EditorLayout {
        compute_layout(width, height, self.tools_scroll)
    }

    pub(super) fn closing_colour_visible(&self) -> bool {
        self.closing_colour_popover
            .as_ref()
            .is_some_and(|closing| closing.fade.is_visible(self.clock_ms))
    }

    /// Advance popup fade timelines against the app clock.
    pub(crate) fn advance_popups(&mut self, now_ms: u64) {
        self.clock_ms = now_ms;
        self.colour_popover_fade.tick(now_ms);
        if let Some(closing) = &mut self.closing_colour_popover {
            closing.fade.tick(now_ms);
            if closing.fade.phase == tinshell_ui::PopupFadePhase::Closed {
                self.closing_colour_popover = None;
            }
        }
    }

    /// Next colour-popover fade deadline.
    pub(crate) fn popup_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        let opening = self
            .colour_popover_open
            .then(|| self.colour_popover_fade.next_deadline_ms(now_ms))
            .flatten();
        let closing = self
            .closing_colour_popover
            .as_ref()
            .and_then(|closing| closing.fade.next_deadline_ms(now_ms));
        [opening, closing].into_iter().flatten().min()
    }

    /// Quantized popup fade state for render fingerprints.
    pub(crate) fn popup_animation_state(&self) -> (u8, u32, u8, u32) {
        let colour_opacity = if self.colour_popover_open {
            (self.colour_popover_fade.opacity(self.clock_ms) * 1000.0).round() as u32
        } else {
            0
        };
        let closing = self
            .closing_colour_popover
            .as_ref()
            .filter(|closing| closing.fade.is_visible(self.clock_ms));
        let closing_opacity = closing
            .map(|closing| (closing.fade.opacity(self.clock_ms) * 1000.0).round() as u32)
            .unwrap_or(0);
        (
            if self.colour_popover_open { 1 } else { 0 },
            colour_opacity,
            if closing.is_some() { 1 } else { 0 },
            closing_opacity,
        )
    }

    /// Popover chips for the current frame: live chips or the closing copy.
    pub(crate) fn visible_colour_chips(&self) -> &[String] {
        if !self.colour_popover_open
            && let Some(closing) = &self.closing_colour_popover
            && closing.fade.is_visible(self.clock_ms)
        {
            return &closing.chips;
        }
        &self.recent_chips
    }

    /// Lay out any open popovers for the current state.
    pub fn popover_layout(&self, width: f64, height: f64) -> PopoverLayout {
        let colour_visible = self.colour_popover_open || self.closing_colour_visible();
        layout_popovers(
            width,
            height,
            self.tools_scroll,
            colour_visible,
            self.visible_colour_chips()
                .len()
                .min(crate::layout::RECENT_COLOURS_MAX),
            self.width_popover_open,
            self.text_popover
                .as_ref()
                .map(|popover| [popover.anchor.0, popover.anchor.1]),
        )
    }

    /// Hit map for the current frame.
    pub fn hit_map(&self, width: f64, height: f64) -> tinshell_ui::HitMap {
        hit_map_with_status(
            width,
            height,
            crate::layout::HitMapState {
                scroll: self.tools_scroll,
                colour_open: self.colour_popover_open,
                recent_count: self.recent_chips.len(),
                width_open: self.width_popover_open,
                text_open: self.text_popover.is_some(),
                text_anchor: self
                    .text_popover
                    .as_ref()
                    .map(|popover| [popover.anchor.0, popover.anchor.1]),
                status_name: self.status_name_rect(width, height),
            },
        )
    }

    /// Clear any visible or pending header tooltip.
    pub fn clear_tooltip(&mut self) {
        self.tooltip = None;
        self.tooltip_since = None;
    }

    /// Reveal the hovered header control tooltip once the hover delay passes.
    pub fn update_tooltip(&mut self) {
        let Some(id) = self.hovered else {
            self.tooltip = None;
            return;
        };
        if self.pressed.is_some() || crate::layout::tooltip_text(id).is_none() {
            self.tooltip = None;
            return;
        }
        if self.tooltip == Some(id) {
            return;
        }
        if self.tooltip_since.is_some_and(|since| {
            since.elapsed() >= std::time::Duration::from_millis(TOOLTIP_DELAY_MS)
        }) {
            self.tooltip = Some(id);
        }
    }

    /// Next hover-delay deadline while a tooltip is pending.
    pub(crate) fn tooltip_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        let id = self.hovered?;
        if self.pressed.is_some()
            || crate::layout::tooltip_text(id).is_none()
            || self.tooltip == Some(id)
        {
            return None;
        }
        let since = self.tooltip_since?;
        let delay = std::time::Duration::from_millis(TOOLTIP_DELAY_MS);
        let elapsed = since.elapsed();
        if elapsed >= delay {
            return Some(now_ms);
        }
        let remaining = delay - elapsed;
        let remaining_ms = ((remaining.as_micros().saturating_add(999)) / 1000).max(1) as u64;
        Some(now_ms.saturating_add(remaining_ms))
    }
    pub(super) fn popover_open(&self) -> bool {
        self.colour_popover_open || self.width_popover_open || self.text_popover.is_some()
    }

    pub(super) fn open_colour_popover(&mut self) {
        self.colour_popover_open = true;
        self.closing_colour_popover = None;
        self.colour_popover_fade = tinshell_ui::PopupFade::opening(self.clock_ms);
    }

    pub(super) fn close_colour_popover(&mut self) {
        if self.colour_popover_open {
            self.colour_popover_open = false;
            self.closing_colour_popover = Some(ClosingColourPopover {
                chips: self.recent_chips.clone(),
                fade: tinshell_ui::PopupFade::closing(self.clock_ms),
            });
        }
    }

    pub(super) fn discard_colour_popover(&mut self) {
        self.colour_popover_open = false;
        self.colour_popover_fade = tinshell_ui::PopupFade::open();
        self.closing_colour_popover = None;
    }

    pub(super) fn is_popover_widget(id: WidgetId) -> bool {
        id == crate::layout::ids::POPOVER_BLOCK
            || id == crate::layout::ids::CUSTOM_COLOUR
            || id == crate::layout::ids::WIDTH_SLIDER
            || id == crate::layout::ids::TEXT_ENTRY
            || crate::layout::ids::chip_index(id).is_some()
    }

    /// Close every popover, committing a pending slider width.
    pub fn close_popovers(&mut self, config: &mut ConfigStore) {
        if self.loading {
            self.discard_colour_popover();
            self.width_popover_open = false;
            self.text_popover = None;
            return;
        }
        if self.width_popover_open {
            self.width_popover_open = false;
            let _ = self.commit_width(config);
        }
        self.close_colour_popover();
        self.text_popover = None;
    }

    pub(super) fn commit_width(&mut self, config: &mut ConfigStore) -> Result<(), String> {
        if self.width_live == self.width_saved {
            return Ok(());
        }
        config
            .set("tools.lineWidth", json!(self.width_live))
            .map_err(|error| error.to_string())?;
        self.width_saved = self.width_live;
        Ok(())
    }

    /// Change the live width while the slider is dragged.
    pub fn set_width_live(&mut self, width: i32, config: &mut ConfigStore) {
        if self.loading {
            return;
        }
        let value = width.clamp(1, 24);
        if value == self.width_live {
            return;
        }
        self.width_live = value;
        self.touch_session();
        config.set_live("tools.lineWidth", json!(value));
    }

    /// Update the slider from a window-local pointer x.
    pub fn drag_width_slider(
        &mut self,
        window_x: f64,
        window_width: f64,
        window_height: f64,
        config: &mut ConfigStore,
    ) {
        if self.loading {
            return;
        }
        let popovers = self.popover_layout(window_width, window_height);
        let Some(width_box) = popovers.width else {
            return;
        };
        let inner_x = width_box.rect.x + crate::layout::POPOVER_BORDER + crate::layout::POPOVER_PAD;
        let scale_width = crate::layout::POPOVER_WIDTH - 30.0;
        let value = width_from_slider_x(inner_x, scale_width, window_x);
        self.set_width_live(value, config);
    }

    /// x position of the slider knob for the current width.
    pub fn slider_x(&self, window_width: f64, window_height: f64) -> Option<f64> {
        let popovers = self.popover_layout(window_width, window_height);
        let width_box = popovers.width?;
        let inner_x = width_box.rect.x + crate::layout::POPOVER_BORDER + crate::layout::POPOVER_PAD;
        Some(slider_x_for_width(
            inner_x,
            crate::layout::POPOVER_WIDTH - 30.0,
            self.width_live,
        ))
    }

    /// Apply a control click. Popover clicks stay inside the editor; header
    /// actions are returned for the app to run.
    pub fn click_control(
        &mut self,
        id: WidgetId,
        config: &mut ConfigStore,
        state: &mut AnnotateState,
    ) -> EditorAction {
        use crate::layout::ids;
        if self.loading {
            return EditorAction::None;
        }
        if let Some(action) = self.click_popover_control(id, config, state) {
            return action;
        }
        if let Some(mode) = tool_mode_for_id(id) {
            self.close_popovers(config);
            self.toggle_tool(mode);
            return EditorAction::None;
        }
        match id {
            ids::COLOUR_WELL => self.click_colour_well(config, state),
            ids::WIDTH => self.click_width_control(config),
            ids::UNDO => {
                self.close_popovers(config);
                self.undo();
                EditorAction::None
            }
            ids::REDO => {
                self.close_popovers(config);
                self.redo();
                EditorAction::None
            }
            ids::CLEAR => {
                self.close_popovers(config);
                self.clear_all();
                EditorAction::None
            }
            ids::COPY => self.header_action(config, EditorAction::Copy),
            ids::SAVE_AS => self.header_action(config, EditorAction::SaveAs),
            ids::SAVE => self.header_action(config, EditorAction::Save),
            ids::STATUS_NAME => self.header_action(config, EditorAction::PickFile),
            ids::STATUS => EditorAction::None,
            _ => EditorAction::None,
        }
    }

    fn click_popover_control(
        &mut self,
        id: WidgetId,
        config: &mut ConfigStore,
        state: &mut AnnotateState,
    ) -> Option<EditorAction> {
        use crate::layout::ids;
        if self.popover_open() && !Self::is_popover_widget(id) && id != ids::CANVAS {
            self.close_popovers(config);
            return Some(EditorAction::None);
        }
        if id == ids::POPOVER_BLOCK {
            return Some(EditorAction::None);
        }
        if let Some(index) = ids::chip_index(id) {
            if let Some(colour) = self.recent_chips.get(index).cloned() {
                self.set_colour(colour.clone());
                state.remember_colour(config, &colour);
                self.close_colour_popover();
                return Some(EditorAction::ColourSelected(colour));
            }
            return Some(EditorAction::None);
        }
        if id == ids::CUSTOM_COLOUR {
            self.close_colour_popover();
            return Some(EditorAction::PickCustomColour);
        }
        if id == ids::WIDTH_SLIDER {
            return Some(EditorAction::None);
        }
        if id == ids::TEXT_ENTRY {
            self.focused = Some(id);
            return Some(EditorAction::None);
        }
        if self.popover_open()
            && id != ids::COLOUR_WELL
            && id != ids::WIDTH
            && id != ids::SAVE
            && id != ids::SAVE_AS
            && id != ids::COPY
        {
            self.close_popovers(config);
            return Some(EditorAction::None);
        }
        None
    }

    fn click_colour_well(
        &mut self,
        config: &mut ConfigStore,
        state: &mut AnnotateState,
    ) -> EditorAction {
        if self.width_popover_open {
            self.width_popover_open = false;
            let _ = self.commit_width(config);
        }
        if self.colour_popover_open {
            self.close_colour_popover();
        } else {
            self.open_colour_popover();
            self.refresh_recent(state, config);
        }
        EditorAction::None
    }

    fn click_width_control(&mut self, config: &mut ConfigStore) -> EditorAction {
        self.close_colour_popover();
        self.width_popover_open = !self.width_popover_open;
        if self.width_popover_open {
            let value = AnnotateConfig::from_store(config)
                .line_width
                .round()
                .clamp(1.0, 24.0) as i32;
            self.width_live = value;
        } else {
            let _ = self.commit_width(config);
        }
        EditorAction::None
    }

    fn header_action(&mut self, config: &mut ConfigStore, action: EditorAction) -> EditorAction {
        self.close_popovers(config);
        action
    }

    /// Record a colour picked from the custom dialog.
    pub fn apply_custom_colour(
        &mut self,
        colour: impl Into<String>,
        config: &mut ConfigStore,
        state: &mut AnnotateState,
    ) {
        if self.loading {
            return;
        }
        let colour = colour.into();
        self.set_colour(colour.clone());
        state.remember_colour(config, &colour);
        self.refresh_recent(state, config);
        self.close_colour_popover();
    }
}
