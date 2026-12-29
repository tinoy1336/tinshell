use super::*;
use crate::dialog::{
    ApproveCommand, ApprovePayload, ChoicePayload, ConfirmPayload, FormField, FormPayload,
    InputMode, PromptRequest,
};
use crate::state::{DialogState, FocusTarget, StateStep};
use crate::system::{CACHE_NOTE, ValidationResult};
use std::path::PathBuf;

fn state() -> DialogState {
    DialogState::with_home(PathBuf::from("/tmp"))
}

fn ask_state(mode: InputMode, placeholder: Option<&str>) -> DialogState {
    let mut state = state();
    state
        .open_ask(
            PromptRequest {
                mode,
                title: "Input".into(),
                body: Some("Enter a value".into()),
                placeholder: placeholder.map(ToString::to_string),
            },
            0,
        )
        .unwrap();
    state
}

fn approve_state(cache_valid: Option<bool>) -> DialogState {
    let mut state = state();
    state
        .open_approve(
            ApprovePayload {
                title: Some("Run commands?".into()),
                commands: vec![
                    ApproveCommand {
                        command: "pacman -Syu".into(),
                        justification: Some("update packages".into()),
                    },
                    ApproveCommand {
                        command: "systemctl --user restart tinshell-shell".into(),
                        justification: None,
                    },
                ],
                justification: Some("Apply the update".into()),
                error: None,
                cache_valid,
            },
            0,
        )
        .unwrap();
    state
}

fn approve_error_state(message: &str) -> DialogState {
    let mut state = state();
    state
        .open_approve(
            ApprovePayload {
                title: Some("Run commands?".into()),
                commands: vec![ApproveCommand {
                    command: "echo ok".into(),
                    justification: None,
                }],
                justification: Some("Apply the update".into()),
                error: Some(message.to_string()),
                cache_valid: Some(false),
            },
            0,
        )
        .unwrap();
    state
}

fn confirm_state() -> DialogState {
    let mut state = state();
    state
        .open_confirm(
            ConfirmPayload {
                title: "Continue?".into(),
                body: Some("This action changes the session".into()),
                ok_label: Some("Yes".into()),
                cancel_label: Some("No".into()),
            },
            0,
        )
        .unwrap();
    state
}

fn choice_state(count: usize) -> DialogState {
    let mut state = state();
    let options: Vec<String> = (0..count).map(|index| format!("option {index}")).collect();
    state
        .open_choice(
            ChoicePayload {
                title: "Pick one".into(),
                body: Some("Select an option".into()),
                options,
            },
            0,
        )
        .unwrap();
    state
}

fn form_state() -> DialogState {
    let mut state = state();
    state
        .open_form(
            FormPayload {
                title: "Details".into(),
                body: Some("Fill the fields".into()),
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
                ],
            },
            0,
        )
        .unwrap();
    state.type_text("Ada");
    state
}

fn error_state() -> DialogState {
    let mut state = state();
    state
        .open_approve(
            ApprovePayload {
                title: Some("Approve as root?".into()),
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
    let StateStep::ValidatePassword { id, .. } = step else {
        panic!("expected validation step");
    };
    state.finish_validation(id, ValidationResult::failure("Authentication failure"), 0);
    state
}

fn validating_state() -> DialogState {
    let mut state = state();
    state
        .open_approve(
            ApprovePayload {
                title: Some("Approve as root?".into()),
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
    state.submit(0);
    state
}

fn expired_cache_state() -> DialogState {
    let mut state = state();
    let step = state
        .open_approve(
            ApprovePayload {
                title: Some("Approve as root?".into()),
                commands: vec![ApproveCommand {
                    command: "echo ok".into(),
                    justification: None,
                }],
                justification: None,
                error: None,
                cache_valid: None,
            },
            0,
        )
        .unwrap();
    let StateStep::ProbeCache { id, purpose } = step else {
        panic!("expected initial cache probe");
    };
    state.finish_cache_probe(id, purpose, true, 0);
    let StateStep::ProbeCache { id, purpose } = state.submit(30000) else {
        panic!("expected submit cache probe");
    };
    state.finish_cache_probe(id, purpose, false, 30000);
    state
}

fn expect_png(name: &str, state: &DialogState) -> Vec<u8> {
    let first = render_dialog_png(state, 2.0).unwrap();
    let second = render_dialog_png(state, 2.0).unwrap();
    assert_eq!(first, second, "{name} render is not deterministic");
    assert!(
        first.starts_with(&[0x89, b'P', b'N', b'G']),
        "{name} is not PNG"
    );
    if let Ok(dir) = std::env::var("TINSHELL_PROMPTD_RENDER_DIR") {
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{name}.png"));
        let _ = std::fs::write(path, &first);
    }
    first
}

#[test]
fn every_dialog_kind_and_error_state_renders_deterministically() {
    let mut text_state = ask_state(InputMode::Text, Some("/tmp/example"));
    text_state.type_text("/tmp/example.txt");
    let states: Vec<(&str, DialogState)> = vec![
        ("promptd-ask-masked", ask_state(InputMode::Masked, None)),
        (
            "promptd-ask-text",
            ask_state(InputMode::Text, Some("/tmp/example")),
        ),
        ("promptd-ask-number", ask_state(InputMode::Number, None)),
        ("promptd-approve-password", approve_state(Some(false))),
        ("promptd-approve-cache", approve_state(Some(true))),
        ("promptd-approve-validating", validating_state()),
        ("promptd-approve-expired", expired_cache_state()),
        ("promptd-approve-error", error_state()),
        (
            "promptd-approve-payload-error",
            approve_error_state("Previous approval failed"),
        ),
        ("promptd-confirm", confirm_state()),
        ("promptd-choice", choice_state(4)),
        ("promptd-choice-scroll", choice_state(30)),
        ("promptd-form", form_state()),
        ("promptd-long-text", text_state),
    ];
    for (name, state) in &states {
        let _ = expect_png(name, state);
    }
    let error = render_dialog_png(&error_state(), 2.0).unwrap();
    let password = render_dialog_png(&approve_state(Some(false)), 2.0).unwrap();
    assert_ne!(error, password, "error state must paint the red entry");
    let validating = render_dialog_png(&validating_state(), 2.0).unwrap();
    assert_ne!(validating, password, "validation spinner must paint");
    let cache = render_dialog_png(&approve_state(Some(true)), 2.0).unwrap();
    assert_ne!(cache, password, "cache note must paint");
    let expired = expired_cache_state();
    assert_eq!(
        expired.note.as_ref().unwrap().text,
        crate::system::CACHE_EXPIRED_NOTE
    );
    assert!(expired.note.as_ref().unwrap().warn);
    let expired_png = render_dialog_png(&expired, 2.0).unwrap();
    assert_ne!(expired_png, password, "expired note must paint");
}

#[test]
fn layout_uses_documented_tokens_and_geometry() {
    let mut masked = ask_state(InputMode::Masked, None);
    let layout = dialog_layout(&masked);
    assert_eq!(layout.width, DIALOG_WIDTH);
    assert_eq!(layout.card.x, 0.0);
    assert_eq!(layout.card.y, 0.0);
    assert_eq!(layout.card.width, DIALOG_WIDTH);
    assert_eq!(layout.title.x, CARD_PADDING);
    assert_eq!(layout.title.y, CARD_PADDING);
    assert_eq!(layout.title.width, DIALOG_WIDTH - CARD_PADDING * 2.0);
    let row = layout.entry_row.unwrap();
    assert!(row.width >= ENTRY_MIN_WIDTH * 0.9);
    assert!(row.height > 34.0);
    let entry = layout.entry.unwrap();
    assert!(entry.height > 26.0);
    assert!(layout.eye_visible);
    for glyph in &layout.glyphs {
        assert!(glyph.rect.width > 10.0);
        assert!(glyph.rect.height > 26.0);
    }
    assert!(layout.actions.is_none());
    assert_eq!(layout.card.bottom(), layout.height);

    masked.toggle_eye();
    let layout = dialog_layout(&masked);
    let eye = layout
        .glyphs
        .iter()
        .find(|glyph| glyph.id == ID_EYE)
        .unwrap();
    assert_eq!(eye.kind, GlyphKind::EyeOpen);

    let confirm = dialog_layout(&confirm_state());
    assert!(confirm.action_labels.is_empty());
    assert!(confirm.entry.is_none());
    assert!(confirm.actions.is_some());

    let form = dialog_layout(&form_state());
    assert_eq!(form.form_rows.len(), 2);
    assert!(form.form_rows[0].row.height >= 24.0);
    assert!(form.form_rows[0].label.width >= FORM_LABEL_MIN_WIDTH * 0.9);
    assert!(form.form_rows[0].field.x > form.form_rows[0].label.x);
}

#[test]
fn scrolling_lists_cap_at_320_and_clamp_offset() {
    let mut state = choice_state(30);
    let layout = dialog_layout(&state);
    let list = layout.list.unwrap();
    assert!(list.height <= COMMANDS_MAX_HEIGHT);
    assert!(layout.list_content > list.height);
    state.choice_scroll = 100000.0;
    let layout = dialog_layout(&state);
    assert_eq!(
        layout.list_scroll,
        layout.list_content - layout.list.unwrap().height
    );
    let short = dialog_layout(&choice_state(2));
    assert!(short.list.unwrap().height < COMMANDS_MAX_HEIGHT);
}

#[test]
fn palette_tokens_match_promptd_stylesheet_values() {
    assert_eq!(BODY_COLOUR, (201, 201, 201));
    assert_eq!(ERROR_COLOUR, (255, 107, 107));
    assert_eq!(WARNING_COLOUR, (240, 179, 90));
    assert_eq!(ACCENT_COLOUR, (138, 181, 247));
    let warning = warning_paint();
    assert!((warning.a - 1.0).abs() < f64::EPSILON);
    let frame = render_dialog_frame(&approve_state(Some(false)), 2.0).unwrap();
    assert_eq!(frame.width, (DIALOG_WIDTH * 2.0) as i32);
    let centre_x = frame.width / 2;
    let bottom_y = frame.height - 8;
    let offset = (bottom_y * frame.stride + centre_x * 4) as usize;
    let alpha = frame.data[offset + 3];
    assert!((120..=136).contains(&alpha), "card panel alpha was {alpha}");
}

#[test]
fn approve_payload_error_renders_as_visible_text() {
    let with_error = approve_error_state("Previous approval failed");
    let layout = dialog_layout(&with_error);
    let rect = layout.approve_error.expect("error line has a layout rect");
    assert_eq!(rect.x, CARD_PADDING);
    assert_eq!(rect.width, DIALOG_WIDTH - CARD_PADDING * 2.0);
    assert!(rect.height > 0.0);
    let mut without_error = approve_error_state("Previous approval failed");
    without_error.approve_error = None;
    assert!(layout.height > dialog_layout(&without_error).height);
    let with_png = render_dialog_png(&with_error, 2.0).unwrap();
    let without_png = render_dialog_png(&without_error, 2.0).unwrap();
    assert_ne!(with_png, without_png);
    let _ = expect_png("promptd-approve-payload-error", &with_error);
}

#[test]
fn layout_cache_reuses_geometry_and_invalidates_on_content_changes() {
    let mut state = approve_state(Some(false));
    let before = layout_build_count();
    let first = dialog_layout(&state);
    assert_eq!(layout_build_count(), before + 1);
    let fingerprint = layout_fingerprint(&state);
    state.pointer_move(Point::new(5.0, 5.0));
    state.insert_char('x');
    assert_eq!(layout_fingerprint(&state), fingerprint);
    assert_eq!(dialog_layout(&state), first);
    assert_eq!(dialog_layout(&state), first);
    assert_eq!(layout_build_count(), before + 1);
    state.title = "A much longer approval title that changes the card width".into();
    assert_ne!(layout_fingerprint(&state), fingerprint);
    let changed = dialog_layout(&state);
    assert_ne!(changed.width, first.width);
    assert_eq!(layout_build_count(), before + 2);
    let expected = calculate_dialog_layout(&state);
    assert_eq!(changed, expected);
}

#[test]
fn cached_frame_surface_matches_direct_render_pixels() {
    let state = approve_state(Some(false));
    let frame = render_dialog_frame(&state, 2.0).unwrap();
    let cached = surface_from_frame(&frame).unwrap();
    let direct = render_dialog_surface(&state, 2.0).unwrap();
    let mut cached_data = Vec::new();
    cached
        .with_data(|data| cached_data.extend_from_slice(data))
        .unwrap();
    let mut direct_data = Vec::new();
    direct
        .with_data(|data| direct_data.extend_from_slice(data))
        .unwrap();
    assert_eq!(cached_data, direct_data);
    assert_eq!(cached_data, frame.data);
}

#[test]
fn validation_spinner_renders_at_distinct_phases() {
    let mut state = validating_state();
    let base = render_dialog_png(&state, 2.0).unwrap();
    let base_fingerprint = visual_fingerprint(&state);
    state.tick(16);
    assert!(state.spinner_angle() > 0.0);
    assert_ne!(visual_fingerprint(&state), base_fingerprint);
    let rotated = render_dialog_png(&state, 2.0).unwrap();
    assert_ne!(base, rotated, "rotating spinner must change the frame");
    let same = render_dialog_png(&state, 2.0).unwrap();
    assert_eq!(rotated, same, "a fixed phase renders deterministically");
}

#[test]
fn visual_fingerprint_tracks_hover_and_entry_text() {
    let mut state = approve_state(Some(false));
    let base = visual_fingerprint(&state);
    state.pointer_move(Point::new(5.0, 5.0));
    assert_eq!(visual_fingerprint(&state), base);
    state.insert_char('x');
    assert_ne!(visual_fingerprint(&state), base);
    let after_text = visual_fingerprint(&state);
    let confirm = glyph_centre(&state, ID_CONFIRM).unwrap();
    state.pointer_move(confirm);
    assert_ne!(visual_fingerprint(&state), after_text);
    let hovered = visual_fingerprint(&state);
    state.pointer_move(confirm);
    assert_eq!(visual_fingerprint(&state), hovered);
}

#[test]
fn cache_note_renders_and_resets_before_other_kinds() {
    let mut state = approve_state(Some(true));
    let layout = dialog_layout(&state);
    assert!(layout.note.is_some());
    assert_eq!(state.note.as_ref().unwrap().text, CACHE_NOTE);
    assert!(layout.entry.is_none());
    state.cancel(0);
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
    let layout = dialog_layout(&state);
    assert!(layout.note.is_none());
}

fn frame_pixel(frame: &RenderedFrame, x: i32, y: i32) -> [u8; 4] {
    let offset = (y * frame.stride + x * 4) as usize;
    let raw = u32::from_ne_bytes([
        frame.data[offset],
        frame.data[offset + 1],
        frame.data[offset + 2],
        frame.data[offset + 3],
    ]);
    [
        ((raw >> 16) & 0xff) as u8,
        ((raw >> 8) & 0xff) as u8,
        (raw & 0xff) as u8,
        ((raw >> 24) & 0xff) as u8,
    ]
}

fn bright_accent_pixels(frame: &RenderedFrame, rect: Rect) -> usize {
    let mut count = 0usize;
    let x0 = rect.x.ceil() as i32;
    let x1 = rect.right().floor() as i32;
    let y0 = rect.y.ceil() as i32;
    let y1 = rect.bottom().floor() as i32;
    for y in y0..y1 {
        for x in x0..x1 {
            let [r, g, b, a] = frame_pixel(frame, x, y);
            if a > 150
                && b > 110
                && i32::from(b) > i32::from(r) + 30
                && i32::from(g) > i32::from(r) + 10
            {
                count += 1;
            }
        }
    }
    count
}

#[test]
fn focused_entry_draws_visible_caret_and_hides_it_unfocused() {
    let mut state = ask_state(InputMode::Text, None);
    state.entry.set_text("alpha");
    state.focus = FocusTarget::Entry;
    let focused = render_dialog_frame(&state, 1.0).unwrap();
    let entry = focused.layout.entry.unwrap();
    assert!(bright_accent_pixels(&focused, entry) > 0);
    state.focus = FocusTarget::None;
    let unfocused = render_dialog_frame(&state, 1.0).unwrap();
    assert_eq!(bright_accent_pixels(&unfocused, entry), 0);
    state.focus = FocusTarget::Entry;
    state.entry.select_all();
    let selected = render_dialog_frame(&state, 1.0).unwrap();
    assert_ne!(selected.data, unfocused.data);
    assert_ne!(selected.data, focused.data);

    let mut masked = ask_state(InputMode::Masked, None);
    masked.entry.set_text("secret");
    masked.focus = FocusTarget::Entry;
    let masked_frame = render_dialog_frame(&masked, 1.0).unwrap();
    let entry = masked_frame.layout.entry.unwrap();
    assert!(bright_accent_pixels(&masked_frame, entry) > 0);
    assert_eq!(masked.entry_display(), "******");

    let mut long = ask_state(InputMode::Masked, None);
    long.entry
        .set_text("fixture-password-0123456789-abcdefghijklmnopqrstuvwxyz");
    long.focus = FocusTarget::Entry;
    let long_frame = render_dialog_frame(&long, 1.0).unwrap();
    let entry = long_frame.layout.entry.unwrap();
    assert!(bright_accent_pixels(&long_frame, entry) > 0);
}

#[test]
fn long_entry_follows_cursor_and_keeps_tail_and_selection_visible() {
    let long = "/tmp/fixture/Projects/2026-annual-report-export/very-long-exported-filename-for-layout-checks.png";
    let mut state = ask_state(InputMode::Text, None);
    state.entry.set_text(long);
    state.focus = FocusTarget::Entry;
    let end_png = render_dialog_png(&state, 2.0).unwrap();
    let end_fp = visual_fingerprint(&state);
    state.entry.set_cursor(0);
    assert_ne!(visual_fingerprint(&state), end_fp);
    let start_png = render_dialog_png(&state, 2.0).unwrap();
    assert_ne!(end_png, start_png, "cursor move must scroll a long entry");

    let mut masked = ask_state(InputMode::Masked, None);
    masked
        .entry
        .set_text("fixture-password-0123456789-abcdefghijklmnopqrstuvwxyz");
    masked.focus = FocusTarget::Entry;
    let masked_end = render_dialog_png(&masked, 2.0).unwrap();
    masked.entry.set_cursor(0);
    assert_ne!(masked_end, render_dialog_png(&masked, 2.0).unwrap());

    let len = long.chars().count();
    state.entry.set_selection(0, len);
    let selected = render_dialog_frame(&state, 1.0).unwrap();
    state.entry.clear_selection();
    let plain = render_dialog_frame(&state, 1.0).unwrap();
    let entry = plain.layout.entry.unwrap();
    let x_start = (entry.x + entry.width * 0.7).round() as i32;
    let x_end = (entry.x + entry.width).round() as i32;
    let y_start = (entry.y + 2.0).round() as i32;
    let y_end = (entry.y + entry.height - 2.0).round() as i32;
    let mut tail_diff = 0usize;
    for y in y_start..y_end {
        for x in x_start..x_end {
            let offset = (y * selected.stride + x * 4) as usize;
            if selected.data[offset..offset + 4] != plain.data[offset..offset + 4] {
                tail_diff += 1;
            }
        }
    }
    assert!(
        tail_diff > 0,
        "selection must be visible at the scrolled tail"
    );
}

#[test]
fn saved_path_click_keeps_painted_caret_under_pointer_at_both_scales() {
    let long = "/tmp/fixture/Projects/2026-annual-report-export/very-long-exported-filename-for-layout-checks.md";
    for scale in [1.0_f64, 2.0] {
        let mut state = ask_state(InputMode::Text, Some(long));
        assert_eq!(state.entry.text(), long);
        assert_eq!(state.entry.cursor(), long.chars().count());
        let layout = state.layout();
        let entry = layout.entry.unwrap();
        let click_x = entry.x + entry.width * 0.45;
        let click_y = entry.y + entry.height / 2.0;
        assert!(matches!(
            state.click(Point::new(click_x, click_y), 0),
            StateStep::None
        ));
        let cursor = state.entry.cursor();
        assert!(
            cursor > 0 && cursor < long.chars().count(),
            "click must land inside the scrolled path, got cursor {cursor}"
        );
        let frame = render_dialog_frame(&state, scale).unwrap();
        let entry = frame.layout.entry.unwrap();
        let x0 = (entry.x * scale).floor() as i32;
        let x1 = (entry.right() * scale).ceil() as i32;
        let y0 = (entry.y * scale).floor() as i32;
        let y1 = (entry.bottom() * scale).ceil() as i32;
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut count = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let [r, g, b, a] = frame_pixel(&frame, x, y);
                if a > 150
                    && b > 110
                    && i32::from(b) > i32::from(r) + 30
                    && i32::from(g) > i32::from(r) + 10
                {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    count += 1;
                }
            }
        }
        assert!(count > 0, "scale {scale}: caret should paint inside entry");
        let caret_x = f64::from(min_x + max_x) / 2.0 / scale;
        assert!(
            (caret_x - click_x).abs() <= 12.0,
            "scale {scale}: clicked x {click_x} painted caret at {caret_x}"
        );
        state.pointer_release();
    }
}

#[test]
fn long_approve_matches_live_card_width_wrapping_and_height() {
    let mut state = state();
    state
            .open_approve(
                ApprovePayload {
                    title: Some("Approve as root?".into()),
                    commands: vec![
                        ApproveCommand {
                            command: "sudo /usr/local/bin/very-long-command-path-with-arguments --option=value --another-option=another-value /var/lib/some/deeply/nested/path".into(),
                            justification: Some("A long justification sentence explaining why this command needs to run with elevated privileges on the machine.".into()),
                        },
                        ApproveCommand {
                            command: "systemctl restart very-long-service-name.service".into(),
                            justification: Some("Restart the service to apply the updated configuration.".into()),
                        },
                        ApproveCommand {
                            command: "pacman -Syu --noconfirm".into(),
                            justification: Some("Update installed packages".into()),
                        },
                        ApproveCommand {
                            command: "rm -rf /tmp/long-approved-operation".into(),
                            justification: Some("Remove temporary files".into()),
                        },
                        ApproveCommand {
                            command: "echo done".into(),
                            justification: Some("Confirm completion".into()),
                        },
                    ],
                    justification: Some("Allow this request to run as root?".into()),
                    error: None,
                    cache_valid: Some(false),
                },
                0,
            )
            .unwrap();
    state.entry.set_text("fixture-password");
    let layout = dialog_layout(&state);
    assert_eq!(layout.width, DIALOG_WIDTH);
    assert_eq!(layout.height, 401.0);
    let (width, height) = crate::ui::dialog_surface_size(&state);
    assert_eq!((width, height), (364.0, 401.0));
    let png = render_dialog_png(&state, 2.0).unwrap();
    assert_eq!(png, render_dialog_png(&state, 2.0).unwrap());
}

#[test]
fn entry_context_menu_expands_the_surface_and_renders_tracked_hover() {
    use tinshell_ui::{TextEditCapabilities, TextEditCommand, TextEditMenuState};
    let mut state = ask_state(InputMode::Text, None);
    state.type_text("alpha");
    state.entry.select_all();
    let layout = dialog_layout(&state);
    let base = render_dialog_png(&state, 2.0).unwrap();
    assert_eq!(
        crate::ui::dialog_surface_size(&state),
        (layout.width, layout.height)
    );
    let mut menu = TextEditMenuState::new(
        Point::new(80.0, 60.0),
        TextEditCapabilities::from_text(true, true, true, true),
    );
    menu.hovered = Some(TextEditCommand::Copy);
    state.context_menu = Some(menu);
    let (width, height) = crate::ui::dialog_surface_size(&state);
    assert_eq!(width, layout.width);
    assert!(height > layout.height, "menu extends below the dialog card");
    let png = render_dialog_png(&state, 2.0).unwrap();
    assert_ne!(base, png);
    assert_eq!(png, render_dialog_png(&state, 2.0).unwrap());
    let surface = render_dialog_surface(&state, 1.0).unwrap();
    assert_eq!(surface.height() as f64, height.ceil());
    let mut hovered = state.context_menu.clone().unwrap();
    hovered.hovered = Some(TextEditCommand::Cut);
    state.context_menu = Some(hovered);
    assert_ne!(png, render_dialog_png(&state, 2.0).unwrap());
}

fn bright_ink_bbox(
    data: &[u8],
    stride: i32,
    region: (i32, i32, i32, i32),
) -> Option<(i32, i32, i32, i32)> {
    let mut bounds: Option<(i32, i32, i32, i32)> = None;
    for y in region.1.max(0)..region.3 {
        for x in region.0.max(0)..region.2 {
            let offset = (y * stride + x * 4) as usize;
            let b = data[offset];
            let g = data[offset + 1];
            let r = data[offset + 2];
            let a = data[offset + 3];
            if a > 200 && r > 230 && g > 230 && b > 230 {
                bounds = Some(match bounds {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    bounds
}

#[test]
fn dialog_text_and_surface_scale_uniformly_at_1x_and_2x() {
    let state = approve_state(Some(false));
    let layout = dialog_layout(&state);
    assert_eq!(layout.title.x, CARD_PADDING);
    assert_eq!(layout.title.y, CARD_PADDING);
    for scale in [1.0_f64, 2.0] {
        let frame = render_dialog_frame(&state, scale).unwrap();
        assert_eq!(frame.width, (layout.width * scale).round() as i32);
        assert_eq!(frame.height, (layout.height * scale).round() as i32);
        let region = (
            (layout.title.x * scale).floor() as i32,
            (layout.title.y * scale).floor() as i32,
            (layout.title.right() * scale).ceil() as i32,
            (layout.title.bottom() * scale).ceil() as i32,
        );
        let (x0, y0, x1, y1) =
            bright_ink_bbox(&frame.data, frame.stride, region).expect("title ink");
        let dialog_bbox = (x1 - x0 + 1, y1 - y0 + 1);

        let reference = HeadlessSurface::render(RenderTarget::new(200.0, 60.0, scale), |canvas| {
            draw_label(
                canvas,
                Rect::new(0.0, 0.0, 200.0, 60.0),
                &state.title,
                TITLE_SIZE,
                ink_emphasis_paint(),
                None,
                false,
            );
        })
        .unwrap();
        let mut reference_data = Vec::new();
        reference
            .with_data(|bytes| reference_data.extend_from_slice(bytes))
            .unwrap();
        let (rx0, ry0, rx1, ry1) = bright_ink_bbox(
            &reference_data,
            reference.stride(),
            (0, 0, reference.width(), reference.height()),
        )
        .expect("reference title ink");
        let reference_bbox = (rx1 - rx0 + 1, ry1 - ry0 + 1);
        assert!(
            (dialog_bbox.0 - reference_bbox.0).abs() <= 1,
            "scale {scale}: title ink width {} differs from reference {}",
            dialog_bbox.0,
            reference_bbox.0
        );
        assert!(
            (dialog_bbox.1 - reference_bbox.1).abs() <= 1,
            "scale {scale}: title ink height {} differs from reference {}",
            dialog_bbox.1,
            reference_bbox.1
        );
    }
}

#[test]
fn editable_prompt_entries_report_text_cursor_and_buttons_default() {
    let state = ask_state(InputMode::Text, None);
    let layout = dialog_layout(&state);
    let entry = layout.entry.unwrap();
    let hits = layout.hit_map();
    assert_eq!(
        hits.cursor_at(Point::new(
            entry.x + entry.width / 2.0,
            entry.y + entry.height / 2.0
        )),
        tinshell_ui::CursorRole::Text
    );
    let cancel = glyph_centre(&state, ID_CANCEL).unwrap();
    assert_eq!(hits.cursor_at(cancel), tinshell_ui::CursorRole::Default);
    assert_eq!(
        hits.cursor_at(Point::new(2.0, 2.0)),
        tinshell_ui::CursorRole::Default
    );

    let mut form = DialogState::with_home(PathBuf::from("/tmp"));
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
    let layout = dialog_layout(&form);
    let field = layout.form_rows[0].field;
    let hits = layout.hit_map();
    assert_eq!(
        hits.cursor_at(Point::new(
            field.x + field.width / 2.0,
            field.y + field.height / 2.0
        )),
        tinshell_ui::CursorRole::Text
    );
    assert_eq!(
        hits.cursor_at(Point::new(2.0, 2.0)),
        tinshell_ui::CursorRole::Default
    );
}
