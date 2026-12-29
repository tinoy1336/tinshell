use super::*;
use crate::system::{PasswordValidator, SudoProbe};
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use tinshell_app::base64;

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn scratch() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir =
        std::env::temp_dir().join(format!("tinshell-promptd-state-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ask(mode: InputMode, placeholder: Option<&str>) -> PromptRequest {
    PromptRequest {
        mode,
        title: "Input".into(),
        body: Some("Body".into()),
        placeholder: placeholder.map(ToString::to_string),
    }
}

fn approve(cache: Option<bool>) -> ApprovePayload {
    ApprovePayload {
        title: None,
        commands: vec![ApproveCommand {
            command: "echo ok".into(),
            justification: Some("test".into()),
        }],
        justification: Some("Run test".into()),
        error: None,
        cache_valid: cache,
    }
}

#[derive(Clone)]
struct FakeProbe {
    result: Rc<RefCell<bool>>,
    calls: Rc<RefCell<usize>>,
}

impl FakeProbe {
    fn new(result: bool) -> Self {
        Self {
            result: Rc::new(RefCell::new(result)),
            calls: Rc::new(RefCell::new(0)),
        }
    }
}

impl SudoProbe for FakeProbe {
    fn cache_valid(&mut self) -> bool {
        *self.calls.borrow_mut() += 1;
        *self.result.borrow()
    }
}

#[derive(Clone)]
struct FakeValidator {
    results: Rc<RefCell<Vec<ValidationResult>>>,
    seen: Rc<RefCell<Vec<String>>>,
}

impl FakeValidator {
    fn ok() -> Self {
        Self::sequence(vec![ValidationResult::success()])
    }
    fn sequence(results: Vec<ValidationResult>) -> Self {
        Self {
            results: Rc::new(RefCell::new(results)),
            seen: Rc::new(RefCell::new(Vec::new())),
        }
    }
}

impl PasswordValidator for FakeValidator {
    fn validate(&mut self, password: &str) -> ValidationResult {
        self.seen.borrow_mut().push(password.to_string());
        let mut results = self.results.borrow_mut();
        if results.len() > 1 {
            results.remove(0)
        } else {
            results
                .first()
                .cloned()
                .unwrap_or_else(|| ValidationResult::failure("Authentication failure"))
        }
    }
}

struct InlineDispatcher {
    prober: Box<dyn SudoProbe>,
    validator: Box<dyn PasswordValidator>,
    results: Vec<WorkerResult>,
}

impl SystemDispatcher for InlineDispatcher {
    fn probe_cache(&mut self, seq: u64, id: u64, purpose: CacheProbePurpose) {
        let valid = self.prober.cache_valid();
        self.results.push(WorkerResult::Probed {
            seq,
            id,
            purpose,
            valid,
        });
    }

    fn validate_password(&mut self, seq: u64, id: u64, password: String) {
        let result = self.validator.validate(&password);
        self.results
            .push(WorkerResult::Validated { seq, id, result });
    }

    fn try_results(&mut self) -> Vec<WorkerResult> {
        std::mem::take(&mut self.results)
    }
}

fn controller(
    home: PathBuf,
    probe: FakeProbe,
    validator: FakeValidator,
) -> (DialogController, PathBuf) {
    let dir = scratch();
    (
        DialogController::new(
            DialogState::with_home(home),
            Box::new(InlineDispatcher {
                prober: Box::new(probe),
                validator: Box::new(validator),
                results: Vec::new(),
            }),
            dir.clone(),
        ),
        dir,
    )
}

#[test]
fn ask_modes_validate_submit_and_mask() {
    let (mut ctrl, dir) = controller(
        PathBuf::from("/tmp"),
        FakeProbe::new(false),
        FakeValidator::ok(),
    );
    ctrl.open_ask(ask(InputMode::Masked, None), 0).unwrap();
    assert!(ctrl.state().entry_masked);
    assert!(ctrl.state().eye_visible);
    ctrl.state_mut().type_text("fixture-pass");
    assert_eq!(ctrl.state().entry_display(), "************");
    ctrl.state_mut().toggle_eye();
    assert_eq!(ctrl.state().entry_display(), "fixture-pass");
    ctrl.submit(0).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Text("fixture-pass".into()))
    );

    ctrl.open_ask(ask(InputMode::Number, None), 10).unwrap();
    ctrl.state_mut().type_text("abc");
    ctrl.submit(10).unwrap();
    assert_eq!(ctrl.take_outcome(), None);
    ctrl.state_mut().entry.set_text("12.5");
    ctrl.submit(10).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Text("12.5".into()))
    );
    ctrl.open_ask(ask(InputMode::Number, None), 20).unwrap();
    ctrl.submit(20).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Text(String::new()))
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn path_placeholder_seeds_text_mode_only() {
    let root = scratch();
    let (mut ctrl, dir) = controller(root.clone(), FakeProbe::new(false), FakeValidator::ok());
    ctrl.open_ask(ask(InputMode::Text, Some("/tmp/demo")), 0)
        .unwrap();
    assert_eq!(ctrl.state().entry.text(), "/tmp/demo");
    ctrl.cancel(0).unwrap();
    assert_eq!(ctrl.take_outcome(), Some(PromptOutcome::Cancelled));
    ctrl.open_ask(ask(InputMode::Masked, Some("/tmp/demo")), 0)
        .unwrap();
    assert_eq!(ctrl.state().entry.text(), "");
    ctrl.cancel(0).unwrap();
    ctrl.open_ask(ask(InputMode::Number, Some("/tmp/demo")), 0)
        .unwrap();
    assert_eq!(ctrl.state().entry.text(), "");
    ctrl.cancel(0).unwrap();
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn approve_payload_error_is_kept_and_cleared_between_dialogs() {
    let mut state = DialogState::with_home(PathBuf::from("/tmp"));
    let mut payload = approve(Some(false));
    payload.error = Some("Previous approval failed".into());
    state.open_approve(payload, 0).unwrap();
    assert_eq!(
        state.approve_error.as_deref(),
        Some("Previous approval failed")
    );
    state.cancel(0);
    assert!(state.approve_error.is_none());
    state
        .open_confirm(
            ConfirmPayload {
                title: "Next".into(),
                body: None,
                ok_label: None,
                cancel_label: None,
            },
            10,
        )
        .unwrap();
    assert!(state.approve_error.is_none());
}

#[test]
fn confirm_choice_and_form_return_expected_outcomes() {
    let (mut ctrl, dir) = controller(
        PathBuf::from("/tmp"),
        FakeProbe::new(false),
        FakeValidator::ok(),
    );
    ctrl.open_confirm(
        ConfirmPayload {
            title: "Continue?".into(),
            body: None,
            ok_label: Some("Yes".into()),
            cancel_label: Some("No".into()),
        },
        0,
    )
    .unwrap();
    ctrl.submit(0).unwrap();
    assert_eq!(ctrl.take_outcome(), Some(PromptOutcome::Confirmed));

    ctrl.open_choice(
        ChoicePayload {
            title: "Pick".into(),
            body: None,
            options: vec!["one".into(), "two".into()],
        },
        0,
    )
    .unwrap();
    ctrl.state_mut().select_choice(1);
    ctrl.submit(0).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Choice("two".into()))
    );

    ctrl.open_form(
        FormPayload {
            title: "Details".into(),
            body: Some("Fill".into()),
            fields: vec![
                crate::dialog::FormField {
                    key: "name".into(),
                    label: "Name".into(),
                    masked: false,
                },
                crate::dialog::FormField {
                    key: "secret".into(),
                    label: "Secret".into(),
                    masked: true,
                },
            ],
        },
        0,
    )
    .unwrap();
    ctrl.state_mut().type_text("Ada");
    ctrl.key(Key::Tab, Modifiers::default(), 0).unwrap();
    ctrl.state_mut().type_text("fixture-pass");
    assert_eq!(ctrl.state().field_display(1), "************");
    ctrl.submit(0).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Form(vec![
            ("name".into(), "Ada".into()),
            ("secret".into(), "fixture-pass".into())
        ]))
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn busy_rejects_a_second_prompt_and_cancel_is_deny_for_approve() {
    let (mut ctrl, dir) = controller(
        PathBuf::from("/tmp"),
        FakeProbe::new(false),
        FakeValidator::ok(),
    );
    ctrl.open_ask(ask(InputMode::Text, None), 0).unwrap();
    assert_eq!(
        ctrl.open_confirm(
            ConfirmPayload {
                title: "x".into(),
                body: None,
                ok_label: None,
                cancel_label: None,
            },
            0
        ),
        Err(PromptFailure::Busy)
    );
    ctrl.cancel(0).unwrap();
    assert_eq!(ctrl.take_outcome(), Some(PromptOutcome::Cancelled));
    ctrl.state_mut()
        .open_approve(approve(Some(true)), 0)
        .unwrap();
    ctrl.cancel(0).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Approve(ApproveResult::Deny))
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cache_valid_trusted_approval_commits_without_password() {
    let (mut ctrl, dir) = controller(
        PathBuf::from("/tmp"),
        FakeProbe::new(false),
        FakeValidator::ok(),
    );
    ctrl.open_approve(approve(Some(true)), 0).unwrap();
    assert!(ctrl.state().cache_mode);
    assert!(!ctrl.state().entry_visible);
    assert_eq!(
        ctrl.state().note.as_ref().map(|line| line.text.as_str()),
        Some(CACHE_NOTE)
    );
    assert_eq!(ctrl.state().cache_watch_deadline(), None);
    ctrl.submit(0).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Approve(ApproveResult::Approve {
            password_file: None
        }))
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cache_invalid_uses_password_and_writes_private_file() {
    let (mut ctrl, dir) = controller(
        PathBuf::from("/tmp"),
        FakeProbe::new(false),
        FakeValidator::ok(),
    );
    ctrl.open_approve(approve(Some(false)), 0).unwrap();
    assert!(!ctrl.state().cache_mode);
    assert!(ctrl.state().entry_visible);
    ctrl.submit(0).unwrap();
    assert_eq!(ctrl.take_outcome(), None);
    ctrl.state_mut().type_text("fixture-pass");
    ctrl.submit(0).unwrap();
    let Some(PromptOutcome::Approve(ApproveResult::Approve {
        password_file: Some(path),
    })) = ctrl.take_outcome()
    else {
        panic!("expected approve with password file");
    };
    let path = PathBuf::from(path);
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"fixture-pass\n");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir_all(dir);
}

use std::os::unix::fs::PermissionsExt;

#[test]
fn wrong_password_retries_red_then_fails_on_third_attempt() {
    let validator = FakeValidator::sequence(vec![
        ValidationResult::failure("Authentication failure"),
        ValidationResult::failure("Authentication failure"),
        ValidationResult::failure("Authentication failure"),
    ]);
    let (mut ctrl, dir) = controller(PathBuf::from("/tmp"), FakeProbe::new(false), validator);
    ctrl.open_approve(approve(Some(false)), 0).unwrap();
    ctrl.state_mut().type_text("fixture-pass");
    ctrl.submit(10).unwrap();
    assert_eq!(ctrl.take_outcome(), None);
    assert!(ctrl.state().entry_red_error);
    assert_eq!(ctrl.state().attempts, 1);
    ctrl.state_mut().insert_char('x');
    assert!(!ctrl.state().entry_red_error);
    ctrl.submit(20).unwrap();
    assert_eq!(ctrl.state().attempts, 2);
    assert_eq!(ctrl.take_outcome(), None);
    ctrl.submit(30).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Approve(ApproveResult::AuthFailed {
            error: "Authentication failure".into(),
            attempts: 3
        }))
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn validation_locks_input_and_times_out_at_eight_seconds() {
    let mut state = DialogState::with_home(PathBuf::from("/tmp"));
    state.open_approve(approve(Some(false)), 0).unwrap();
    state.type_text("fixture-pass");
    let step = state.submit(100);
    assert!(matches!(step, StateStep::ValidatePassword { .. }));
    assert!(state.validating);
    assert!(state.locked);
    assert!(state.spinner_visible);
    assert!(!state.insert_char('x'));
    assert!(matches!(state.cancel(100), StateStep::None));
    assert_eq!(
        state.key(Key::Escape, Modifiers::default(), 100),
        StateStep::None
    );
    assert_eq!(state.tick(8099), StateStep::None);
    let step = state.tick(8100);
    assert!(matches!(step, StateStep::None));
    assert!(!state.validating);
    assert!(state.entry_red_error);
    assert_eq!(state.attempts, 1);
    assert_eq!(state.last_error.as_deref(), Some(VALIDATION_TIMEOUT_ERROR));
}

#[test]
fn validation_spinner_rotates_on_frame_deadline_and_eases_to_stop() {
    let mut state = DialogState::with_home(PathBuf::from("/tmp"));
    state.open_approve(approve(Some(false)), 0).unwrap();
    state.type_text("fixture-pass");
    let step = state.submit(100);
    let StateStep::ValidatePassword { id, .. } = step else {
        panic!("expected validation step");
    };
    assert!(state.validating);
    assert_eq!(state.next_deadline_ms(100), Some(116));
    state.tick(116);
    let first = state.spinner_angle();
    assert!(first > 0.0);
    assert_eq!(state.next_deadline_ms(116), Some(132));
    state.tick(132);
    let second = state.spinner_angle();
    assert!(second > first);
    let _ = state.finish_validation(id, ValidationResult::failure("denied"), 132);
    assert!(!state.validating);
    assert!(!state.spinner_visible);
    let mut now = 132;
    let mut previous = second;
    while let Some(deadline) = state.next_deadline_ms(now) {
        assert!(deadline > now);
        now = deadline;
        state.tick(now);
        let angle = state.spinner_angle();
        assert!(angle <= previous + 1e-9);
        previous = angle;
        assert!(now <= 132 + SPINNER_EASE_BACK_MS);
    }
    assert_eq!(now, 132 + SPINNER_EASE_BACK_MS);
    assert!(previous.abs() < 1e-9);
    assert_eq!(state.next_deadline_ms(now), None);
}

#[test]
fn absent_cache_valid_uses_local_probe_and_watch() {
    let probe = FakeProbe::new(false);
    let (mut ctrl, dir) = controller(PathBuf::from("/tmp"), probe.clone(), FakeValidator::ok());
    ctrl.open_approve(approve(None), 0).unwrap();
    assert_eq!(*probe.calls.borrow(), 1);
    assert!(!ctrl.state().cache_mode);
    assert!(ctrl.state().entry_visible);
    ctrl.cancel(0).unwrap();
    assert_eq!(
        ctrl.take_outcome(),
        Some(PromptOutcome::Approve(ApproveResult::Deny))
    );

    *probe.result.borrow_mut() = true;
    ctrl.open_approve(approve(None), 1000).unwrap();
    assert_eq!(*probe.calls.borrow(), 2);
    assert!(ctrl.state().cache_mode);
    assert_eq!(ctrl.state().cache_watch_deadline(), Some(21000));

    *probe.result.borrow_mut() = false;
    ctrl.tick(21000).unwrap();
    assert_eq!(*probe.calls.borrow(), 3);
    assert!(!ctrl.state().cache_mode);
    assert!(ctrl.state().entry_visible);
    let note = ctrl.state().note.clone().unwrap();
    assert_eq!(note.text, CACHE_EXPIRED_NOTE);
    assert!(note.warn);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cache_watch_reprobes_before_approval_and_expires_to_password() {
    let probe = FakeProbe::new(true);
    let (mut ctrl, dir) = controller(PathBuf::from("/tmp"), probe.clone(), FakeValidator::ok());
    ctrl.open_approve(approve(None), 0).unwrap();
    assert!(ctrl.state().cache_mode);
    *probe.result.borrow_mut() = false;
    ctrl.submit(100).unwrap();
    assert_eq!(ctrl.take_outcome(), None);
    assert!(!ctrl.state().cache_mode);
    assert!(ctrl.state().entry_visible);
    assert!(ctrl.state().note.as_ref().unwrap().warn);
    assert_eq!(ctrl.state().note.as_ref().unwrap().text, CACHE_EXPIRED_NOTE);
    assert_eq!(*probe.calls.borrow(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cache_recheck_locks_dialog_and_blocks_escape() {
    let mut state = DialogState::with_home(PathBuf::from("/tmp"));
    let step = state.open_approve(approve(None), 0).unwrap();
    let StateStep::ProbeCache { id, purpose } = step else {
        panic!("expected initial cache probe");
    };
    state.finish_cache_probe(id, purpose, true, 0);
    assert!(state.cache_mode);
    let step = state.submit(100);
    let StateStep::ProbeCache { id, purpose } = step else {
        panic!("expected submit cache probe");
    };
    assert_eq!(purpose, CacheProbePurpose::Submit);
    assert!(state.validating);
    assert!(state.locked);
    assert!(state.spinner_visible);
    assert_eq!(
        state.key(Key::Escape, Modifiers::default(), 100),
        StateStep::None
    );
    assert_eq!(state.cancel(100), StateStep::None);
    assert_eq!(
        state.finish_cache_probe(id, purpose, true, 100),
        StateStep::Finished(PromptOutcome::Approve(ApproveResult::Approve {
            password_file: None
        }))
    );
}

#[test]
fn initial_probe_timeout_opens_password_mode() {
    let mut state = DialogState::with_home(PathBuf::from("/tmp"));
    let step = state.open_approve(approve(None), 0).unwrap();
    assert!(matches!(
        step,
        StateStep::ProbeCache {
            purpose: CacheProbePurpose::Initial,
            ..
        }
    ));
    assert!(!state.visible);
    assert!(state.is_busy());
    assert_eq!(state.cancel(100), StateStep::None);
    assert!(!state.visible);
    state.tick(8000);
    assert!(state.visible);
    assert!(state.entry_visible);
    assert!(!state.cache_mode);
}

#[test]
fn validation_success_locks_window_until_file_and_resets_next_placement() {
    let (mut ctrl, dir) = controller(
        PathBuf::from("/tmp"),
        FakeProbe::new(false),
        FakeValidator::ok(),
    );
    ctrl.open_approve(approve(Some(false)), 0).unwrap();
    ctrl.state_mut().type_text("fixture-pass");
    ctrl.submit(0).unwrap();
    assert!(!ctrl.state().visible);
    let _ = ctrl.take_outcome().unwrap();
    ctrl.open_confirm(
        ConfirmPayload {
            title: "Next".into(),
            body: None,
            ok_label: None,
            cancel_label: None,
        },
        10,
    )
    .unwrap();
    assert!(!ctrl.state().validating);
    assert!(!ctrl.state().spinner_visible);
    assert!(!ctrl.state().locked);
    assert!(ctrl.state().note.is_none());
    assert_eq!(ctrl.state().title, "Next");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn key_routing_handles_escape_enter_eye_and_choice_clicks() {
    let (mut ctrl, dir) = controller(
        PathBuf::from("/tmp"),
        FakeProbe::new(false),
        FakeValidator::ok(),
    );
    ctrl.open_ask(ask(InputMode::Text, None), 0).unwrap();
    ctrl.key(Key::Character('a'), Modifiers::default(), 0)
        .unwrap();
    ctrl.key(Key::Escape, Modifiers::default(), 0).unwrap();
    assert!(ctrl.take_outcome().unwrap().is_cancelled());
    ctrl.open_choice(
        ChoicePayload {
            title: "Pick".into(),
            body: None,
            options: vec!["a".into(), "b".into()],
        },
        0,
    )
    .unwrap();
    ctrl.state_mut().select_choice(1);
    ctrl.key(Key::Enter, Modifiers::default(), 0).unwrap();
    assert_eq!(ctrl.take_outcome(), Some(PromptOutcome::Choice("b".into())));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn form_fields_move_focus_and_keep_independent_autofill() {
    let root = scratch();
    std::fs::create_dir_all(root.join("Alpha")).unwrap();
    std::fs::create_dir_all(root.join("Beta")).unwrap();
    let (mut ctrl, dir) = controller(root.clone(), FakeProbe::new(false), FakeValidator::ok());
    ctrl.open_form(
        FormPayload {
            title: "Paths".into(),
            body: None,
            fields: vec![
                crate::dialog::FormField {
                    key: "one".into(),
                    label: "One".into(),
                    masked: false,
                },
                crate::dialog::FormField {
                    key: "two".into(),
                    label: "Two".into(),
                    masked: false,
                },
            ],
        },
        0,
    )
    .unwrap();
    ctrl.state_mut().type_text(&format!("{}/", root.display()));
    ctrl.key(Key::Tab, Modifiers::default(), 0).unwrap();
    assert!(ctrl.state().form_fields[0].text().ends_with("Alpha/"));
    ctrl.key(Key::Right, Modifiers::default(), 0).unwrap();
    ctrl.key(Key::Tab, Modifiers::default(), 0).unwrap();
    assert_eq!(ctrl.state().focus, FocusTarget::FormField(1));
    assert_eq!(ctrl.state().form_fields[1].text(), "");
    ctrl.state_mut().type_text(&format!("{}/", root.display()));
    ctrl.key(Key::Tab, Modifiers::default(), 0).unwrap();
    assert!(ctrl.state().form_fields[1].text().ends_with("Alpha/"));
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn json_form_values_preserve_order_and_payload_errors() {
    let values = vec![
        ("b".to_string(), "2".to_string()),
        ("a".to_string(), "1".to_string()),
    ];
    assert_eq!(
        crate::dialog::form_values_to_json(&values),
        json!({"b": "2", "a": "1"})
    );
    assert_eq!(base64::encode(b"{}"), "e30=");
}

fn ask_with_body(body: &str) -> PromptRequest {
    PromptRequest {
        mode: InputMode::Text,
        title: "save note as file".into(),
        body: Some(body.into()),
        placeholder: None,
    }
}

#[test]
fn dialog_bodies_follow_the_house_message_convention() {
    let home = PathBuf::from("/tmp");
    let mut ask = DialogState::with_home(home.clone());
    ask.open_ask(ask_with_body("Write this note to a markdown file."), 0)
        .unwrap();
    assert_eq!(
        ask.body.as_deref(),
        Some("write this note to a markdown file")
    );
    assert_eq!(
        ask.body.as_deref(),
        Some(
            tinshell_ui::footer_flash::house_message("Write this note to a markdown file.".into())
                .as_str()
        )
    );

    let mut confirm = DialogState::with_home(home.clone());
    confirm
        .open_confirm(
            ConfirmPayload {
                title: "Move to trash".into(),
                body: Some("Remove this item permanently!".into()),
                ok_label: None,
                cancel_label: None,
            },
            0,
        )
        .unwrap();
    assert_eq!(
        confirm.body.as_deref(),
        Some("remove this item permanently")
    );

    let mut choice = DialogState::with_home(home.clone());
    choice
        .open_choice(
            ChoicePayload {
                title: "Pick".into(),
                body: Some("Select an option;".into()),
                options: vec!["one".into()],
            },
            0,
        )
        .unwrap();
    assert_eq!(choice.body.as_deref(), Some("select an option"));

    let mut form = DialogState::with_home(home.clone());
    form.open_form(
        FormPayload {
            title: "Details".into(),
            body: Some("Fill the fields?".into()),
            fields: vec![],
        },
        0,
    )
    .unwrap();
    assert_eq!(form.body.as_deref(), Some("fill the fields"));

    let mut approve = DialogState::with_home(home);
    approve
        .open_approve(
            ApprovePayload {
                title: Some("Run command".into()),
                commands: vec![],
                justification: Some("Apply the update.".into()),
                error: None,
                cache_valid: Some(false),
            },
            0,
        )
        .unwrap();
    assert_eq!(approve.body.as_deref(), Some("apply the update"));

    let mut punctuation_only = DialogState::with_home(PathBuf::from("/tmp"));
    punctuation_only.open_ask(ask_with_body("..."), 0).unwrap();
    assert!(punctuation_only.body.is_none());
}
