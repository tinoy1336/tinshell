//! Promptd command routes.

use tinshell_app::{CommandRegistry, CommandResponder, CommandResult};
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::{DialogCommandKind, PromptdApp};
use crate::dialog::{
    InputMode, PromptRequest, decode_askpass_prompt, decode_json_token, parse_approve,
    parse_choice, parse_confirm, parse_form, parse_input,
};
use crate::state::PromptFailure;

/// Command paths under `promptd`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["askpass"],
    &["approve"],
    &["input"],
    &["confirm"],
    &["choice"],
    &["form"],
    &["close"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<PromptdApp>) {
    registry.register(&["ping"], tinshell_app::commands::ping);
    registry.register_deferred(&["askpass"], askpass);
    registry.register_deferred(&["approve"], approve);
    registry.register_deferred(&["input"], input);
    registry.register_deferred(&["confirm"], confirm);
    registry.register_deferred(&["choice"], choice);
    registry.register_deferred(&["form"], form);
    registry.register(&["close"], close);
}

pub(crate) fn failure_reply(failure: PromptFailure) -> Reply {
    match failure {
        PromptFailure::Busy => Reply::error(ErrorKind::Busy, failure.to_string()),
        PromptFailure::Cancelled => Reply::error(ErrorKind::Cancelled, "cancelled"),
        PromptFailure::Unavailable(_) => Reply::error(ErrorKind::Unavailable, failure.to_string()),
        PromptFailure::Internal(_) => Reply::error(ErrorKind::Internal, failure.to_string()),
    }
}

fn payload_error(error: crate::dialog::PayloadError) -> Reply {
    match error {
        crate::dialog::PayloadError::Usage(message) => Reply::error(ErrorKind::Usage, message),
        crate::dialog::PayloadError::Bad(message)
        | crate::dialog::PayloadError::Invalid(message) => {
            Reply::error(ErrorKind::InvalidValue, message)
        }
    }
}

fn askpass(app: &mut PromptdApp, args: &[String], responder: CommandResponder) -> CommandResult {
    let prompt = match decode_askpass_prompt(args.first().map(String::as_str)) {
        Ok(prompt) => prompt,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let request = PromptRequest {
        mode: InputMode::Masked,
        title: "sudo authentication".to_string(),
        body: Some(prompt),
        placeholder: None,
    };
    let result = app.backend.ask(request);
    app.start_command(DialogCommandKind::Askpass, result, responder)
}

fn approve(app: &mut PromptdApp, args: &[String], responder: CommandResponder) -> CommandResult {
    let value = match decode_json_token(args.first().map(String::as_str), "approve") {
        Ok(value) => value,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let payload = match parse_approve(&value) {
        Ok(payload) => payload,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let result = app.backend.approve(payload);
    app.start_command(DialogCommandKind::Approve, result, responder)
}

fn input(app: &mut PromptdApp, args: &[String], responder: CommandResponder) -> CommandResult {
    let value = match decode_json_token(args.first().map(String::as_str), "input") {
        Ok(value) => value,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let payload = match parse_input(&value) {
        Ok(payload) => payload,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let result = app.backend.ask(payload);
    app.start_command(DialogCommandKind::Input, result, responder)
}

fn confirm(app: &mut PromptdApp, args: &[String], responder: CommandResponder) -> CommandResult {
    let value = match decode_json_token(args.first().map(String::as_str), "confirm") {
        Ok(value) => value,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let payload = match parse_confirm(&value) {
        Ok(payload) => payload,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let result = app.backend.confirm(payload);
    app.start_command(DialogCommandKind::Confirm, result, responder)
}

fn choice(app: &mut PromptdApp, args: &[String], responder: CommandResponder) -> CommandResult {
    let value = match decode_json_token(args.first().map(String::as_str), "choice") {
        Ok(value) => value,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let payload = match parse_choice(&value) {
        Ok(payload) => payload,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let result = app.backend.choice(payload);
    app.start_command(DialogCommandKind::Choice, result, responder)
}

fn form(app: &mut PromptdApp, args: &[String], responder: CommandResponder) -> CommandResult {
    let value = match decode_json_token(args.first().map(String::as_str), "form") {
        Ok(value) => value,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let payload = match parse_form(&value) {
        Ok(payload) => payload,
        Err(error) => return CommandResult::Reply(payload_error(error)),
    };
    let result = app.backend.form(payload);
    app.start_command(DialogCommandKind::Form, result, responder)
}

fn close(app: &mut PromptdApp, _args: &[String]) -> Reply {
    app.cancel_dialog();
    Reply::text("closed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{
        BackendStep, LivePromptBackend, PromptAnswer, PromptBackend, UnavailableBackend,
    };
    use crate::base64;
    use crate::dialog::{
        ApprovePayload, ApproveResult, ChoicePayload, ConfirmPayload, FormPayload,
    };
    use crate::state::{CacheProbePurpose, DialogState};
    use crate::system::ValidationResult;
    use crate::test_support::ShortTempDir;
    use crate::worker::{SystemDispatcher, WorkerResult};
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::os::unix::fs::PermissionsExt;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tinshell_app::{
        AppEnv, AppIdentity, KeyModifiers, Service, WindowApplication, WindowEvent, WindowId,
    };
    use tinshell_ipc::{Call, Reply};
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_window::{SurfaceDimension, WindowKind};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    #[derive(Debug, Default)]
    struct Calls {
        ask: Vec<PromptRequest>,
        approve: Vec<ApprovePayload>,
        confirm: Vec<ConfirmPayload>,
        choice: Vec<ChoicePayload>,
        form: Vec<FormPayload>,
        cancel: usize,
    }

    struct FakeBackend {
        calls: Rc<RefCell<Calls>>,
        ask_result: Result<String, PromptFailure>,
        approve_result: Result<ApproveResult, PromptFailure>,
        confirm_result: Result<(), PromptFailure>,
        choice_result: Result<String, PromptFailure>,
        form_result: Result<Vec<(String, String)>, PromptFailure>,
    }

    impl Default for FakeBackend {
        fn default() -> Self {
            Self {
                calls: Rc::new(RefCell::new(Calls::default())),
                ask_result: Ok("answer".into()),
                approve_result: Ok(ApproveResult::Deny),
                confirm_result: Ok(()),
                choice_result: Ok("first".into()),
                form_result: Ok(vec![("name".into(), "Ada".into())]),
            }
        }
    }

    impl PromptBackend for FakeBackend {
        fn ask(&mut self, request: PromptRequest) -> Result<BackendStep, PromptFailure> {
            self.calls.borrow_mut().ask.push(request);
            self.ask_result
                .clone()
                .map(|text| BackendStep::Ready(PromptAnswer::Text(text)))
        }

        fn approve(&mut self, payload: ApprovePayload) -> Result<BackendStep, PromptFailure> {
            self.calls.borrow_mut().approve.push(payload);
            self.approve_result
                .clone()
                .map(|result| BackendStep::Ready(PromptAnswer::Approved(result)))
        }

        fn confirm(&mut self, payload: ConfirmPayload) -> Result<BackendStep, PromptFailure> {
            self.calls.borrow_mut().confirm.push(payload);
            self.confirm_result
                .clone()
                .map(|()| BackendStep::Ready(PromptAnswer::Confirmed))
        }

        fn choice(&mut self, payload: ChoicePayload) -> Result<BackendStep, PromptFailure> {
            self.calls.borrow_mut().choice.push(payload);
            self.choice_result
                .clone()
                .map(|option| BackendStep::Ready(PromptAnswer::Choice(option)))
        }

        fn form(&mut self, payload: FormPayload) -> Result<BackendStep, PromptFailure> {
            self.calls.borrow_mut().form.push(payload);
            self.form_result
                .clone()
                .map(|values| BackendStep::Ready(PromptAnswer::Form(values)))
        }

        fn cancel(&mut self) {
            self.calls.borrow_mut().cancel += 1;
        }
    }

    struct PendingBackend {
        answer: Rc<RefCell<Option<Result<PromptAnswer, PromptFailure>>>>,
    }

    impl PromptBackend for PendingBackend {
        fn ask(&mut self, _request: PromptRequest) -> Result<BackendStep, PromptFailure> {
            Ok(BackendStep::Pending)
        }
        fn approve(&mut self, _payload: ApprovePayload) -> Result<BackendStep, PromptFailure> {
            Ok(BackendStep::Pending)
        }
        fn confirm(&mut self, _payload: ConfirmPayload) -> Result<BackendStep, PromptFailure> {
            Ok(BackendStep::Pending)
        }
        fn choice(&mut self, _payload: ChoicePayload) -> Result<BackendStep, PromptFailure> {
            Ok(BackendStep::Pending)
        }
        fn form(&mut self, _payload: FormPayload) -> Result<BackendStep, PromptFailure> {
            Ok(BackendStep::Pending)
        }
        fn cancel(&mut self) {}
        fn take_answer(&mut self) -> Option<Result<PromptAnswer, PromptFailure>> {
            self.answer.borrow_mut().take()
        }
    }

    #[derive(Default)]
    struct ManualJobs {
        probes: Vec<(u64, u64, CacheProbePurpose)>,
        validations: Vec<(u64, u64)>,
        results: VecDeque<WorkerResult>,
    }

    struct ManualDispatcher {
        jobs: Arc<Mutex<ManualJobs>>,
    }

    impl SystemDispatcher for ManualDispatcher {
        fn probe_cache(&mut self, seq: u64, id: u64, purpose: CacheProbePurpose) {
            self.jobs.lock().unwrap().probes.push((seq, id, purpose));
        }

        fn validate_password(&mut self, seq: u64, id: u64, _password: String) {
            self.jobs.lock().unwrap().validations.push((seq, id));
        }

        fn try_results(&mut self) -> Vec<WorkerResult> {
            self.jobs.lock().unwrap().results.drain(..).collect()
        }
    }

    fn promptd_home() -> (std::path::PathBuf, AppEnv) {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-promptd-commands-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        let paths = Paths::resolve(&env).unwrap();
        let app_env = AppEnv {
            identity: AppIdentity::development("promptd", "promptd"),
            paths,
        };
        (dir, app_env)
    }

    fn app_with(backend: FakeBackend) -> (Service<PromptdApp>, Rc<RefCell<Calls>>) {
        let calls = backend.calls.clone();
        let (_dir, env) = promptd_home();
        let mut app = PromptdApp::mount(env, &[]).unwrap();
        app.set_backend(backend);
        (app.service().unwrap(), calls)
    }

    fn call(service: &mut Service<PromptdApp>, argv: &[&str]) -> Reply {
        let sockets = ShortTempDir::new("call");
        let path = sockets.join("ipc.sock");
        service.runtime.attach_ipc(&path).unwrap();
        let client_path = path.clone();
        let args: Vec<String> = argv.iter().map(|part| (*part).to_string()).collect();
        let handle = std::thread::spawn(move || {
            tinshell_ipc::send_call(&client_path, 1, Call::Invoke { argv: args }).unwrap()
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !handle.is_finished() && Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
        }
        let response = handle.join().unwrap();
        response.reply
    }

    fn b64(value: &str) -> String {
        base64::encode(value.as_bytes())
    }

    #[test]
    fn registry_routes_and_closed_schema_reject_every_write() {
        let (_dir, env) = promptd_home();
        let mut app = PromptdApp::mount(env, &[]).unwrap();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("promptd", path), "missing {path:?}");
        }
        drop(registry);
        let mut service = app.service().unwrap();
        assert_eq!(
            call(&mut service, &["promptd", "ping"]),
            Reply::text("pong")
        );
        assert!(matches!(
            call(&mut service, &["promptd", "config", "set", "anything", "1"]),
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        assert_eq!(
            call(&mut service, &["promptd", "config", "get", "anything"]),
            Reply::Error {
                error: ErrorKind::UnknownPath,
                message: "unknown path: anything".into()
            }
        );
        assert_eq!(
            call(&mut service, &["promptd", "config", "all"]),
            Reply::json(json!({}))
        );
        assert_eq!(
            call(&mut service, &["promptd", "config", "reload"]),
            Reply::text("reloaded")
        );
    }

    #[test]
    fn askpass_defaults_prompt_and_returns_password() {
        let (mut service, calls) = app_with(FakeBackend::default());
        assert_eq!(
            call(&mut service, &["promptd", "askpass"]),
            Reply::text("answer")
        );
        {
            let calls = calls.borrow();
            assert_eq!(calls.ask.len(), 1);
            assert_eq!(calls.ask[0].mode, InputMode::Masked);
            assert_eq!(calls.ask[0].title, "sudo authentication");
            assert_eq!(calls.ask[0].body.as_deref(), Some("Password:"));
        }
        let prompt = b64("[sudo] password for fixture: ");
        assert_eq!(
            call(&mut service, &["promptd", "askpass", &prompt]),
            Reply::text("answer")
        );
        assert_eq!(
            calls.borrow().ask[1].body.as_deref(),
            Some("[sudo] password for fixture: ")
        );
    }

    #[test]
    fn input_confirm_choice_form_reject_bad_payloads_and_map_cancel() {
        let (mut service, calls) = app_with(FakeBackend::default());
        assert_eq!(
            call(&mut service, &["promptd", "input"]),
            Reply::error(ErrorKind::Usage, "usage: input <payload-b64>")
        );
        assert_eq!(
            call(&mut service, &["promptd", "input", "!!!"]),
            Reply::error(
                ErrorKind::InvalidValue,
                "bad payload: invalid base64 character"
            )
        );
        assert_eq!(
            call(
                &mut service,
                &[
                    "promptd",
                    "input",
                    &b64(r#"{"title":"Name","mode":"diff"}"#)
                ]
            ),
            Reply::error(
                ErrorKind::InvalidValue,
                "payload needs title and mode in [masked, text, number]"
            )
        );
        assert_eq!(
            call(
                &mut service,
                &[
                    "promptd",
                    "input",
                    &b64(r#"{"title":"Name","mode":"text","body":"Ask"}"#)
                ]
            ),
            Reply::text("answer")
        );
        assert_eq!(calls.borrow().ask[0].title, "Name");
        assert_eq!(
            call(
                &mut service,
                &[
                    "promptd",
                    "input",
                    &b64(r#"{"title":"Name","mode":"number"}"#)
                ]
            ),
            Reply::text("answer")
        );

        assert_eq!(
            call(
                &mut service,
                &["promptd", "confirm", &b64(r#"{"body":"no title"}"#)]
            ),
            Reply::error(ErrorKind::InvalidValue, "payload needs a title")
        );
        assert_eq!(
            call(
                &mut service,
                &[
                    "promptd",
                    "confirm",
                    &b64(r#"{"title":"Go?","okLabel":"Yes"}"#)
                ]
            ),
            Reply::text("ok")
        );
        assert_eq!(calls.borrow().confirm[0].ok_label.as_deref(), Some("Yes"));

        assert_eq!(
            call(
                &mut service,
                &[
                    "promptd",
                    "choice",
                    &b64(r#"{"title":"Pick","options":[]}"#)
                ]
            ),
            Reply::error(
                ErrorKind::InvalidValue,
                "payload needs a title and a non-empty options array"
            )
        );
        assert_eq!(
            call(
                &mut service,
                &[
                    "promptd",
                    "choice",
                    &b64(r#"{"title":"Pick","options":["a","b"]}"#)
                ]
            ),
            Reply::text("first")
        );
        assert_eq!(calls.borrow().choice[0].options.len(), 2);

        assert_eq!(
            call(
                &mut service,
                &["promptd", "form", &b64(r#"{"title":"Form","fields":[]}"#)]
            ),
            Reply::error(
                ErrorKind::InvalidValue,
                "payload needs a title and a non-empty fields array"
            )
        );
        assert_eq!(
            call(
                &mut service,
                &[
                    "promptd",
                    "form",
                    &b64(r#"{"title":"Form","fields":[{"key":"name","label":"Name"}]}"#)
                ]
            ),
            Reply::json(json!({"name": "Ada"}))
        );
    }

    #[test]
    fn approve_decodes_payload_returns_envelope_and_validates_commands() {
        let (mut service, calls) = app_with(FakeBackend {
            approve_result: Ok(ApproveResult::Approve {
                password_file: Some("/tmp/fixture".into()),
            }),
            ..FakeBackend::default()
        });
        assert_eq!(
            call(
                &mut service,
                &["promptd", "approve", &b64(r#"{"commands":[]}"#)]
            ),
            Reply::error(
                ErrorKind::InvalidValue,
                "payload needs a non-empty commands array"
            )
        );
        let payload = r#"{"title":"Run?","commands":[{"command":"echo ok","justification":"why"}],"error":"Previous attempt failed","cacheValid":true}"#;
        let reply = call(&mut service, &["promptd", "approve", &b64(payload)]);
        assert_eq!(
            reply,
            Reply::json(json!({"decision": "approve", "passwordFile": "/tmp/fixture"}))
        );
        let calls = calls.borrow();
        assert_eq!(calls.approve.len(), 1);
        assert_eq!(calls.approve[0].cache_valid, Some(true));
        assert_eq!(
            calls.approve[0].error.as_deref(),
            Some("Previous attempt failed")
        );
        assert_eq!(calls.approve[0].commands[0].command, "echo ok");
    }

    #[test]
    fn backend_failures_map_to_error_kinds_and_close_cancels() {
        let (mut service, _) = app_with(FakeBackend {
            ask_result: Err(PromptFailure::Cancelled),
            ..FakeBackend::default()
        });
        assert_eq!(
            call(&mut service, &["promptd", "askpass", &b64("Password:")]),
            Reply::error(ErrorKind::Cancelled, "cancelled")
        );
        let (mut service, _) = app_with(FakeBackend {
            approve_result: Err(PromptFailure::Busy),
            ..FakeBackend::default()
        });
        assert_eq!(
            call(
                &mut service,
                &[
                    "promptd",
                    "approve",
                    &b64(r#"{"commands":[{"command":"x"}]}"#)
                ]
            ),
            Reply::error(ErrorKind::Busy, "busy: another prompt is open")
        );
        let (mut service, _) = app_with(FakeBackend {
            confirm_result: Err(PromptFailure::Unavailable("not ready".into())),
            ..FakeBackend::default()
        });
        assert_eq!(
            call(
                &mut service,
                &["promptd", "confirm", &b64(r#"{"title":"Go?"}"#)]
            ),
            Reply::error(ErrorKind::Unavailable, "not ready")
        );
        assert_eq!(
            call(&mut service, &["promptd", "close"]),
            Reply::text("closed")
        );
        let (mut service, calls) = app_with(FakeBackend::default());
        assert_eq!(
            call(&mut service, &["promptd", "close"]),
            Reply::text("closed")
        );
        assert_eq!(calls.borrow().cancel, 1);
    }

    #[test]
    fn unavailable_backend_reports_unavailable() {
        let (_dir, env) = promptd_home();
        let mut app = PromptdApp::mount(env, &[]).unwrap();
        app.set_backend(UnavailableBackend);
        let mut service = app.service().unwrap();
        assert!(matches!(
            call(&mut service, &["promptd", "askpass"]),
            Reply::Error {
                error: ErrorKind::Unavailable,
                ..
            }
        ));
    }

    #[test]
    fn deferred_command_holds_responder_until_late_reply() {
        let answer = Rc::new(RefCell::new(None));
        let (_dir, env) = promptd_home();
        let mut app = PromptdApp::mount(env, &[]).unwrap();
        app.set_backend(PendingBackend {
            answer: Rc::clone(&answer),
        });
        let mut service = app.service().unwrap();
        let sockets = ShortTempDir::new("deferred");
        let path = sockets.join("ipc.sock");
        service.runtime.attach_ipc(&path).unwrap();
        let client_path = path.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let response = tinshell_ipc::send_call(
                &client_path,
                5,
                Call::Invoke {
                    argv: vec!["promptd".into(), "askpass".into()],
                },
            )
            .unwrap();
            let _ = tx.send(response);
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while service.state.pending_reply.is_none() && Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
        }
        assert!(service.state.pending_reply.is_some());
        assert!(rx.try_recv().is_err());
        *answer.borrow_mut() = Some(Ok(PromptAnswer::Text("late answer".into())));
        service.state.drain_backend();
        let response = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(response.id, 5);
        assert_eq!(response.reply, Reply::text("late answer"));
    }

    #[test]
    fn live_backend_window_events_answer_deferred_askpass() {
        let (dir, env) = promptd_home();
        let home = env.paths.home.clone();
        let password_dir = dir.join("pw");
        std::fs::create_dir_all(&password_dir).unwrap();
        let mut app = PromptdApp::mount(env, &[]).unwrap();
        app.set_backend(LivePromptBackend::with_dispatcher(
            DialogState::with_home(home),
            Box::new(crate::worker::BackgroundDispatcher::new()),
            password_dir,
        ));
        let mut service = app.service().unwrap();
        let sockets = ShortTempDir::new("live");
        let path = sockets.join("ipc.sock");
        service.runtime.attach_ipc(&path).unwrap();
        let client_path = path.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let response = tinshell_ipc::send_call(
                &client_path,
                9,
                Call::Invoke {
                    argv: vec!["promptd".into(), "askpass".into()],
                },
            )
            .unwrap();
            let _ = tx.send(response);
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while service.state.pending_reply.is_none() && Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
        }
        assert!(service.state.pending_reply.is_some());
        let window = WindowId(1);
        for (index, ch) in "secret".chars().enumerate() {
            assert!(service.state.handle_window_event(
                &WindowEvent::Key {
                    window,
                    keycode: 0,
                    keysym: Some(ch as u32),
                    utf8: Some(ch.to_string()),
                    pressed: true,
                    modifiers: KeyModifiers::default(),
                },
                10 + index as u64,
            ));
        }
        service.state.handle_window_event(
            &WindowEvent::Key {
                window,
                keycode: 0,
                keysym: Some(0xff0d),
                utf8: Some("\r".into()),
                pressed: true,
                modifiers: KeyModifiers::default(),
            },
            30,
        );
        let response = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(response.reply, Reply::text("secret"));
    }

    #[test]
    fn render_window_reuses_cached_frame_until_visual_state_changes() {
        let (dir, env) = promptd_home();
        let home = env.paths.home.clone();
        let password_dir = dir.join("pw");
        std::fs::create_dir_all(&password_dir).unwrap();
        let mut app = PromptdApp::mount(env, &[]).unwrap();
        app.set_backend(LivePromptBackend::with_dispatcher(
            DialogState::with_home(home),
            Box::new(crate::worker::BackgroundDispatcher::new()),
            password_dir,
        ));
        let payload = ApprovePayload {
            title: None,
            commands: vec![crate::dialog::ApproveCommand {
                command: "echo ok".into(),
                justification: None,
            }],
            justification: None,
            error: None,
            cache_valid: Some(false),
        };
        assert_eq!(app.backend.approve(payload).unwrap(), BackendStep::Pending);
        let first = app.render_window("dialog", 0, 0, 1.0).unwrap();
        assert_eq!(app.render_builds(), 1);
        app.backend
            .window_state_mut()
            .unwrap()
            .pointer_move(tinshell_draw::Point::new(5.0, 5.0));
        let second = app.render_window("dialog", 0, 0, 1.0).unwrap();
        assert_eq!(app.render_builds(), 1);
        assert_eq!(
            (first.width(), first.height()),
            (second.width(), second.height())
        );
        let confirm = crate::render::glyph_centre(
            app.backend.window_state().unwrap(),
            crate::render::ID_CONFIRM,
        )
        .unwrap();
        app.backend
            .window_state_mut()
            .unwrap()
            .pointer_move(confirm);
        let _ = app.render_window("dialog", 0, 0, 1.0).unwrap();
        assert_eq!(app.render_builds(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn window_bindings_and_rendered_surface_match_logical_extent_at_2x() {
        let (dir, env) = promptd_home();
        let home = env.paths.home.clone();
        let password_dir = dir.join("pw");
        std::fs::create_dir_all(&password_dir).unwrap();
        let mut app = PromptdApp::mount(env, &[]).unwrap();
        app.set_backend(LivePromptBackend::with_dispatcher(
            DialogState::with_home(home),
            Box::new(crate::worker::BackgroundDispatcher::new()),
            password_dir,
        ));
        let payload = ApprovePayload {
            title: Some("Run command?".into()),
            commands: vec![crate::dialog::ApproveCommand {
                command: "systemctl status tinshell-shell.service".into(),
                justification: Some("Dummy prompt for screenshot reference".into()),
            }],
            justification: Some("Dummy sudo approval dialog for visual reference.".into()),
            error: None,
            cache_valid: Some(false),
        };
        assert_eq!(app.backend.approve(payload).unwrap(), BackendStep::Pending);
        let state = app.backend.window_state().unwrap();
        let layout = crate::render::dialog_layout(state);
        let (width, height) = crate::ui::dialog_surface_size(state);
        assert_eq!((width, height), (layout.width, layout.height));
        let bindings = app.window_bindings();
        assert_eq!(bindings.len(), 1);
        let WindowKind::Layer(layer) = &bindings[0].spec.kind else {
            panic!("promptd dialog is a layer surface");
        };
        assert_eq!(layer.width, SurfaceDimension::Px(width.round() as u32));
        assert_eq!(layer.height, SurfaceDimension::Px(height.round() as u32));

        let one_x = app.render_window("dialog", 0, 0, 1.0).unwrap();
        assert_eq!(one_x.width(), width.round() as i32);
        assert_eq!(one_x.height(), height.round() as i32);
        let two_x = app.render_window("dialog", 0, 0, 2.0).unwrap();
        assert_eq!(two_x.width(), (width * 2.0).round() as i32);
        assert_eq!(two_x.height(), (height * 2.0).round() as i32);
        assert_eq!(two_x.width(), one_x.width() * 2);
        assert_eq!(two_x.height(), one_x.height() * 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn approve_probes_and_validates_off_the_service_loop_over_ipc() {
        let (dir, env) = promptd_home();
        let home = env.paths.home.clone();
        let password_dir = dir.join("pw");
        std::fs::create_dir_all(&password_dir).unwrap();
        let jobs = Arc::new(Mutex::new(ManualJobs::default()));
        let mut app = PromptdApp::mount(env, &[]).unwrap();
        app.set_backend(LivePromptBackend::with_dispatcher(
            DialogState::with_home(home),
            Box::new(ManualDispatcher {
                jobs: Arc::clone(&jobs),
            }),
            password_dir,
        ));
        let mut service = app.service().unwrap();
        let sockets = ShortTempDir::new("approve");
        let path = sockets.join("ipc.sock");
        service.runtime.attach_ipc(&path).unwrap();
        let client_path = path.clone();
        let (tx, rx) = mpsc::channel();
        let payload = b64(r#"{"commands":[{"command":"echo ok"}]}"#);
        std::thread::spawn(move || {
            let argv = vec!["promptd".to_string(), "approve".to_string(), payload];
            let response =
                tinshell_ipc::send_call(&client_path, 11, Call::Invoke { argv }).unwrap();
            let _ = tx.send(response);
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while jobs.lock().unwrap().probes.is_empty() && Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
        }
        assert!(service.state.pending_reply.is_some());
        assert!(!service.state.dialog_state().unwrap().visible);
        assert!(rx.try_recv().is_err());
        let probe = jobs.lock().unwrap().probes[0];
        assert_eq!(probe.2, CacheProbePurpose::Initial);
        assert!(service.state.backend.next_deadline_ms().is_some());
        jobs.lock()
            .unwrap()
            .results
            .push_back(WorkerResult::Probed {
                seq: probe.0,
                id: probe.1,
                purpose: probe.2,
                valid: false,
            });
        while !service.state.dialog_state().unwrap().visible && Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
        }
        assert!(service.state.dialog_state().unwrap().entry_visible);
        service
            .state
            .dialog_state_mut()
            .unwrap()
            .type_text("fixture-pass");
        let window = WindowId(1);
        service.state.handle_window_event(
            &WindowEvent::Key {
                window,
                keycode: 0,
                keysym: Some(0xff0d),
                utf8: Some("\r".into()),
                pressed: true,
                modifiers: KeyModifiers::default(),
            },
            10,
        );
        assert_eq!(jobs.lock().unwrap().validations.len(), 1);
        assert_eq!(jobs.lock().unwrap().probes.len(), 1);
        let state = service.state.dialog_state().unwrap();
        assert!(state.validating);
        assert!(state.locked);
        assert!(state.spinner_visible);
        for _ in 0..4 {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
        }
        assert!(rx.try_recv().is_err());
        let job = jobs.lock().unwrap().validations[0];
        jobs.lock()
            .unwrap()
            .results
            .push_back(WorkerResult::Validated {
                seq: job.0,
                id: job.1,
                result: ValidationResult::success(),
            });
        let response = loop {
            if let Ok(response) = rx.try_recv() {
                break response;
            }
            assert!(Instant::now() < deadline, "approval reply never arrived");
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
        };
        let Reply::Json { value } = response.reply else {
            panic!("expected approve envelope");
        };
        assert_eq!(value["decision"], "approve");
        let file = value["passwordFile"].as_str().unwrap();
        assert_eq!(
            std::fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(file).unwrap(), b"fixture-pass\n");
        let _ = std::fs::remove_file(file);
    }
}
