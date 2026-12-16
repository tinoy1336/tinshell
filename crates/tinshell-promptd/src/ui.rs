//! Pointer and scroll routing for prompt dialog frames.

use tinshell_draw::Point;
use tinshell_ui::HitMap;

use crate::render::{
    DialogLayout, ID_CANCEL, ID_CHOICE_BASE, ID_CONFIRM, ID_ENTRY, ID_EYE, ID_FIELD_BASE, ID_LIST,
    dialog_layout,
};
use crate::state::{DialogState, FocusTarget, StateStep};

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
    }

    /// Route a click at a logical point.
    pub fn click(&mut self, point: Point, now_ms: u64) -> StateStep {
        if !self.visible || self.validating || self.locked {
            return StateStep::None;
        }
        let layout = self.layout();
        let Some(id) = layout.hit_map().hit(point) else {
            return StateStep::None;
        };
        match id.0 {
            ID_EYE => {
                self.toggle_eye();
                StateStep::None
            }
            ID_CANCEL => self.cancel(now_ms),
            ID_CONFIRM => self.submit(now_ms),
            ID_ENTRY => {
                self.focus = FocusTarget::Entry;
                StateStep::None
            }
            ID_LIST => StateStep::None,
            value if (ID_FIELD_BASE..ID_FIELD_BASE + 1000).contains(&value) => {
                let index = (value - ID_FIELD_BASE) as usize;
                if index < self.form_fields.len() {
                    self.focus = FocusTarget::FormField(index);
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
        let max_scroll = (layout.list_content - list.height).max(0.0);
        let next = (self.choice_scroll + dy).clamp(0.0, max_scroll);
        let changed = (next - self.choice_scroll).abs() > f64::EPSILON;
        self.choice_scroll = next;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::{ApproveCommand, ApprovePayload, ChoicePayload, PromptRequest};
    use crate::{render, state::DialogState};

    fn fresh_state() -> DialogState {
        DialogState::with_home(std::path::PathBuf::from("/tmp"))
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
}
