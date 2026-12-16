//! Dialog frontend interface and the live window-backed implementation.

use std::path::PathBuf;

use tinshell_app::{KeyModifiers, PointerKind, WindowEvent};
use tinshell_draw::Point;
use tinshell_ui::input::{Key, Modifiers};

use crate::dialog::{
    ApprovePayload, ApproveResult, ChoicePayload, ConfirmPayload, FormPayload, PromptRequest,
};
use crate::state::{DialogController, DialogState, PromptFailure, PromptOutcome};
use crate::system::{PamPasswordValidator, PasswordValidator, SudoCommandProbe, SudoProbe};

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
}

impl LivePromptBackend {
    pub fn new(home: PathBuf, password_dir: PathBuf) -> Self {
        Self::with_parts(
            DialogState::with_home(home),
            Box::new(SudoCommandProbe),
            Box::new(PamPasswordValidator::new()),
            password_dir,
        )
    }

    pub fn with_parts(
        state: DialogState,
        prober: Box<dyn SudoProbe>,
        validator: Box<dyn PasswordValidator>,
        password_dir: PathBuf,
    ) -> Self {
        Self {
            controller: DialogController::new(state, prober, validator, password_dir),
            answer: None,
            now_ms: 0,
            focused: false,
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
        self.controller.state().next_deadline_ms()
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
                        self.controller.state_mut().pointer_move(point);
                        true
                    }
                    PointerKind::Leave => {
                        self.controller.state_mut().pointer_leave();
                        true
                    }
                    PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                        self.controller.state_mut().pointer_move(point);
                        let result = self.controller.click(point, now_ms);
                        self.record(result)
                    }
                    PointerKind::Axis { dy, .. } if *dy != 0.0 => {
                        self.controller.state_mut().pointer_move(point);
                        let _ = self.controller.scroll(point, *dy);
                        true
                    }
                    _ => false,
                }
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                use tinshell_app::TouchPhase;
                let point = Point::new(*x, *y);
                match phase {
                    TouchPhase::Down => {
                        self.controller.state_mut().pointer_move(point);
                        true
                    }
                    TouchPhase::Up => {
                        let result = self.controller.click(point, now_ms);
                        self.record(result)
                    }
                    TouchPhase::Cancel => {
                        self.controller.state_mut().pointer_leave();
                        true
                    }
                    TouchPhase::Motion => false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::{ApproveCommand, ConfirmPayload, InputMode, PromptRequest};
    use crate::render::{ID_CONFIRM, glyph_centre};
    use crate::system::{SudoProbe, ValidationResult};
    use std::cell::RefCell;
    use std::rc::Rc;
    use tinshell_app::{PointerKind, WindowEvent, WindowId};

    struct Probe {
        result: bool,
        calls: Rc<RefCell<usize>>,
    }
    impl SudoProbe for Probe {
        fn cache_valid(&mut self) -> bool {
            *self.calls.borrow_mut() += 1;
            self.result
        }
    }

    struct Validator;
    impl PasswordValidator for Validator {
        fn validate(&mut self, _password: &str) -> ValidationResult {
            ValidationResult::failure("Authentication failure")
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-promptd-backend-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn key(keysym: Option<u32>, utf8: Option<&str>) -> WindowEvent {
        WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym,
            utf8: utf8.map(ToString::to_string),
            pressed: true,
            modifiers: KeyModifiers::default(),
        }
    }

    #[test]
    fn keysym_and_utf8_map_to_dialog_keys() {
        assert_eq!(map_key(Some(0xff0d), Some("\r")), Some(Key::Enter));
        assert_eq!(map_key(Some(0xff1b), None), Some(Key::Escape));
        assert_eq!(map_key(Some(0xff51), None), Some(Key::Left));
        assert_eq!(
            map_key(Some(u32::from('a')), Some("é")),
            Some(Key::Character('é'))
        );
        assert_eq!(map_key(None, Some("x")), Some(Key::Character('x')));
        assert_eq!(map_key(None, Some("\t")), Some(Key::Tab));
        assert_eq!(map_key(None, Some("\u{7f}")), Some(Key::Backspace));
        assert_eq!(map_key(None, None), None);
    }

    #[test]
    fn live_backend_applies_utf8_and_edit_keys_until_answer() {
        let dir = temp_dir("keys");
        let mut backend = LivePromptBackend::with_parts(
            DialogState::with_home(dir.clone()),
            Box::new(Probe {
                result: false,
                calls: Rc::new(RefCell::new(0)),
            }),
            Box::new(Validator),
            dir.clone(),
        );
        let step = backend
            .ask(PromptRequest {
                mode: InputMode::Masked,
                title: "Password".into(),
                body: None,
                placeholder: None,
            })
            .unwrap();
        assert_eq!(step, BackendStep::Pending);
        assert!(backend.handle_window_event(&key(None, Some("é")), 10));
        assert!(backend.handle_window_event(&key(Some(u32::from('x')), None), 11));
        assert_eq!(backend.window_state().unwrap().entry.text(), "éx");
        assert!(backend.handle_window_event(&key(Some(0xff08), None), 12));
        assert_eq!(backend.window_state().unwrap().entry.text(), "é");
        assert!(backend.handle_window_event(&key(Some(0xff0d), Some("\r")), 13));
        assert_eq!(
            backend.take_answer(),
            Some(Ok(PromptAnswer::Text("é".to_string())))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn live_backend_routes_pointer_click_to_confirm_dialog() {
        let dir = temp_dir("pointer");
        let mut backend = LivePromptBackend::with_parts(
            DialogState::with_home(dir.clone()),
            Box::new(Probe {
                result: false,
                calls: Rc::new(RefCell::new(0)),
            }),
            Box::new(Validator),
            dir.clone(),
        );
        assert_eq!(
            backend
                .confirm(ConfirmPayload {
                    title: "Go?".into(),
                    body: None,
                    ok_label: Some("Yes".into()),
                    cancel_label: None,
                })
                .unwrap(),
            BackendStep::Pending
        );
        let point = glyph_centre(backend.window_state().unwrap(), ID_CONFIRM).unwrap();
        assert!(backend.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Press(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: point.x,
                y: point.y,
            },
            20,
        ));
        assert_eq!(backend.take_answer(), Some(Ok(PromptAnswer::Confirmed)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn live_backend_cache_watch_advances_through_tick_deadline() {
        let dir = temp_dir("watch");
        let calls = Rc::new(RefCell::new(0));
        let mut backend = LivePromptBackend::with_parts(
            DialogState::with_home(dir.clone()),
            Box::new(Probe {
                result: true,
                calls: Rc::clone(&calls),
            }),
            Box::new(Validator),
            dir.clone(),
        );
        let payload = ApprovePayload {
            title: None,
            commands: vec![ApproveCommand {
                command: "echo ok".into(),
                justification: None,
            }],
            justification: None,
            error: Some("Previous attempt failed".into()),
            cache_valid: None,
        };
        assert_eq!(backend.approve(payload).unwrap(), BackendStep::Pending);
        assert_eq!(*calls.borrow(), 1);
        assert_eq!(backend.next_deadline_ms(), Some(20_000));
        backend.tick(20_000).unwrap();
        assert_eq!(*calls.borrow(), 2);
        assert!(backend.window_state().unwrap().cache_mode);
        assert_eq!(backend.next_deadline_ms(), Some(40_000));
        assert!(backend.window_state().unwrap().approve_error.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
