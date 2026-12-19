//! Production renderer checks against committed v1 reference images.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use crate::dialog::{
    ApproveCommand, ApprovePayload, ChoicePayload, ConfirmPayload, FormField, FormPayload,
    InputMode, PromptRequest,
};
use crate::render::{ID_CONFIRM, render_dialog_png};
use crate::state::{DialogState, FocusTarget, NoteLine};

const FIXED_NOW_MS: u64 = 1_767_268_800_000;

fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
    let surface = cairo::ImageSurface::create_from_png(&mut Cursor::new(bytes)).unwrap();
    let width = surface.width();
    let height = surface.height();
    let stride = surface.stride();
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    surface
        .with_data(|data| {
            for y in 0..height {
                let row = (y * stride) as usize;
                rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
            }
        })
        .unwrap();
    (width, height, rgba)
}

fn compare_expected(name: &str, actual_png: &[u8]) {
    let expected_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/expected/v1")
        .join(format!("{name}.png"));
    let expected_bytes = std::fs::read(&expected_path).unwrap_or_else(|error| {
        panic!("{name}: missing expected image {expected_path:?}: {error}")
    });
    let (expected_w, expected_h, expected_pixels) = decode(&expected_bytes);
    let (actual_w, actual_h, actual_pixels) = decode(actual_png);
    assert_eq!(
        (actual_w, actual_h),
        (expected_w, expected_h),
        "{name}: dimension mismatch"
    );
    let differing = expected_pixels
        .chunks_exact(4)
        .zip(actual_pixels.chunks_exact(4))
        .filter(|(left, right)| left != right)
        .count();
    assert_eq!(differing, 0, "{name}: differing pixels");
}

fn new_state() -> DialogState {
    DialogState::with_home(PathBuf::from("/tmp/fixture"))
}

fn ask(mode: InputMode, title: &str, body: &str) -> DialogState {
    let mut state = new_state();
    state
        .open_ask(
            PromptRequest {
                mode,
                title: title.to_string(),
                body: Some(body.to_string()),
                placeholder: None,
            },
            FIXED_NOW_MS,
        )
        .expect("ask dialog opens");
    state
}

fn form_payload() -> FormPayload {
    FormPayload {
        title: "Edit values".into(),
        body: Some("Fill in the fixture fields.".into()),
        fields: vec![
            FormField {
                key: "name".into(),
                label: "Name".into(),
                masked: false,
            },
            FormField {
                key: "secret".into(),
                label: "Secret".into(),
                masked: true,
            },
            FormField {
                key: "path".into(),
                label: "Path".into(),
                masked: false,
            },
        ],
    }
}

fn empty_form() -> DialogState {
    let mut state = new_state();
    state
        .open_form(form_payload(), FIXED_NOW_MS)
        .expect("form dialog opens");
    state
}

fn confirm_state() -> DialogState {
    let mut state = new_state();
    state
        .open_confirm(
            ConfirmPayload {
                title: "Confirm action".into(),
                body: Some("Run the fixture action?".into()),
                ok_label: Some("Run".into()),
                cancel_label: Some("Cancel".into()),
            },
            FIXED_NOW_MS,
        )
        .expect("confirm dialog opens");
    state
}

fn choice_state() -> DialogState {
    let mut state = new_state();
    state
        .open_choice(
            ChoicePayload {
                title: "Choose an option".into(),
                body: Some("Pick one fixture item.".into()),
                options: vec![
                    "First option".into(),
                    "Second option".into(),
                    "Third option".into(),
                ],
            },
            FIXED_NOW_MS,
        )
        .expect("choice dialog opens");
    state
}

fn approve(cache_valid: bool) -> DialogState {
    let mut state = new_state();
    let payload = if cache_valid {
        ApprovePayload {
            title: Some("Approve as root?".into()),
            commands: vec![ApproveCommand {
                command: "pacman -Syu".into(),
                justification: Some("Update installed packages".into()),
            }],
            justification: Some("Allow this request to run as root?".into()),
            error: None,
            cache_valid: Some(true),
        }
    } else {
        ApprovePayload {
            title: Some("Approve as root?".into()),
            commands: vec![
                ApproveCommand {
                    command: "pacman -Syu".into(),
                    justification: Some("Update installed packages".into()),
                },
                ApproveCommand {
                    command: "systemctl restart sshd".into(),
                    justification: None,
                },
            ],
            justification: Some("Allow this request to run as root?".into()),
            error: None,
            cache_valid: Some(false),
        }
    };
    state
        .open_approve(payload, FIXED_NOW_MS)
        .expect("approve dialog opens");
    state
}

fn scenarios() -> Vec<(String, DialogState)> {
    let mut states: Vec<(String, DialogState)> = Vec::new();
    states.push((
        "promptd-askpass-default".into(),
        ask(
            InputMode::Masked,
            "Password required",
            "Enter the password.",
        ),
    ));
    let mut askpass_focus = ask(
        InputMode::Masked,
        "Password required",
        "Enter the password.",
    );
    askpass_focus.focus = FocusTarget::Entry;
    states.push(("promptd-askpass-focus-input".into(), askpass_focus));
    let mut askpass_hover = ask(
        InputMode::Masked,
        "Password required",
        "Enter the password.",
    );
    askpass_hover.hovered_action = Some(ID_CONFIRM);
    states.push(("promptd-askpass-button-hover".into(), askpass_hover));
    let mut typed = ask(
        InputMode::Masked,
        "Password required",
        "Enter the password.",
    );
    typed.entry.set_text("fixture-password");
    states.push(("promptd-askpass-typed".into(), typed));

    states.push((
        "promptd-input-default".into(),
        ask(InputMode::Text, "Input", "Enter a value."),
    ));
    let mut input_focus = ask(InputMode::Text, "Input", "Enter a value.");
    input_focus.focus = FocusTarget::Entry;
    states.push(("promptd-input-focus-input".into(), input_focus));
    let mut input_hover = ask(InputMode::Text, "Input", "Enter a value.");
    input_hover.hovered_action = Some(ID_CONFIRM);
    states.push(("promptd-input-button-hover".into(), input_hover));
    let mut typed = ask(InputMode::Text, "Input", "Enter a value.");
    typed.entry.set_text("fixture value");
    states.push(("promptd-input-typed".into(), typed));

    let mut wrong = ask(InputMode::Masked, "Password required", "Wrong password");
    wrong.entry.set_text("wrong-password");
    wrong.entry_red_error = true;
    states.push(("promptd-wrong-password".into(), wrong));

    let mut approve_default = approve(false);
    approve_default.entry.set_text("fixture-password");
    states.push(("promptd-approve-default".into(), approve_default));
    let mut approve_focus = approve(false);
    approve_focus.focus = FocusTarget::Entry;
    states.push(("promptd-approve-focus-input".into(), approve_focus));
    let mut approve_hover = approve(false);
    approve_hover.hovered_action = Some(ID_CONFIRM);
    states.push(("promptd-approve-button-hover".into(), approve_hover));
    let mut approve_typed = approve(false);
    approve_typed.entry.set_text("fixture value");
    approve_typed.selection = Some((0, "fixture value".len()));
    states.push(("promptd-approve-typed".into(), approve_typed));
    states.push(("promptd-approve-cached".into(), approve(true)));

    let mut long_scroll = new_state();
    long_scroll
        .open_approve(
            ApprovePayload {
                title: Some("Approve as root?".into()),
                commands: (1..=12)
                    .map(|index| ApproveCommand {
                        command: format!("fixture command {index:02}"),
                        justification: (index % 2 == 1)
                            .then(|| "Fixture justification line".into()),
                    })
                    .collect(),
                justification: Some("Allow this request to run as root?".into()),
                error: None,
                cache_valid: Some(false),
            },
            FIXED_NOW_MS,
        )
        .expect("approve dialog opens");
    long_scroll.choice_scroll = 120.0;
    states.push(("promptd-long-body-scroll".into(), long_scroll));

    states.push(("promptd-confirm-default".into(), confirm_state()));
    let mut confirm_hover = confirm_state();
    confirm_hover.hovered_action = Some(ID_CONFIRM);
    states.push(("promptd-confirm-button-hover".into(), confirm_hover));

    states.push(("promptd-choice-default".into(), choice_state()));
    let mut choice_hover = choice_state();
    choice_hover.hovered_action = Some(ID_CONFIRM);
    states.push(("promptd-choice-button-hover".into(), choice_hover));

    let mut choice_empty = new_state();
    choice_empty
        .open_choice(
            ChoicePayload {
                title: "Choose an option".into(),
                body: Some("No fixture items.".into()),
                options: Vec::new(),
            },
            FIXED_NOW_MS,
        )
        .expect("choice dialog opens");
    states.push(("promptd-choice-empty".into(), choice_empty));

    let mut form_focus = empty_form();
    form_focus.focus = FocusTarget::FormField(0);
    states.push(("promptd-form-focus-input".into(), form_focus));
    let mut form_hover = empty_form();
    form_hover.hovered_action = Some(ID_CONFIRM);
    states.push(("promptd-form-button-hover".into(), form_hover));

    let mut form = empty_form();
    form.form_fields[0].input.set_text("fixture note");
    form.form_fields[1].input.set_text("fixture secret");
    form.form_fields[2].input.set_text("/tmp/fixture/note.txt");
    states.push(("promptd-form-default".into(), form));

    let mut form_typed = empty_form();
    form_typed.form_fields[0].input.set_text("fixture value");
    form_typed.form_fields[0].selection = Some((0, "fixture value".len()));
    states.push(("promptd-form-typed".into(), form_typed));

    let auth_title = "Authentication required";
    let auth_body = "A program wants to change system settings. Authenticate to continue.";
    states.push((
        "polkit-approval-pending".into(),
        ask(InputMode::Masked, auth_title, auth_body),
    ));
    let mut masked = ask(InputMode::Masked, auth_title, auth_body);
    masked.entry.set_text("fixture-password");
    states.push(("polkit-password-masked".into(), masked));
    let mut error = ask(InputMode::Masked, auth_title, auth_body);
    error.entry.set_text("wrong-password");
    error.entry_red_error = true;
    error.note = Some(NoteLine {
        text: "Authentication failed — try again".into(),
        warn: true,
    });
    states.push(("polkit-approval-error".into(), error));
    states
}

fn polkit_production_payload_state() -> DialogState {
    let payload = tinshell_polkit::prompt::PromptRequest::for_password(
        "org.freedesktop.policykit.exec",
        "A program wants to change system settings. Authenticate to continue.",
        "",
    );
    let token = payload.payload_base64();
    let decoded = crate::base64::decode_text(&token).expect("polkit payload decodes");
    let value: serde_json::Value = serde_json::from_str(&decoded).expect("payload is JSON");
    let parsed = crate::dialog::parse_input(&value).expect("payload parses as input");
    let mut state = new_state();
    state
        .open_ask(parsed, FIXED_NOW_MS)
        .expect("polkit dialog opens");
    state
}

#[test]
fn polkit_production_payloads_match_v1_reference_pixels() {
    let pending = polkit_production_payload_state();
    compare_expected(
        "polkit-approval-pending",
        &render_dialog_png(&pending, 2.0).unwrap(),
    );
    let mut masked = polkit_production_payload_state();
    masked.entry.set_text("fixture-password");
    compare_expected(
        "polkit-password-masked",
        &render_dialog_png(&masked, 2.0).unwrap(),
    );
    let mut error = polkit_production_payload_state();
    error.entry.set_text("wrong-password");
    error.entry_red_error = true;
    error.note = Some(NoteLine {
        text: "Authentication failed — try again".into(),
        warn: true,
    });
    compare_expected(
        "polkit-approval-error",
        &render_dialog_png(&error, 2.0).unwrap(),
    );
}

#[test]
fn captured_promptd_and_polkit_scenarios_match_v1_reference_pixels() {
    let states = scenarios();
    assert_eq!(states.len(), 27);
    for (name, state) in states {
        let png = render_dialog_png(&state, 2.0).unwrap();
        compare_expected(&name, &png);
    }
}
