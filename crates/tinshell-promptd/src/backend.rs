//! Dialog frontend interface and the live window-backed implementation.

use std::path::PathBuf;

use tinshell_app::{AxisSource, KeyModifiers, PointerKind, WindowEvent};
use tinshell_draw::Point;
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::scroll::ScrollSource;

use crate::dialog::{
    ApprovePayload, ApproveResult, ChoicePayload, ConfirmPayload, FormPayload, PromptRequest,
};
use crate::state::{DialogController, DialogState, PromptFailure, PromptOutcome};
use crate::worker::{BackgroundDispatcher, SystemDispatcher};

const PRIMARY_POINTER_BUTTON: u32 = 0x110;

/// Final output of one dialog command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptAnswer {
    Text(String),
    Confirmed,
    Choice(String),
    Form(Vec<(String, String)>),
    Approved(ApproveResult),
}

/// Immediate result of starting or advancing a prompt backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendStep {
    Ready(PromptAnswer),
    Pending,
}

/// Dialog frontend used by the promptd command layer. A backend may answer
/// immediately or hold the dialog open and deliver its answer later.
pub trait PromptBackend {
    fn ask(&mut self, request: PromptRequest) -> Result<BackendStep, PromptFailure>;
    fn approve(&mut self, payload: ApprovePayload) -> Result<BackendStep, PromptFailure>;
    fn confirm(&mut self, payload: ConfirmPayload) -> Result<BackendStep, PromptFailure>;
    fn choice(&mut self, payload: ChoicePayload) -> Result<BackendStep, PromptFailure>;
    fn form(&mut self, payload: FormPayload) -> Result<BackendStep, PromptFailure>;
    fn cancel(&mut self);

    fn take_answer(&mut self) -> Option<Result<PromptAnswer, PromptFailure>> {
        None
    }

    fn tick(&mut self, _now_ms: u64) -> Result<(), PromptFailure> {
        Ok(())
    }

    fn next_deadline_ms(&self) -> Option<u64> {
        None
    }

    fn note_rendered(&mut self) {}

    fn set_now_ms(&mut self, _now_ms: u64) {}

    fn handle_window_event(&mut self, _event: &WindowEvent, _now_ms: u64) -> bool {
        false
    }

    fn window_state(&self) -> Option<&DialogState> {
        None
    }

    fn window_state_mut(&mut self) -> Option<&mut DialogState> {
        None
    }
}

/// Placeholder frontend used when no dialog window is attached.
#[derive(Debug, Default)]
pub struct UnavailableBackend;

impl UnavailableBackend {
    fn unavailable() -> PromptFailure {
        PromptFailure::Unavailable("prompt frontend is not attached".to_string())
    }
}

impl PromptBackend for UnavailableBackend {
    fn ask(&mut self, _request: PromptRequest) -> Result<BackendStep, PromptFailure> {
        Err(Self::unavailable())
    }

    fn approve(&mut self, _payload: ApprovePayload) -> Result<BackendStep, PromptFailure> {
        Err(Self::unavailable())
    }

    fn confirm(&mut self, _payload: ConfirmPayload) -> Result<BackendStep, PromptFailure> {
        Err(Self::unavailable())
    }

    fn choice(&mut self, _payload: ChoicePayload) -> Result<BackendStep, PromptFailure> {
        Err(Self::unavailable())
    }

    fn form(&mut self, _payload: FormPayload) -> Result<BackendStep, PromptFailure> {
        Err(Self::unavailable())
    }

    fn cancel(&mut self) {}
}

/// Map a key keysym and UTF-8 text into the dialog key identity.
pub fn map_key(keysym: Option<u32>, utf8: Option<&str>) -> Option<Key> {
    match keysym.and_then(Key::from_keysym) {
        Some(Key::Character(keysym_char)) => {
            if let Some(text) = utf8
                && !text.is_empty()
            {
                let mut chars = text.chars();
                if let (Some(ch), None) = (chars.next(), chars.next())
                    && !ch.is_control()
                {
                    return Some(Key::Character(ch));
                }
            }
            Some(Key::Character(keysym_char))
        }
        Some(key) => Some(key),
        None => {
            let text = utf8?;
            let ch = text.chars().next()?;
            match ch {
                '\r' => Some(Key::Enter),
                '\t' => Some(Key::Tab),
                '\u{8}' | '\u{7f}' => Some(Key::Backspace),
                '\u{1b}' => Some(Key::Escape),
                other if !other.is_control() => Some(Key::Character(other)),
                _ => None,
            }
        }
    }
}

/// Map runtime key modifiers into UI modifiers.
pub fn map_modifiers(modifiers: &KeyModifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
    }
}

fn map_axis_source(source: AxisSource) -> ScrollSource {
    match source {
        AxisSource::Wheel => ScrollSource::Wheel,
        AxisSource::Finger => ScrollSource::Finger,
        AxisSource::Continuous => ScrollSource::Continuous,
        AxisSource::Unknown => ScrollSource::Unknown,
    }
}

fn outcome_answer(outcome: PromptOutcome) -> Result<PromptAnswer, PromptFailure> {
    match outcome {
        PromptOutcome::Text(text) => Ok(PromptAnswer::Text(text)),
        PromptOutcome::Confirmed => Ok(PromptAnswer::Confirmed),
        PromptOutcome::Choice(option) => Ok(PromptAnswer::Choice(option)),
        PromptOutcome::Form(values) => Ok(PromptAnswer::Form(values)),
        PromptOutcome::Approve(result) => Ok(PromptAnswer::Approved(result)),
        PromptOutcome::Cancelled => Err(PromptFailure::Cancelled),
    }
}

/// Live dialog frontend backed by the shared dialog state and controller.
pub struct LivePromptBackend {
    controller: DialogController,
    answer: Option<Result<PromptAnswer, PromptFailure>>,
    now_ms: u64,
    focused: bool,
    rendered_fingerprint: Option<u64>,
}

impl LivePromptBackend {
    pub fn new(home: PathBuf, password_dir: PathBuf) -> Self {
        Self::with_dispatcher(
            DialogState::with_home(home),
            Box::new(BackgroundDispatcher::new()),
            password_dir,
        )
    }

    pub fn with_dispatcher(
        state: DialogState,
        dispatcher: Box<dyn SystemDispatcher>,
        password_dir: PathBuf,
    ) -> Self {
        Self {
            controller: DialogController::new(state, dispatcher, password_dir),
            answer: None,
            now_ms: 0,
            focused: false,
            rendered_fingerprint: None,
        }
    }

    fn collect_outcome(&mut self) {
        if self.answer.is_some() {
            return;
        }
        if let Some(outcome) = self.controller.take_outcome() {
            self.answer = Some(outcome_answer(outcome));
        }
    }

    fn started(&mut self) -> Result<BackendStep, PromptFailure> {
        self.collect_outcome();
        if let Some(answer) = self.answer.take() {
            return answer.map(BackendStep::Ready);
        }
        Ok(BackendStep::Pending)
    }

    fn record(&mut self, result: Result<(), PromptFailure>) -> bool {
        if let Err(error) = result {
            self.answer = Some(Err(error));
        }
        self.collect_outcome();
        true
    }

    pub fn controller(&self) -> &DialogController {
        &self.controller
    }

    pub fn controller_mut(&mut self) -> &mut DialogController {
        &mut self.controller
    }

    pub fn focused(&self) -> bool {
        self.focused
    }
}

impl PromptBackend for LivePromptBackend {
    fn ask(&mut self, request: PromptRequest) -> Result<BackendStep, PromptFailure> {
        self.controller.open_ask(request, self.now_ms)?;
        self.started()
    }

    fn approve(&mut self, payload: ApprovePayload) -> Result<BackendStep, PromptFailure> {
        self.controller.open_approve(payload, self.now_ms)?;
        self.started()
    }

    fn confirm(&mut self, payload: ConfirmPayload) -> Result<BackendStep, PromptFailure> {
        self.controller.open_confirm(payload, self.now_ms)?;
        self.started()
    }

    fn choice(&mut self, payload: ChoicePayload) -> Result<BackendStep, PromptFailure> {
        self.controller.open_choice(payload, self.now_ms)?;
        self.started()
    }

    fn form(&mut self, payload: FormPayload) -> Result<BackendStep, PromptFailure> {
        self.controller.open_form(payload, self.now_ms)?;
        self.started()
    }

    fn cancel(&mut self) {
        let result = self.controller.cancel(self.now_ms);
        self.record(result);
    }

    fn take_answer(&mut self) -> Option<Result<PromptAnswer, PromptFailure>> {
        self.answer.take()
    }

    fn tick(&mut self, now_ms: u64) -> Result<(), PromptFailure> {
        self.now_ms = now_ms;
        let result = self.controller.tick(now_ms);
        if let Err(error) = &result {
            self.answer = Some(Err(error.clone()));
        }
        self.collect_outcome();
        result
    }

    fn next_deadline_ms(&self) -> Option<u64> {
        let deadline = self.controller.next_deadline_ms(self.now_ms);
        let state = self.controller.state();
        if state.visible
            && self.rendered_fingerprint != Some(crate::render::visual_fingerprint(state))
        {
            return Some(0);
        }
        deadline
    }

    fn note_rendered(&mut self) {
        self.rendered_fingerprint =
            Some(crate::render::visual_fingerprint(self.controller.state()));
    }

    fn set_now_ms(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    fn window_state(&self) -> Option<&DialogState> {
        Some(self.controller.state())
    }

    fn window_state_mut(&mut self) -> Option<&mut DialogState> {
        Some(self.controller.state_mut())
    }

    fn handle_window_event(&mut self, event: &WindowEvent, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        match event {
            WindowEvent::Close(_) => {
                let result = self.controller.cancel(now_ms);
                self.record(result)
            }
            WindowEvent::Focus { focused, .. } => {
                self.focused = *focused;
                true
            }
            WindowEvent::Configure { .. } => false,
            WindowEvent::Key {
                keysym,
                utf8,
                pressed,
                modifiers,
                ..
            } => {
                if !*pressed {
                    return false;
                }
                self.controller.state_mut().cancel_choice_flick();
                let mapped = map_modifiers(modifiers);
                let plain = !mapped.ctrl && !mapped.alt && !mapped.super_key;
                if plain
                    && let Some(text) = utf8.as_deref()
                    && text.chars().count() > 1
                    && text.chars().all(|ch| !ch.is_control())
                {
                    let _ = self.controller.state_mut().type_text(text);
                    self.collect_outcome();
                    return true;
                }
                let Some(key) = map_key(*keysym, utf8.as_deref()) else {
                    return false;
                };
                let result = self.controller.key(key, mapped, now_ms);
                self.record(result)
            }
            WindowEvent::Pointer { kind, x, y, .. } => {
                let point = Point::new(*x, *y);
                match kind {
                    PointerKind::Enter | PointerKind::Motion => {
                        let state = self.controller.state_mut();
                        state.pointer_move(point);
                        true
                    }
                    PointerKind::Leave => {
                        self.controller.state_mut().pointer_leave();
                        true
                    }
                    PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                        self.controller.state_mut().cancel_choice_flick();
                        self.controller.state_mut().pointer_move(point);
                        let result = self.controller.click(point, now_ms);
                        self.record(result)
                    }
                    PointerKind::Press(button) if *button == 0x111 || *button == 3 => {
                        self.controller.state_mut().cancel_choice_flick();
                        self.controller.state_mut().pointer_move(point);
                        self.controller.state_mut().secondary_click(point)
                    }
                    PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => {
                        self.controller.state_mut().pointer_release();
                        false
                    }
                    PointerKind::Axis { dy, .. } if *dy != 0.0 => {
                        self.controller.state_mut().pointer_move(point);
                        let _ = self.controller.state_mut().flick_scroll(
                            point,
                            0.0,
                            *dy,
                            ScrollSource::Wheel,
                            false,
                            now_ms,
                        );
                        true
                    }
                    PointerKind::ScrollAxis {
                        dx,
                        dy,
                        source,
                        stop,
                        timestamp_ms,
                    } => {
                        self.controller.state_mut().pointer_move(point);
                        self.controller.state_mut().flick_scroll(
                            point,
                            *dx,
                            *dy,
                            map_axis_source(*source),
                            *stop,
                            *timestamp_ms,
                        )
                    }
                    _ => false,
                }
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                use tinshell_app::TouchPhase;
                let point = Point::new(*x, *y);
                match phase {
                    TouchPhase::Down => {
                        self.controller.state_mut().cancel_choice_flick();
                        self.controller.state_mut().pointer_move(point);
                        true
                    }
                    TouchPhase::Up => {
                        let result = self.controller.click(point, now_ms);
                        self.controller.state_mut().pointer_release();
                        self.record(result)
                    }
                    TouchPhase::Cancel => {
                        self.controller.state_mut().pointer_leave();
                        true
                    }
                    TouchPhase::Motion => false,
                }
            }
            _ => false,
        }
    }
}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
