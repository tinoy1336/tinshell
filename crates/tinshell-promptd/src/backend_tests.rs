use super::*;
use crate::dialog::{
    ApproveCommand, ConfirmPayload, FormField, FormPayload, InputMode, PromptRequest,
};
use crate::render::{ID_CONFIRM, glyph_centre};
use crate::state::CacheProbePurpose;
use crate::system::{CACHE_PROBE_TIMEOUT_MS, ValidationResult, report_to_result};
use crate::worker::WorkerResult;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::rc::Rc;
use tinshell_app::AxisSource;
use tinshell_app::{PointerKind, WindowEvent, WindowId};
use tinshell_services::pam::{PamOutcome, PamReport};

#[derive(Default)]
struct ManualJobs {
    probes: Vec<(u64, u64, CacheProbePurpose)>,
    validations: Vec<(u64, u64)>,
    results: VecDeque<WorkerResult>,
}

struct ManualDispatcher {
    jobs: Rc<RefCell<ManualJobs>>,
}

impl ManualDispatcher {
    fn new() -> (Self, Rc<RefCell<ManualJobs>>) {
        let jobs = Rc::new(RefCell::new(ManualJobs::default()));
        (
            Self {
                jobs: Rc::clone(&jobs),
            },
            jobs,
        )
    }
}

impl SystemDispatcher for ManualDispatcher {
    fn probe_cache(&mut self, seq: u64, id: u64, purpose: CacheProbePurpose) {
        self.jobs.borrow_mut().probes.push((seq, id, purpose));
    }

    fn validate_password(&mut self, seq: u64, id: u64, _password: String) {
        self.jobs.borrow_mut().validations.push((seq, id));
    }

    fn try_results(&mut self) -> Vec<WorkerResult> {
        self.jobs.borrow_mut().results.drain(..).collect()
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
fn modifier_key_events_do_not_insert_text_in_input_form_and_approve() {
    let modifiers = [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03];
    let dir = temp_dir("modifier-input");
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(BackgroundDispatcher::new()),
        dir.clone(),
    );
    assert_eq!(
        backend
            .ask(PromptRequest {
                mode: InputMode::Text,
                title: "Value".into(),
                body: None,
                placeholder: None,
            })
            .unwrap(),
        BackendStep::Pending
    );
    for keysym in modifiers {
        assert!(!backend.handle_window_event(&key(Some(keysym), None), 10));
    }
    assert!(backend.handle_window_event(&key(Some(0xff51), None), 11));
    assert!(backend.handle_window_event(&key(Some(0xff53), None), 12));
    assert_eq!(backend.window_state().unwrap().entry.text(), "");
    assert!(backend.handle_window_event(&key(Some(u32::from('a')), Some("a")), 13));
    let release = WindowEvent::Key {
        window: WindowId(1),
        keycode: 0,
        keysym: Some(0xffeb),
        utf8: None,
        pressed: false,
        modifiers: KeyModifiers::default(),
    };
    assert!(!backend.handle_window_event(&release, 14));
    assert_eq!(backend.window_state().unwrap().entry.text(), "a");
    let _ = std::fs::remove_dir_all(dir);

    let dir = temp_dir("modifier-form");
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(BackgroundDispatcher::new()),
        dir.clone(),
    );
    assert_eq!(
        backend
            .form(FormPayload {
                title: "Form".into(),
                body: None,
                fields: vec![
                    FormField {
                        key: "one".into(),
                        label: "One".into(),
                        masked: false,
                    },
                    FormField {
                        key: "two".into(),
                        label: "Two".into(),
                        masked: false,
                    },
                ],
            })
            .unwrap(),
        BackendStep::Pending
    );
    for keysym in modifiers {
        assert!(!backend.handle_window_event(&key(Some(keysym), None), 20));
    }
    assert_eq!(backend.window_state().unwrap().form_fields[0].text(), "");
    assert!(backend.handle_window_event(&key(Some(u32::from('x')), Some("x")), 21));
    assert!(backend.handle_window_event(&key(Some(0xff09), Some("\t")), 22));
    assert!(backend.handle_window_event(&key(Some(u32::from('y')), Some("y")), 23));
    let state = backend.window_state().unwrap();
    assert_eq!(state.form_fields[0].text(), "x");
    assert_eq!(state.form_fields[1].text(), "y");
    let _ = std::fs::remove_dir_all(dir);

    let (mut backend, dir, _jobs) = begin_approval("modifier-approve");
    for keysym in modifiers {
        assert!(!backend.handle_window_event(&key(Some(keysym), None), 30));
    }
    assert_eq!(backend.window_state().unwrap().entry.text(), "fixture-pass");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_backend_applies_utf8_and_edit_keys_until_answer() {
    let dir = temp_dir("keys");
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(BackgroundDispatcher::new()),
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
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(BackgroundDispatcher::new()),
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
            modifiers: Default::default(),
            serial: None,
        },
        20,
    ));
    assert_eq!(backend.take_answer(), Some(Ok(PromptAnswer::Confirmed)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_backend_cache_watch_advances_through_tick_deadline() {
    let dir = temp_dir("watch");
    let (dispatcher, jobs) = ManualDispatcher::new();
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(dispatcher),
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
    let probe = jobs.borrow().probes[0];
    assert_eq!(probe.2, CacheProbePurpose::Initial);
    assert_eq!(backend.next_deadline_ms(), Some(CACHE_PROBE_TIMEOUT_MS));
    jobs.borrow_mut().results.push_back(WorkerResult::Probed {
        seq: probe.0,
        id: probe.1,
        purpose: probe.2,
        valid: true,
    });
    backend.tick(10).unwrap();
    assert!(backend.window_state().unwrap().cache_mode);
    backend.note_rendered();
    assert_eq!(backend.next_deadline_ms(), Some(20_010));
    backend.tick(20_010).unwrap();
    let watch = jobs.borrow().probes[1];
    assert_eq!(watch.2, CacheProbePurpose::Watch);
    jobs.borrow_mut().results.push_back(WorkerResult::Probed {
        seq: watch.0,
        id: watch.1,
        purpose: watch.2,
        valid: false,
    });
    backend.tick(20_020).unwrap();
    assert!(backend.window_state().unwrap().entry_visible);
    assert_eq!(
        backend.window_state().unwrap().note.as_ref().unwrap().text,
        crate::system::CACHE_EXPIRED_NOTE
    );
    assert!(backend.window_state().unwrap().approve_error.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

fn approve_payload_without_cache() -> ApprovePayload {
    ApprovePayload {
        title: None,
        commands: vec![ApproveCommand {
            command: "echo ok".into(),
            justification: None,
        }],
        justification: None,
        error: None,
        cache_valid: Some(false),
    }
}

fn begin_approval(name: &str) -> (LivePromptBackend, PathBuf, Rc<RefCell<ManualJobs>>) {
    let dir = temp_dir(name);
    let (dispatcher, jobs) = ManualDispatcher::new();
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(dispatcher),
        dir.clone(),
    );
    assert_eq!(
        backend.approve(approve_payload_without_cache()).unwrap(),
        BackendStep::Pending
    );
    for ch in "fixture-pass".chars() {
        backend.window_state_mut().unwrap().insert_char(ch);
    }
    (backend, dir, jobs)
}

#[test]
fn auth_only_pam_success_approves_and_wrong_password_counts_attempts() {
    let (mut backend, dir, jobs) = begin_approval("auth-only-success");
    let enter = key(Some(0xff0d), Some("\r"));
    assert!(backend.handle_window_event(&enter, 100));
    let job = jobs.borrow().validations[0];
    jobs.borrow_mut()
        .results
        .push_back(WorkerResult::Validated {
            seq: job.0,
            id: job.1,
            result: report_to_result(PamReport {
                outcome: PamOutcome::Success,
                code: 0,
                message: "Success".into(),
            }),
        });
    backend.tick(110).unwrap();
    let Some(Ok(PromptAnswer::Approved(ApproveResult::Approve {
        password_file: Some(path),
    }))) = backend.take_answer()
    else {
        panic!("auth-only success must approve");
    };
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(&dir);

    let (mut backend, dir, jobs) = begin_approval("auth-only-wrong");
    for attempt in 1..=3u32 {
        let submit_time = 100 * u64::from(attempt);
        backend.handle_window_event(&enter, submit_time);
        let validations = jobs.borrow().validations.clone();
        let job = *validations.last().unwrap();
        jobs.borrow_mut()
            .results
            .push_back(WorkerResult::Validated {
                seq: job.0,
                id: job.1,
                result: report_to_result(PamReport {
                    outcome: PamOutcome::AuthFailed,
                    code: 7,
                    message: "Authentication failure".into(),
                }),
            });
        backend.tick(submit_time + 10).unwrap();
        if attempt < 3 {
            let state = backend.window_state().unwrap();
            assert_eq!(state.attempts, attempt);
            assert!(state.entry_red_error);
            assert_eq!(state.last_error.as_deref(), Some("Authentication failure"));
            for ch in "fixture-pass".chars() {
                backend.window_state_mut().unwrap().insert_char(ch);
            }
        }
    }
    assert_eq!(
        backend.take_answer(),
        Some(Ok(PromptAnswer::Approved(ApproveResult::AuthFailed {
            error: "Authentication failure".into(),
            attempts: 3,
        })))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validation_result_arriving_at_the_deadline_is_accepted() {
    let (mut backend, dir, jobs) = begin_approval("deadline-boundary");
    let enter = key(Some(0xff0d), Some("\r"));
    let started = 100;
    assert!(backend.handle_window_event(&enter, started));
    backend
        .tick(started + crate::system::VALIDATION_TIMEOUT_MS - 1)
        .unwrap();
    assert!(backend.window_state().unwrap().validating);
    let job = jobs.borrow().validations[0];
    jobs.borrow_mut()
        .results
        .push_back(WorkerResult::Validated {
            seq: job.0,
            id: job.1,
            result: ValidationResult::success(),
        });
    backend
        .tick(started + crate::system::VALIDATION_TIMEOUT_MS)
        .unwrap();
    let Some(Ok(PromptAnswer::Approved(ApproveResult::Approve {
        password_file: Some(path),
    }))) = backend.take_answer()
    else {
        panic!("result queued at the deadline must approve");
    };
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stale_validation_result_from_timed_out_attempt_is_ignored_after_retry() {
    let (mut backend, dir, jobs) = begin_approval("stale-retry");
    let enter = key(Some(0xff0d), Some("\r"));
    assert!(backend.handle_window_event(&enter, 100));
    let first = jobs.borrow().validations[0];
    backend
        .tick(100 + crate::system::VALIDATION_TIMEOUT_MS)
        .unwrap();
    assert_eq!(backend.window_state().unwrap().attempts, 1);
    for ch in "fixture-pass".chars() {
        backend.window_state_mut().unwrap().insert_char(ch);
    }
    assert!(backend.handle_window_event(&enter, 8_200));
    let second = jobs.borrow().validations[1];
    assert_ne!(first.0, second.0);
    jobs.borrow_mut()
        .results
        .push_back(WorkerResult::Validated {
            seq: first.0,
            id: first.1,
            result: ValidationResult::success(),
        });
    backend.tick(8_210).unwrap();
    assert_eq!(backend.take_answer(), None);
    assert!(backend.window_state().unwrap().validating);
    jobs.borrow_mut()
        .results
        .push_back(WorkerResult::Validated {
            seq: second.0,
            id: second.1,
            result: report_to_result(PamReport {
                outcome: PamOutcome::AuthFailed,
                code: 7,
                message: "Authentication failure".into(),
            }),
        });
    backend.tick(8_220).unwrap();
    assert_eq!(backend.window_state().unwrap().attempts, 2);
    assert_eq!(backend.take_answer(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rapid_keys_and_pointer_actions_are_ignored_while_validating() {
    let (mut backend, dir, jobs) = begin_approval("locked-input");
    let enter = key(Some(0xff0d), Some("\r"));
    assert!(backend.handle_window_event(&enter, 100));
    let job = jobs.borrow().validations[0];
    let before = backend.window_state().unwrap().entry.text().to_string();
    for (index, event) in [
        key(Some(u32::from('x')), Some("x")),
        key(Some(0xff08), None),
        key(Some(0xff51), None),
        key(Some(0xff1b), None),
    ]
    .into_iter()
    .enumerate()
    {
        backend.handle_window_event(&event, 110 + index as u64);
    }
    let confirm = glyph_centre(backend.window_state().unwrap(), ID_CONFIRM).unwrap();
    backend.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Press(0x110),
            source: tinshell_app::InputSource::Pointer,
            x: confirm.x,
            y: confirm.y,
            modifiers: Default::default(),
            serial: None,
        },
        120,
    );
    let state = backend.window_state().unwrap();
    assert_eq!(state.entry.text(), before);
    assert!(state.validating);
    assert!(state.locked);
    assert_eq!(jobs.borrow().validations.len(), 1);
    assert_eq!(backend.take_answer(), None);
    jobs.borrow_mut()
        .results
        .push_back(WorkerResult::Validated {
            seq: job.0,
            id: job.1,
            result: ValidationResult::failure("Authentication failure"),
        });
    backend.tick(130).unwrap();
    let state = backend.window_state_mut().unwrap();
    assert!(!state.validating);
    assert!(!state.locked);
    assert!(state.backspace());
    assert!(state.insert_char('x'));
    assert!(!state.entry_red_error);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deadline_requests_redraw_only_for_visual_changes_and_timeout() {
    let (mut backend, dir, _jobs) = begin_approval("deadline-redraw");
    backend.note_rendered();
    assert_eq!(backend.next_deadline_ms(), None);
    let enter = key(Some(0xff0d), Some("\r"));
    assert!(backend.handle_window_event(&enter, 100));
    assert_eq!(backend.next_deadline_ms(), Some(0));
    backend.note_rendered();
    assert_eq!(backend.next_deadline_ms(), Some(116));
    backend.tick(116).unwrap();
    assert_eq!(backend.next_deadline_ms(), Some(0));
    backend.note_rendered();
    assert_eq!(backend.next_deadline_ms(), Some(132));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_backend_validation_runs_off_loop_and_ignores_late_results() {
    let dir = temp_dir("async-validate");
    let (dispatcher, jobs) = ManualDispatcher::new();
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(dispatcher),
        dir.clone(),
    );
    let payload = ApprovePayload {
        title: None,
        commands: vec![ApproveCommand {
            command: "echo ok".into(),
            justification: None,
        }],
        justification: None,
        error: None,
        cache_valid: Some(false),
    };
    assert_eq!(backend.approve(payload).unwrap(), BackendStep::Pending);
    let state = backend.window_state_mut().unwrap();
    for ch in "fixture-pass".chars() {
        state.insert_char(ch);
    }
    let key_event = WindowEvent::Key {
        window: WindowId(1),
        keycode: 0,
        keysym: Some(0xff0d),
        utf8: Some("\r".into()),
        pressed: true,
        modifiers: KeyModifiers::default(),
    };
    assert!(backend.handle_window_event(&key_event, 100));
    assert_eq!(backend.take_answer(), None);
    assert_eq!(jobs.borrow().validations.len(), 1);
    let job = jobs.borrow().validations[0];
    let state = backend.window_state().unwrap();
    assert!(state.validating);
    assert!(state.locked);
    assert!(state.spinner_visible);
    assert_eq!(backend.next_deadline_ms(), Some(0));
    backend.note_rendered();
    assert_eq!(backend.next_deadline_ms(), Some(116));
    backend
        .tick(100 + crate::system::VALIDATION_TIMEOUT_MS)
        .unwrap();
    let state = backend.window_state().unwrap();
    assert!(!state.validating);
    assert!(state.entry_red_error);
    assert_eq!(state.attempts, 1);
    jobs.borrow_mut()
        .results
        .push_back(WorkerResult::Validated {
            seq: job.0,
            id: job.1,
            result: ValidationResult::success(),
        });
    backend.tick(8_200).unwrap();
    assert_eq!(backend.take_answer(), None);
    assert_eq!(backend.window_state().unwrap().attempts, 1);
    for ch in "fixture-pass".chars() {
        backend.window_state_mut().unwrap().insert_char(ch);
    }
    assert!(backend.handle_window_event(&key_event, 8_300));
    assert_eq!(jobs.borrow().validations.len(), 2);
    let second = jobs.borrow().validations[1];
    jobs.borrow_mut()
        .results
        .push_back(WorkerResult::Validated {
            seq: second.0,
            id: second.1,
            result: ValidationResult::success(),
        });
    backend.tick(8_310).unwrap();
    let Some(Ok(PromptAnswer::Approved(ApproveResult::Approve {
        password_file: Some(path),
    }))) = backend.take_answer()
    else {
        panic!("expected approval after late result was discarded");
    };
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir_all(dir);
}

fn approve_with_success(
    backend: &mut LivePromptBackend,
    jobs: &Rc<RefCell<ManualJobs>>,
) -> PathBuf {
    let enter = key(Some(0xff0d), Some("\r"));
    assert!(backend.handle_window_event(&enter, 100));
    let job = jobs.borrow().validations[0];
    jobs.borrow_mut()
        .results
        .push_back(WorkerResult::Validated {
            seq: job.0,
            id: job.1,
            result: report_to_result(PamReport {
                outcome: PamOutcome::Success,
                code: 0,
                message: "Success".into(),
            }),
        });
    backend.tick(110).unwrap();
    let Some(Ok(PromptAnswer::Approved(ApproveResult::Approve {
        password_file: Some(path),
    }))) = backend.take_answer()
    else {
        panic!("expected approval with a password file");
    };
    PathBuf::from(path)
}

fn password_files_in(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with(crate::system::PASSWORD_FILE_PREFIX)
            })
        })
        .collect();
    files.sort();
    files
}

#[test]
fn approved_password_file_is_owner_only_and_wrapper_unlinks_it() {
    let (mut backend, dir, jobs) = begin_approval("approval-unlink");
    let path = approve_with_success(&mut backend, &jobs);
    assert_eq!(path.parent(), Some(dir.as_path()));
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/clients/sudo-approve-password-cat.sh");
    let output = std::process::Command::new("bash")
        .arg(&script)
        .env("SUDO_APPROVE_PASSWORD_FILE", &path)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"fixture-pass\n");
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_and_close_remove_outstanding_password_file() {
    let (mut backend, dir, jobs) = begin_approval("approval-cancel");
    let path = approve_with_success(&mut backend, &jobs);
    assert!(path.exists());
    backend.cancel();
    assert!(!path.exists());
    assert!(password_files_in(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validation_timeout_and_cancel_leave_no_password_files() {
    let (mut backend, dir, jobs) = begin_approval("approval-timeout");
    let enter = key(Some(0xff0d), Some("\r"));
    assert!(backend.handle_window_event(&enter, 100));
    assert_eq!(jobs.borrow().validations.len(), 1);
    backend
        .tick(100 + crate::system::VALIDATION_TIMEOUT_MS)
        .unwrap();
    assert!(!backend.window_state().unwrap().validating);
    assert!(password_files_in(&dir).is_empty());
    backend.cancel();
    assert!(password_files_in(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

fn open_scrolling_choice(backend: &mut LivePromptBackend) -> (Point, f64) {
    let options = (0..40).map(|index| format!("option {index}")).collect();
    assert_eq!(
        backend
            .choice(ChoicePayload {
                title: "Pick".into(),
                body: None,
                options,
            })
            .unwrap(),
        BackendStep::Pending
    );
    let state = backend.window_state().unwrap();
    let layout = state.layout();
    let list = layout.list.expect("choice list");
    (
        Point::new(list.x + 5.0, list.y + 5.0),
        (layout.list_content - list.height).max(0.0),
    )
}

fn scroll_choice_event(point: Point, kind: PointerKind) -> WindowEvent {
    WindowEvent::Pointer {
        window: WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x: point.x,
        y: point.y,
        modifiers: Default::default(),
        serial: None,
    }
}

#[test]
fn touchpad_flick_glides_choice_scroll_and_wheel_stays_discrete() {
    let dir = temp_dir("choice-flick");
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(BackgroundDispatcher::new()),
        dir.clone(),
    );
    let (point, max_scroll) = open_scrolling_choice(&mut backend);
    let touchpad = |dy: f64, stop: bool, timestamp_ms: u64| {
        scroll_choice_event(
            point,
            PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: AxisSource::Finger,
                stop,
                timestamp_ms,
            },
        )
    };
    assert!(backend.handle_window_event(&touchpad(50.0, false, 100), 100));
    assert!(backend.handle_window_event(&touchpad(50.0, false, 116), 116));
    let immediate = backend.window_state().unwrap().choice_scroll;
    assert!(immediate > 0.0, "immediate offset {immediate}");
    assert!(backend.handle_window_event(&touchpad(0.0, true, 132), 132));
    backend.note_rendered();
    assert!(backend.next_deadline_ms().is_some());
    let mut now = 132;
    for _ in 0..200 {
        backend.note_rendered();
        let Some(due) = backend.next_deadline_ms() else {
            break;
        };
        now = due;
        backend.tick(now).unwrap();
    }
    let glided = backend.window_state().unwrap().choice_scroll;
    assert!(glided > immediate, "flick glided {glided} from {immediate}");
    assert!(glided <= max_scroll + 1e-6);

    let before = glided;
    assert!(backend.handle_window_event(
        &scroll_choice_event(point, PointerKind::Axis { dx: 0.0, dy: 15.0 },),
        now + 100,
    ));
    let stepped = backend.window_state().unwrap().choice_scroll;
    assert!((stepped - before - 15.0).abs() < 1e-6);
    backend.tick(now + 116).unwrap();
    assert_eq!(backend.window_state().unwrap().choice_scroll, stepped);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn press_and_key_cancel_choice_flick_and_clamped_list_stops() {
    let dir = temp_dir("choice-flick-cancel");
    let mut backend = LivePromptBackend::with_dispatcher(
        DialogState::with_home(dir.clone()),
        Box::new(BackgroundDispatcher::new()),
        dir.clone(),
    );
    let (point, _) = open_scrolling_choice(&mut backend);
    let start_glide = |backend: &mut LivePromptBackend, base: u64| {
        for (offset, stop) in [(0, false), (16, false), (32, true)] {
            backend.handle_window_event(
                &scroll_choice_event(
                    point,
                    PointerKind::ScrollAxis {
                        dx: 0.0,
                        dy: if stop { 0.0 } else { 40.0 },
                        source: AxisSource::Continuous,
                        stop,
                        timestamp_ms: base + offset,
                    },
                ),
                base + offset,
            );
        }
        backend.note_rendered();
    };
    start_glide(&mut backend, 100);
    assert!(backend.next_deadline_ms().is_some());
    backend.handle_window_event(&scroll_choice_event(point, PointerKind::Press(0x110)), 140);
    let pressed = backend.window_state().unwrap().choice_scroll;
    backend.tick(180).unwrap();
    assert_eq!(backend.window_state().unwrap().choice_scroll, pressed);

    start_glide(&mut backend, 300);
    backend.handle_window_event(&key(Some(0xff54), None), 340);
    let keyed = backend.window_state().unwrap().choice_scroll;
    backend.tick(400).unwrap();
    assert_eq!(backend.window_state().unwrap().choice_scroll, keyed);

    // A fling into the clamped end stops instead of coasting forever.
    start_glide(&mut backend, 500);
    let max = backend.window_state().unwrap().layout().list_content
        - backend
            .window_state()
            .unwrap()
            .layout()
            .list
            .unwrap()
            .height;
    for _ in 0..400 {
        backend.note_rendered();
        let Some(due) = backend.next_deadline_ms() else {
            break;
        };
        backend.tick(due).unwrap();
    }
    let clamped = backend.window_state().unwrap().choice_scroll;
    assert!(clamped <= max + 1e-6);
    backend.note_rendered();
    assert_eq!(backend.next_deadline_ms(), None);
    let _ = std::fs::remove_dir_all(dir);
}
