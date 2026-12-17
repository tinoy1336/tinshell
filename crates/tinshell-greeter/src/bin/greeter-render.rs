//! Renders deterministic greeter login and lock states for harness comparison.

use std::path::PathBuf;

use tinshell_greeter::login::{CardFocus, LoginCardState};
use tinshell_greeter::render::{CardScene, ScreenScene, render_screen_png};
use tinshell_greeter::sessions::{SessionEntry, SessionType};
use tinshell_greeter::theme::GreeterPalette;

fn sessions() -> Vec<SessionEntry> {
    vec![
        SessionEntry::new(
            "hyprland.desktop",
            "Hyprland",
            vec!["Hyprland".into()],
            "Hyprland",
            SessionType::Wayland,
        ),
        SessionEntry::new(
            "sway.desktop",
            "Sway",
            vec!["sway".into()],
            "sway",
            SessionType::Wayland,
        ),
    ]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("/tmp/tinshell-greeter-renders");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--out" {
            out = PathBuf::from(args.next().ok_or("--out requires a directory")?);
        } else {
            return Err(format!("unknown argument: {arg}").into());
        }
    }
    std::fs::create_dir_all(&out)?;
    let settings = tinshell_greeter::config::GreeterSettings::default();
    let palette = GreeterPalette::mirrored_defaults();
    let scenarios: [(&str, bool, &str, &str, Option<&str>); 6] = [
        ("greeter-login-empty", false, "", "", None),
        ("greeter-login-typing", false, "fixture-user", "", None),
        (
            "greeter-login-error",
            false,
            "fixture-user",
            "fixture-password",
            Some("Authentication failed"),
        ),
        ("greeter-lock-prompt", true, "fixture-user", "", None),
        (
            "greeter-lock-typing",
            true,
            "fixture-user",
            "fixture-password",
            None,
        ),
        (
            "greeter-lock-error",
            true,
            "fixture-user",
            "fixture-password",
            Some("Wrong password"),
        ),
    ];
    for (name, lock, user, password, error) in scenarios {
        let mut state = LoginCardState::new(lock, "", "", sessions(), Some(0));
        state.user.set_text(user);
        state.password.set_text(password);
        if name == "greeter-login-typing" {
            state.user.move_home();
        }
        if matches!(
            name,
            "greeter-lock-typing" | "greeter-lock-error" | "greeter-login-error"
        ) {
            state.password.move_home();
        }
        state.focus = if lock {
            CardFocus::Password
        } else if user.is_empty() || name == "greeter-login-typing" {
            CardFocus::User
        } else {
            CardFocus::Password
        };
        if let Some(message) = error {
            state.auth_failed(message, None);
        }
        let scene = ScreenScene {
            card: CardScene {
                state: &state,
                settings: &settings,
                palette: &palette,
                clock_time: "12:00".into(),
                clock_date: "Thu, Jan 1".into(),
                focus: state.focus,
                hovered: None,
                password_visible: false,
                unlocking: 0.0,
            },
            width: 1440.0,
            height: 900.0,
            lock_background: lock,
            wallpaper_path: None,
            strip: None,
        };
        let bytes = render_screen_png(&scene, 2.0)?;
        std::fs::write(out.join(format!("{name}.png")), bytes)?;
    }
    Ok(())
}
