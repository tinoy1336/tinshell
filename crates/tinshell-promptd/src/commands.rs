//! Promptd command routes.

use tinshell_app::CommandRegistry;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::PromptdApp;
use crate::dialog::{
    InputMode, PromptRequest, decode_askpass_prompt, decode_json_token, form_values_to_json,
    parse_approve, parse_choice, parse_confirm, parse_form, parse_input,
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
    registry.register(&["askpass"], askpass);
    registry.register(&["approve"], approve);
    registry.register(&["input"], input);
    registry.register(&["confirm"], confirm);
    registry.register(&["choice"], choice);
    registry.register(&["form"], form);
    registry.register(&["close"], close);
}

fn failure_reply(failure: PromptFailure) -> Reply {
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

fn askpass(app: &mut PromptdApp, args: &[String]) -> Reply {
    let prompt = match decode_askpass_prompt(args.first().map(String::as_str)) {
        Ok(prompt) => prompt,
        Err(error) => return payload_error(error),
    };
    let request = PromptRequest {
        mode: InputMode::Masked,
        title: "sudo authentication".to_string(),
        body: Some(prompt),
        placeholder: None,
    };
    match app.backend.ask(request) {
        Ok(password) => Reply::text(password),
        Err(PromptFailure::Cancelled) => Reply::error(ErrorKind::Cancelled, "cancelled"),
        Err(error) => failure_reply(error),
    }
}

fn approve(app: &mut PromptdApp, args: &[String]) -> Reply {
    let value = match decode_json_token(args.first().map(String::as_str), "approve") {
        Ok(value) => value,
        Err(error) => return payload_error(error),
    };
    let payload = match parse_approve(&value) {
        Ok(payload) => payload,
        Err(error) => return payload_error(error),
    };
    match app.backend.approve(payload) {
        Ok(result) => match serde_json::to_value(&result) {
            Ok(value) => Reply::json(value),
            Err(error) => Reply::error(ErrorKind::Internal, error.to_string()),
        },
        Err(PromptFailure::Cancelled) => Reply::error(ErrorKind::Cancelled, "cancelled"),
        Err(error) => failure_reply(error),
    }
}

fn input(app: &mut PromptdApp, args: &[String]) -> Reply {
    let value = match decode_json_token(args.first().map(String::as_str), "input") {
        Ok(value) => value,
        Err(error) => return payload_error(error),
    };
    let payload = match parse_input(&value) {
        Ok(payload) => payload,
        Err(error) => return payload_error(error),
    };
    match app.backend.ask(payload) {
        Ok(text) => Reply::text(text),
        Err(PromptFailure::Cancelled) => Reply::error(ErrorKind::Cancelled, "cancelled"),
        Err(error) => failure_reply(error),
    }
}

fn confirm(app: &mut PromptdApp, args: &[String]) -> Reply {
    let value = match decode_json_token(args.first().map(String::as_str), "confirm") {
        Ok(value) => value,
        Err(error) => return payload_error(error),
    };
    let payload = match parse_confirm(&value) {
        Ok(payload) => payload,
        Err(error) => return payload_error(error),
    };
    match app.backend.confirm(payload) {
        Ok(()) => Reply::text("ok"),
        Err(PromptFailure::Cancelled) => Reply::error(ErrorKind::Cancelled, "cancelled"),
        Err(error) => failure_reply(error),
    }
}

fn choice(app: &mut PromptdApp, args: &[String]) -> Reply {
    let value = match decode_json_token(args.first().map(String::as_str), "choice") {
        Ok(value) => value,
        Err(error) => return payload_error(error),
    };
    let payload = match parse_choice(&value) {
        Ok(payload) => payload,
        Err(error) => return payload_error(error),
    };
    match app.backend.choice(payload) {
        Ok(option) => Reply::text(option),
        Err(PromptFailure::Cancelled) => Reply::error(ErrorKind::Cancelled, "cancelled"),
        Err(error) => failure_reply(error),
    }
}

fn form(app: &mut PromptdApp, args: &[String]) -> Reply {
    let value = match decode_json_token(args.first().map(String::as_str), "form") {
        Ok(value) => value,
        Err(error) => return payload_error(error),
    };
    let payload = match parse_form(&value) {
        Ok(payload) => payload,
        Err(error) => return payload_error(error),
    };
    match app.backend.form(payload) {
        Ok(values) => Reply::json(form_values_to_json(&values)),
        Err(PromptFailure::Cancelled) => Reply::error(ErrorKind::Cancelled, "cancelled"),
        Err(error) => failure_reply(error),
    }
}

fn close(app: &mut PromptdApp, _args: &[String]) -> Reply {
    app.backend.cancel();
    Reply::text("closed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::PromptBackend;
    use crate::base64;
    use crate::dialog::{
        ApprovePayload, ApproveResult, ChoicePayload, ConfirmPayload, FormPayload,
    };
    use serde_json::json;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tinshell_paths::{MapEnv, Paths};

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
        fn ask(&mut self, request: PromptRequest) -> Result<String, PromptFailure> {
            self.calls.borrow_mut().ask.push(request);
            self.ask_result.clone()
        }

        fn approve(&mut self, payload: ApprovePayload) -> Result<ApproveResult, PromptFailure> {
            self.calls.borrow_mut().approve.push(payload);
            self.approve_result.clone()
        }

        fn confirm(&mut self, payload: ConfirmPayload) -> Result<(), PromptFailure> {
            self.calls.borrow_mut().confirm.push(payload);
            self.confirm_result.clone()
        }

        fn choice(&mut self, payload: ChoicePayload) -> Result<String, PromptFailure> {
            self.calls.borrow_mut().choice.push(payload);
            self.choice_result.clone()
        }

        fn form(&mut self, payload: FormPayload) -> Result<Vec<(String, String)>, PromptFailure> {
            self.calls.borrow_mut().form.push(payload);
            self.form_result.clone()
        }

        fn cancel(&mut self) {
            self.calls.borrow_mut().cancel += 1;
        }
    }

    fn app_with(backend: FakeBackend) -> (PromptdApp, Rc<RefCell<Calls>>) {
        let calls = backend.calls.clone();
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
        let mut app = PromptdApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("promptd", "promptd"),
                paths,
            },
            &[],
        )
        .unwrap();
        app.set_backend(backend);
        (app, calls)
    }

    fn app() -> PromptdApp {
        app_with(FakeBackend::default()).0
    }

    fn invoke(app: &mut PromptdApp, argv: &[&str]) -> Reply {
        let registry = app.register_commands();
        let argv: Vec<String> = argv.iter().map(|part| (*part).to_string()).collect();
        registry.invoke(app, &argv)
    }

    fn b64(value: &str) -> String {
        base64::encode(value.as_bytes())
    }

    #[test]
    fn registry_routes_and_closed_schema_reject_every_write() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("promptd", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["promptd".into(), "ping".into()]),
            Reply::text("pong")
        );
        let reply = registry.invoke(
            &mut app,
            &[
                "promptd".into(),
                "config".into(),
                "set".into(),
                "anything".into(),
                "1".into(),
            ],
        );
        assert!(matches!(
            reply,
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "promptd".into(),
                    "config".into(),
                    "get".into(),
                    "anything".into()
                ]
            ),
            Reply::Error {
                error: ErrorKind::UnknownPath,
                message: "unknown path: anything".into()
            }
        );
        assert_eq!(
            invoke(&mut app, &["promptd", "config", "all"]),
            Reply::json(json!({}))
        );
        assert_eq!(
            invoke(&mut app, &["promptd", "config", "reload"]),
            Reply::text("reloaded")
        );
    }

    #[test]
    fn askpass_defaults_prompt_and_returns_password() {
        let (mut app, calls) = app_with(FakeBackend::default());
        assert_eq!(
            invoke(&mut app, &["promptd", "askpass"]),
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
            invoke(&mut app, &["promptd", "askpass", &prompt]),
            Reply::text("answer")
        );
        assert_eq!(
            calls.borrow().ask[1].body.as_deref(),
            Some("[sudo] password for fixture: ")
        );
    }

    #[test]
    fn input_confirm_choice_form_reject_bad_payloads_and_map_cancel() {
        let (mut app, calls) = app_with(FakeBackend::default());
        assert_eq!(
            invoke(&mut app, &["promptd", "input"]),
            Reply::error(ErrorKind::Usage, "usage: input <payload-b64>")
        );
        assert_eq!(
            invoke(&mut app, &["promptd", "input", "!!!"]),
            Reply::error(
                ErrorKind::InvalidValue,
                "bad payload: invalid base64 character"
            )
        );
        assert_eq!(
            invoke(
                &mut app,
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
            invoke(
                &mut app,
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
            invoke(
                &mut app,
                &[
                    "promptd",
                    "input",
                    &b64(r#"{"title":"Name","mode":"number"}"#)
                ]
            ),
            Reply::text("answer")
        );

        assert_eq!(
            invoke(
                &mut app,
                &["promptd", "confirm", &b64(r#"{"body":"no title"}"#)]
            ),
            Reply::error(ErrorKind::InvalidValue, "payload needs a title")
        );
        assert_eq!(
            invoke(
                &mut app,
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
            invoke(
                &mut app,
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
            invoke(
                &mut app,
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
            invoke(
                &mut app,
                &["promptd", "form", &b64(r#"{"title":"Form","fields":[]}"#)]
            ),
            Reply::error(
                ErrorKind::InvalidValue,
                "payload needs a title and a non-empty fields array"
            )
        );
        assert_eq!(
            invoke(
                &mut app,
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
        let (mut app, calls) = app_with(FakeBackend {
            approve_result: Ok(ApproveResult::Approve {
                password_file: Some("/tmp/fixture".into()),
            }),
            ..FakeBackend::default()
        });
        assert_eq!(
            invoke(
                &mut app,
                &["promptd", "approve", &b64(r#"{"commands":[]}"#)]
            ),
            Reply::error(
                ErrorKind::InvalidValue,
                "payload needs a non-empty commands array"
            )
        );
        let payload = r#"{"title":"Run?","commands":[{"command":"echo ok","justification":"why"}],"error":"Previous attempt failed","cacheValid":true}"#;
        let reply = invoke(&mut app, &["promptd", "approve", &b64(payload)]);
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
        let (mut app, _) = app_with(FakeBackend {
            ask_result: Err(PromptFailure::Cancelled),
            ..FakeBackend::default()
        });
        assert_eq!(
            invoke(&mut app, &["promptd", "askpass", &b64("Password:")]),
            Reply::error(ErrorKind::Cancelled, "cancelled")
        );
        let (mut app, _) = app_with(FakeBackend {
            approve_result: Err(PromptFailure::Busy),
            ..FakeBackend::default()
        });
        assert_eq!(
            invoke(
                &mut app,
                &[
                    "promptd",
                    "approve",
                    &b64(r#"{"commands":[{"command":"x"}]}"#)
                ]
            ),
            Reply::error(ErrorKind::Busy, "busy: another prompt is open")
        );
        let (mut app, _) = app_with(FakeBackend {
            confirm_result: Err(PromptFailure::Unavailable("not ready".into())),
            ..FakeBackend::default()
        });
        assert_eq!(
            invoke(
                &mut app,
                &["promptd", "confirm", &b64(r#"{"title":"Go?"}"#)]
            ),
            Reply::error(ErrorKind::Unavailable, "not ready")
        );
        assert_eq!(
            invoke(&mut app, &["promptd", "close"]),
            Reply::text("closed")
        );
        let (mut app, calls) = app_with(FakeBackend::default());
        assert_eq!(
            invoke(&mut app, &["promptd", "close"]),
            Reply::text("closed")
        );
        assert_eq!(calls.borrow().cancel, 1);
    }

    #[test]
    fn default_backend_reports_unavailable() {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-promptd-default-{}-{n}",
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
        let mut default_app = PromptdApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("promptd", "promptd"),
                paths,
            },
            &[],
        )
        .unwrap();
        assert!(matches!(
            invoke(&mut default_app, &["promptd", "askpass"]),
            Reply::Error {
                error: ErrorKind::Unavailable,
                ..
            }
        ));
    }
}
