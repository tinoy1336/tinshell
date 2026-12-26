//! Pointer and scroll routing for prompt dialog frames.

use tinshell_draw::{Paint, Point, Rect};
use tinshell_ui::scroll::ScrollSource;
use tinshell_ui::{HitMap, TextEditMenu, TextEditMenuTheme, UiStyle};
use tinshell_window::{InputRegion, RectI};

use crate::render::{
    DialogLayout, ID_CANCEL, ID_CHOICE_BASE, ID_CONFIRM, ID_ENTRY, ID_EYE, ID_FIELD_BASE, ID_LIST,
    dialog_layout, entry_drag_to_x, entry_press_at_x, form_field_drag_to_x, form_field_press_at_x,
};
use crate::state::{DialogState, FocusTarget, StateStep, TextDragTarget};

/// Popover menu tokens from apps/promptd/style.css.
pub fn promptd_menu_theme() -> TextEditMenuTheme {
    let style = UiStyle::builtin();
    TextEditMenuTheme {
        panel: Paint::from_rgb8(10, 12, 17, 0.5),
        ink: Paint::from_rgb8(230, 230, 230, 1.0),
        ink_disabled: style.ink_faint,
        hover: Paint::from_rgb8(255, 255, 255, 0.06),
        separator: Paint::from_rgb8(255, 255, 255, 0.06),
        radius: 14.0,
        item_radius: 8.0,
        padding: 6.0,
        item_pad_x: 14.0,
        item_pad_y: 6.0,
        item_margin_x: 4.0,
        item_margin_y: 2.0,
        sep_margin_x: 12.0,
        sep_margin_y: 4.0,
        font_family: style.font_family,
        font_size: 12.0,
        blur: 20.0,
    }
}

/// Resolve the open context menu for one dialog frame. Promptd's popup can
/// extend past the dialog card, so placement is clamped only by a large bound.
pub fn dialog_context_menu(state: &DialogState, _layout: &DialogLayout) -> Option<TextEditMenu> {
    state.context_menu.as_ref().map(|menu| {
        TextEditMenu::layout(
            menu,
            Rect::new(0.0, 0.0, 4096.0, 4096.0),
            promptd_menu_theme(),
        )
    })
}

/// Input region covering the card and its open context menu, excluding the
/// transparent fringe of the expanded layer surface.
pub fn dialog_input_region(state: &DialogState, layout: &DialogLayout) -> InputRegion {
    let mut region = InputRegion::new();
    region.add(RectI::new(
        0,
        0,
        layout.width.ceil().max(1.0) as i32,
        layout.height.ceil().max(1.0) as i32,
    ));
    if let Some(menu) = dialog_context_menu(state, layout) {
        let rect = menu.rect;
        region.add(RectI::new(
            rect.x.floor() as i32,
            rect.y.floor() as i32,
            rect.width.ceil() as i32,
            rect.height.ceil() as i32,
        ));
        let arrow_y = if menu.arrow.below {
            rect.y - 6.0
        } else {
            rect.bottom()
        };
        region.add(RectI::new(
            (menu.arrow.x - 6.0).floor() as i32,
            arrow_y.floor() as i32,
            12,
            6,
        ));
    }
    region
}

/// Surface size including an open context menu that extends past the card.
pub fn dialog_surface_size(state: &DialogState) -> (f64, f64) {
    let layout = dialog_layout(state);
    let Some(menu) = dialog_context_menu(state, &layout) else {
        return (layout.width, layout.height);
    };
    let width = layout.width.max(menu.rect.right() + 2.0);
    let height = layout.height.max(menu.rect.bottom() + 2.0);
    (width, height)
}

impl DialogState {
    /// Current frame geometry.
    pub fn layout(&self) -> DialogLayout {
        dialog_layout(self)
    }

    /// Current frame hit regions.
    pub fn hit_map(&self) -> HitMap {
        self.layout().hit_map()
    }

    /// Update hover state for pointer motion.
    pub fn pointer_move(&mut self, point: Point) {
        if !self.visible {
            self.hovered_action = None;
            return;
        }
        if self.context_menu.is_some() {
            let layout = self.layout();
            let hovered =
                dialog_context_menu(self, &layout).and_then(|menu| menu.command_at(point));
            if let Some(menu) = self.context_menu.as_mut() {
                menu.hovered = hovered;
            }
            self.hovered_action = None;
            return;
        }
        if let Some(target) = self.text_drag {
            let layout = self.layout();
            match target {
                TextDragTarget::Entry => {
                    entry_drag_to_x(self, &layout, point.x);
                }
                TextDragTarget::FormField(index) => {
                    form_field_drag_to_x(self, &layout, index, point.x);
                }
            }
            return;
        }
        let map = self.hit_map();
        self.hovered_action = map.hit(point).and_then(|id| {
            if id.0 == ID_EYE
                || id.0 == ID_CANCEL
                || id.0 == ID_CONFIRM
                || (ID_CHOICE_BASE..ID_CHOICE_BASE + 1000).contains(&id.0)
            {
                Some(id.0)
            } else {
                None
            }
        });
    }

    /// Clear pointer hover state.
    pub fn pointer_leave(&mut self) {
        self.hovered_action = None;
        self.text_drag = None;
        if let Some(menu) = self.context_menu.as_mut() {
            menu.hovered = None;
        }
    }

    /// End an active pointer selection drag.
    pub fn pointer_release(&mut self) {
        self.text_drag = None;
    }

    /// Open the edit menu on an entry or form field under a secondary click.
    pub fn secondary_click(&mut self, point: Point) -> bool {
        if !self.visible || self.validating || self.locked || self.is_finishing() {
            return false;
        }
        let layout = self.layout();
        if let Some(menu) = dialog_context_menu(self, &layout) {
            if menu.contains(point) {
                return false;
            }
            self.context_menu = None;
        }
        let Some(id) = layout.hit_map().hit(point) else {
            return false;
        };
        if id.0 == ID_ENTRY {
            self.focus = FocusTarget::Entry;
        } else if (ID_FIELD_BASE..ID_FIELD_BASE + 1000).contains(&id.0) {
            let index = (id.0 - ID_FIELD_BASE) as usize;
            if index < self.form_fields.len() {
                self.focus = FocusTarget::FormField(index);
            } else {
                return false;
            }
        } else {
            return false;
        }
        self.open_context_menu(point)
    }

    /// Route a click at a logical point.
    pub fn click(&mut self, point: Point, now_ms: u64) -> StateStep {
        self.choice_flick.cancel();
        if !self.visible || self.validating || self.locked {
            return StateStep::None;
        }
        if self.context_menu.is_some() {
            let layout = self.layout();
            let menu = dialog_context_menu(self, &layout);
            if let Some(command) = menu
                .as_ref()
                .filter(|menu| menu.contains(point))
                .and_then(|menu| menu.command_at(point))
            {
                self.apply_context_command(command, now_ms);
            } else if menu.as_ref().is_some_and(|menu| !menu.contains(point)) {
                self.context_menu = None;
            }
            return StateStep::None;
        }
        let layout = self.layout();
        let Some(id) = layout.hit_map().hit(point) else {
            self.text_drag = None;
            return StateStep::None;
        };
        self.text_drag = None;
        match id.0 {
            ID_EYE => {
                self.toggle_eye();
                StateStep::None
            }
            ID_CANCEL => self.cancel(now_ms),
            ID_CONFIRM => self.submit(now_ms),
            ID_ENTRY => {
                self.focus = FocusTarget::Entry;
                if entry_press_at_x(self, &layout, point.x).is_some() {
                    self.text_drag = Some(TextDragTarget::Entry);
                }
                StateStep::None
            }
            ID_LIST => StateStep::None,
            value if (ID_FIELD_BASE..ID_FIELD_BASE + 1000).contains(&value) => {
                let index = (value - ID_FIELD_BASE) as usize;
                if index < self.form_fields.len() {
                    self.focus = FocusTarget::FormField(index);
                    if form_field_press_at_x(self, &layout, index, point.x).is_some() {
                        self.text_drag = Some(TextDragTarget::FormField(index));
                    }
                }
                StateStep::None
            }
            value if (ID_CHOICE_BASE..ID_CHOICE_BASE + 1000).contains(&value) => {
                let index = (value - ID_CHOICE_BASE) as usize;
                self.select_choice(index);
                StateStep::None
            }
            _ => StateStep::None,
        }
    }

    /// Scroll the command or choice list under a point.
    pub fn scroll(&mut self, point: Point, dy: f64) -> bool {
        if !self.visible || self.validating || self.locked {
            return false;
        }
        let layout = self.layout();
        let Some(list) = layout.list else {
            return false;
        };
        if point.x < list.x
            || point.x >= list.right()
            || point.y < list.y
            || point.y >= list.bottom()
        {
            return false;
        }
        self.scroll_list_by(dy).abs() > f64::EPSILON
    }

    fn scroll_list_by(&mut self, dy: f64) -> f64 {
        if !self.visible || self.validating || self.locked {
            return 0.0;
        }
        let layout = self.layout();
        let Some(list) = layout.list else {
            return 0.0;
        };
        let max_scroll = (layout.list_content - list.height).max(0.0);
        let next = (self.choice_scroll + dy).clamp(0.0, max_scroll);
        let applied = next - self.choice_scroll;
        self.choice_scroll = next;
        applied
    }

    /// Feed one axis input to the command or choice list. Wheel notches stay
    /// stepwise while touchpad gestures build velocity for a kinetic glide.
    #[allow(clippy::too_many_arguments)]
    pub fn flick_scroll(
        &mut self,
        point: Point,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
    ) -> bool {
        if !self.visible || self.validating || self.locked {
            self.choice_flick.cancel();
            return false;
        }
        let layout = self.layout();
        let Some(list) = layout.list else {
            self.choice_flick.cancel();
            return false;
        };
        if point.x < list.x
            || point.x >= list.right()
            || point.y < list.y
            || point.y >= list.bottom()
        {
            self.choice_flick.cancel();
            return false;
        }
        self.choice_flick.input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            let _ = self.scroll_list_by(dy);
        }
        true
    }

    /// Advance one kinetic frame on the command or choice list.
    pub fn advance_choice_flick(&mut self, now_ms: u64) -> bool {
        if !self.choice_flick.is_active() {
            return false;
        }
        if !self.visible || self.validating || self.locked {
            self.choice_flick.cancel();
            return false;
        }
        let layout = self.layout();
        let Some(list) = layout.list else {
            self.choice_flick.cancel();
            return false;
        };
        let max_scroll = (layout.list_content - list.height).max(0.0);
        let mut offset = self.choice_scroll.clamp(0.0, max_scroll);
        let before = offset;
        let _ = self.choice_flick.advance(now_ms as f64, |_dx, dy| {
            let next = (offset + dy).clamp(0.0, max_scroll);
            let applied = next - offset;
            offset = next;
            (0.0, applied)
        });
        if (offset - before).abs() <= f64::EPSILON {
            return false;
        }
        self.choice_scroll = offset;
        true
    }

    /// Next kinetic frame or gesture-release deadline.
    pub fn flick_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.choice_flick
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    /// Cancel an active kinetic glide on the command or choice list.
    pub fn cancel_choice_flick(&mut self) {
        self.choice_flick.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::{ApproveCommand, ApprovePayload, ChoicePayload, PromptRequest};
    use crate::{render, state::DialogState};
    use tinshell_ui::{Key, Modifiers, TextEditCommand};

    struct FakeClipboard(std::rc::Rc<std::cell::RefCell<Option<String>>>);

    impl tinshell_ui::TextClipboard for FakeClipboard {
        fn read_text(&mut self) -> Option<String> {
            self.0.borrow().clone()
        }

        fn write_text(&mut self, text: &str) {
            *self.0.borrow_mut() = Some(text.to_string());
        }
    }

    fn fresh_state() -> DialogState {
        DialogState::with_home(std::path::PathBuf::from("/tmp"))
    }

    #[test]
    fn dialog_entry_word_editing_selection_and_clipboard_chords() {
        let mut state = fresh_state();
        let clipboard = std::rc::Rc::new(std::cell::RefCell::new(Some("paste".to_string())));
        state.set_clipboard(Box::new(FakeClipboard(std::rc::Rc::clone(&clipboard))));
        state
            .open_ask(
                PromptRequest {
                    mode: crate::dialog::InputMode::Text,
                    title: "Input".into(),
                    body: None,
                    placeholder: None,
                },
                0,
            )
            .unwrap();
        state.type_text("alpha beta");
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        state.key(Key::Backspace, ctrl, 0);
        assert_eq!(state.entry.text(), "alpha ");
        state.key(Key::Character('a'), ctrl, 0);
        assert_eq!(state.entry.selection(), Some((0, 6)));
        state.key(Key::Character('c'), ctrl, 0);
        assert_eq!(clipboard.borrow().as_deref(), Some("alpha "));
        state.key(Key::Character('x'), ctrl, 0);
        assert_eq!(state.entry.text(), "");
        state.key(Key::Character('v'), ctrl, 0);
        assert_eq!(state.entry.text(), "alpha ");
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        state.key(Key::Left, shift, 0);
        assert_eq!(state.entry.selection(), Some((5, 6)));
    }

    #[test]
    fn edit_context_menu_lists_commands_and_edits_entry_and_fields() {
        let mut state = fresh_state();
        let clipboard = std::rc::Rc::new(std::cell::RefCell::new(Some("paste".to_string())));
        state.set_clipboard(Box::new(FakeClipboard(std::rc::Rc::clone(&clipboard))));
        state
            .open_ask(
                PromptRequest {
                    mode: crate::dialog::InputMode::Text,
                    title: "Input".into(),
                    body: None,
                    placeholder: None,
                },
                0,
            )
            .unwrap();
        state.type_text("alpha");
        let entry = state.layout().entry.unwrap();
        let point = Point::new(entry.x + entry.width / 2.0, entry.y + entry.height / 2.0);
        assert!(state.secondary_click(point));
        let layout = state.layout();
        let menu = dialog_context_menu(&state, &layout).expect("menu");
        assert_eq!(menu.rows.len(), 6);
        assert!(!menu.rows[0].enabled);
        assert!(!menu.rows[3].enabled);
        assert!(menu.rows[5].enabled);
        assert!(state.apply_context_command(TextEditCommand::SelectAll, 0));
        assert_eq!(state.entry.selection(), Some((0, 5)));
        assert!(state.secondary_click(point));
        let layout = state.layout();
        let menu = dialog_context_menu(&state, &layout).unwrap();
        let row = menu
            .rows
            .iter()
            .find(|row| {
                matches!(
                    row.kind,
                    tinshell_ui::TextEditRowKind::Command(TextEditCommand::Copy)
                )
            })
            .unwrap();
        let click = Point::new(row.hit.x + 6.0, row.hit.y + row.hit.height / 2.0);
        state.pointer_move(click);
        state.click(click, 0);
        assert_eq!(clipboard.borrow().as_deref(), Some("alpha"));
        assert!(state.context_menu.is_none());

        assert!(state.secondary_click(point));
        assert!(state.apply_context_command(TextEditCommand::Delete, 0));
        assert_eq!(state.entry.text(), "");
        assert!(state.secondary_click(point));
        assert!(state.apply_context_command(TextEditCommand::Paste, 0));
        assert_eq!(state.entry.text(), "alpha");

        let mut form = fresh_state();
        form.set_clipboard(Box::new(FakeClipboard(std::rc::Rc::clone(&clipboard))));
        form.open_form(
            crate::dialog::FormPayload {
                title: "Edit".into(),
                body: None,
                fields: vec![crate::dialog::FormField {
                    key: "name".into(),
                    label: "Name".into(),
                    masked: false,
                }],
            },
            0,
        )
        .unwrap();
        let field = form.layout().form_rows[0].field;
        let field_point = Point::new(field.x + field.width / 2.0, field.y + field.height / 2.0);
        assert!(form.secondary_click(field_point));
        assert_eq!(form.context_menu.as_ref().unwrap().anchor, field_point);
    }

    #[test]
    fn glyph_clicks_toggle_eye_submit_and_cancel() {
        let mut state = fresh_state();
        state
            .open_ask(
                PromptRequest {
                    mode: crate::dialog::InputMode::Masked,
                    title: "Password".into(),
                    body: None,
                    placeholder: None,
                },
                0,
            )
            .unwrap();
        let eye = render::glyph_centre(&state, render::ID_EYE).unwrap();
        state.pointer_move(eye);
        assert_eq!(state.hovered_action, Some(render::ID_EYE));
        state.click(eye, 0);
        assert!(!state.entry_masked);
        let cancel = render::glyph_centre(&state, render::ID_CANCEL).unwrap();
        let step = state.click(cancel, 0);
        assert!(matches!(
            step,
            StateStep::Finished(crate::state::PromptOutcome::Cancelled)
        ));
    }

    #[test]
    fn choice_row_click_selects_and_scroll_moves_list() {
        let mut state = fresh_state();
        let options: Vec<String> = (0..30).map(|index| format!("option {index}")).collect();
        state
            .open_choice(
                ChoicePayload {
                    title: "Pick".into(),
                    body: None,
                    options,
                },
                0,
            )
            .unwrap();
        let layout = state.layout();
        assert!(layout.list.unwrap().height <= 320.0);
        assert!(layout.list.unwrap().height > 280.0);
        let row = layout.choice_rows[1];
        let point = tinshell_draw::Point::new(row.x + 5.0, row.y + 5.0);
        state.click(point, 0);
        assert_eq!(state.choice_selected, 1);
        let list = layout.list.unwrap();
        assert!(state.scroll(tinshell_draw::Point::new(list.x + 5.0, list.y + 5.0), 50.0));
        assert_eq!(state.choice_scroll, 50.0);
    }

    #[test]
    fn input_region_covers_card_and_menu_without_transparent_fringe() {
        use tinshell_ui::{TextEditCapabilities, TextEditMenuState};
        let mut state = fresh_state();
        state
            .open_ask(
                PromptRequest {
                    mode: crate::dialog::InputMode::Text,
                    title: "Input".into(),
                    body: None,
                    placeholder: None,
                },
                0,
            )
            .unwrap();
        state.type_text("alpha");
        state.entry.select_all();
        let layout = state.layout();
        let card_region = dialog_input_region(&state, &layout);
        assert_eq!(card_region.rects().len(), 1);
        assert!(card_region.contains(4, 4));
        assert!(!card_region.contains(layout.width as i32 + 1, 4));

        let anchor = Point::new(layout.width - 30.0, layout.height - 20.0);
        state.context_menu = Some(TextEditMenuState::new(
            anchor,
            TextEditCapabilities::from_text(true, true, true, true),
        ));
        let layout = state.layout();
        let (width, height) = dialog_surface_size(&state);
        assert!(width > layout.width || height > layout.height);
        let menu = dialog_context_menu(&state, &layout).unwrap();
        let region = dialog_input_region(&state, &layout);
        assert_eq!(region.rects().len(), 3);
        assert!(region.contains(layout.width as i32 - 2, layout.height as i32 - 2));
        assert!(region.contains(
            (menu.rect.x + menu.rect.width / 2.0).round() as i32,
            (menu.rect.y + menu.rect.height / 2.0).round() as i32
        ));
        assert!(!region.contains((width.ceil() as i32) - 1, (height.ceil() as i32) - 1));
    }

    #[test]
    fn locked_dialog_ignores_clicks_and_number_submit_stays_open_on_bad_text() {
        let mut state = fresh_state();
        state
            .open_approve(
                ApprovePayload {
                    title: None,
                    commands: vec![ApproveCommand {
                        command: "echo ok".into(),
                        justification: None,
                    }],
                    justification: None,
                    error: None,
                    cache_valid: Some(false),
                },
                0,
            )
            .unwrap();
        state.type_text("fixture-pass");
        let step = state.submit(0);
        assert!(matches!(step, StateStep::ValidatePassword { .. }));
        let confirm = render::glyph_centre(&state, render::ID_CONFIRM).unwrap();
        assert!(matches!(state.click(confirm, 0), StateStep::None));
        state.cancel(0);
        assert!(!state.entry_visible || state.validating);

        let mut number_state = fresh_state();
        number_state
            .open_ask(
                PromptRequest {
                    mode: crate::dialog::InputMode::Number,
                    title: "Number".into(),
                    body: None,
                    placeholder: None,
                },
                0,
            )
            .unwrap();
        number_state.type_text("nope");
        assert!(matches!(number_state.submit(0), StateStep::None));
        let cancel = render::glyph_centre(&number_state, render::ID_CANCEL).unwrap();
        assert!(matches!(
            number_state.click(cancel, 0),
            StateStep::Finished(crate::state::PromptOutcome::Cancelled)
        ));
    }

    #[test]
    fn entry_and_form_field_clicks_place_caret_and_drag_selection() {
        let mut state = fresh_state();
        state
            .open_ask(
                PromptRequest {
                    mode: crate::dialog::InputMode::Text,
                    title: "Input".into(),
                    body: None,
                    placeholder: None,
                },
                0,
            )
            .unwrap();
        state.entry.set_text("alpha beta");
        let layout = state.layout();
        let entry = layout.entry.unwrap();
        let y = entry.y + entry.height / 2.0;
        for target in [0usize, 4, state.entry.char_count()] {
            state.entry.set_cursor(target);
            let caret = render::entry_caret_x(&state, &layout, target).unwrap();
            let x = if target == state.entry.char_count() {
                (caret - 0.5).min(entry.right() - 2.0)
            } else {
                caret + 0.5
            };
            assert!(matches!(state.click(Point::new(x, y), 0), StateStep::None));
            assert_eq!(state.entry.cursor(), target);
            assert!(state.entry.selection().is_none());
            state.pointer_release();
        }
        state.entry.set_cursor(0);
        let start = render::entry_caret_x(&state, &layout, 1).unwrap() + 0.5;
        let end = render::entry_caret_x(&state, &layout, 6).unwrap() + 0.5;
        state.click(Point::new(start, y), 0);
        state.pointer_move(Point::new(end, y));
        assert_eq!(state.entry.selection(), Some((1, 6)));
        state.pointer_release();

        let mut masked = fresh_state();
        masked
            .open_ask(
                PromptRequest {
                    mode: crate::dialog::InputMode::Masked,
                    title: "Password".into(),
                    body: None,
                    placeholder: None,
                },
                0,
            )
            .unwrap();
        masked.type_text("secret");
        let layout = masked.layout();
        let entry = layout.entry.unwrap();
        let y = entry.y + entry.height / 2.0;
        masked.entry.set_cursor(2);
        let x = render::entry_caret_x(&masked, &layout, 4).unwrap() + 0.5;
        masked.click(Point::new(x, y), 0);
        assert_eq!(masked.entry.text(), "secret");
        assert_eq!(masked.entry.cursor(), 4);
        assert_eq!(masked.entry_display(), "******");
        masked.pointer_release();
        masked.entry.set_text("a very long masked secret value");
        let layout = masked.layout();
        let entry = layout.entry.unwrap();
        let end_x = (render::entry_caret_x(&masked, &layout, masked.entry.char_count()).unwrap()
            - 0.5)
            .min(entry.right() - 2.0);
        masked.click(Point::new(end_x, y), 0);
        assert_eq!(masked.entry.cursor(), masked.entry.char_count());
        assert!(masked.entry.text().starts_with("a very long"));
        masked.pointer_release();

        let mut form = fresh_state();
        form.open_form(
            crate::dialog::FormPayload {
                title: "Edit".into(),
                body: None,
                fields: vec![crate::dialog::FormField {
                    key: "name".into(),
                    label: "Name".into(),
                    masked: false,
                }],
            },
            0,
        )
        .unwrap();
        form.form_fields[0].input.set_text("form-name.txt");
        let layout = form.layout();
        let field = layout.form_rows[0].field;
        let y = field.y + field.height / 2.0;
        form.form_fields[0].input.set_cursor(4);
        let x = render::form_field_caret_x(&form, &layout, 0, 4).unwrap() + 0.5;
        form.click(Point::new(x, y), 0);
        assert_eq!(form.form_fields[0].input.cursor(), 4);
        form.pointer_release();
    }
}
