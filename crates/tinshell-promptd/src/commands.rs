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
#[path = "commands_tests.rs"]
mod tests;
