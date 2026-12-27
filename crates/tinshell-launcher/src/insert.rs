//! Emoji insertion decision ladder and argv builders.

/// Synthetic typer binary names.
pub(crate) const TYPER_WTYPE: &str = "wtype";
pub(crate) const TYPER_YDOTOOL: &str = "ydotool";

/// Insertion mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertMode {
    Paste,
    Type,
    Copy,
}

impl InsertMode {
    pub fn parse(text: &str) -> Self {
        match text {
            "type" => Self::Type,
            "copy" => Self::Copy,
            _ => Self::Paste,
        }
    }
}

/// Synthetic typer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typer {
    Wtype,
    Ydotool,
}

impl Typer {
    pub fn parse(text: &str) -> Self {
        if text == TYPER_YDOTOOL {
            Self::Ydotool
        } else {
            Self::Wtype
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Wtype => TYPER_WTYPE,
            Self::Ydotool => TYPER_YDOTOOL,
        }
    }
}

/// Paste chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteChord {
    CtrlV,
    CtrlShiftV,
}

/// Focused window snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetInfo {
    pub address: String,
    pub class: String,
}

/// Settings read from the launcher config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertSettings {
    pub mode: InsertMode,
    pub prefer_typer: Typer,
    pub terminal_classes: Vec<String>,
    pub restore_clipboard: bool,
    pub delay_ms: u64,
    pub restore_delay_ms: u64,
}

/// One insertion attempt's inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertRequest {
    pub glyph: String,
    pub mode: InsertMode,
    pub prefer_typer: Typer,
    pub terminal_classes: Vec<String>,
    pub restore_clipboard: bool,
    pub target_before: Option<TargetInfo>,
    pub target_after: Option<TargetInfo>,
    pub wtype_available: bool,
    pub ydotool_available: bool,
}

/// Planned action before any effect runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertAction {
    Paste {
        typer: Typer,
        chord: PasteChord,
        reason: String,
    },
    Type {
        typer: Typer,
        reason: String,
    },
    Copy {
        reason: String,
    },
}

/// Outcome after clipboard and injection effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertOutcome {
    pub action: InsertAction,
    pub injected_argv: Option<Vec<String>>,
    pub restore_clipboard: bool,
    pub clipboard_written: bool,
}

/// Injected effects.
pub trait InsertDeps {
    fn has_binary(&self, name: &str) -> bool;
    fn copy_to_clipboard(&self, text: &str) -> Result<(), String>;
    fn run(&self, argv: &[String]) -> Result<i32, String>;
}

fn chord_argv(typer: Typer, chord: PasteChord) -> Vec<String> {
    match (typer, chord) {
        (Typer::Wtype, PasteChord::CtrlV) => vec![
            TYPER_WTYPE.into(),
            "-M".into(),
            "ctrl".into(),
            "-k".into(),
            "v".into(),
        ],
        (Typer::Wtype, PasteChord::CtrlShiftV) => vec![
            TYPER_WTYPE.into(),
            "-M".into(),
            "ctrl".into(),
            "-M".into(),
            "shift".into(),
            "-k".into(),
            "v".into(),
        ],
        (Typer::Ydotool, PasteChord::CtrlV) => vec![
            TYPER_YDOTOOL.into(),
            "key".into(),
            "29:1".into(),
            "47:1".into(),
            "47:0".into(),
            "29:0".into(),
        ],
        (Typer::Ydotool, PasteChord::CtrlShiftV) => vec![
            TYPER_YDOTOOL.into(),
            "key".into(),
            "29:1".into(),
            "42:1".into(),
            "47:1".into(),
            "47:0".into(),
            "42:0".into(),
            "29:0".into(),
        ],
    }
}

fn type_argv(typer: Typer, text: &str) -> Vec<String> {
    match typer {
        Typer::Wtype => vec![TYPER_WTYPE.into(), text.to_string()],
        Typer::Ydotool => vec![TYPER_YDOTOOL.into(), "type".into(), text.to_string()],
    }
}

fn available(req: &InsertRequest, typer: Typer) -> bool {
    match typer {
        Typer::Wtype => req.wtype_available,
        Typer::Ydotool => req.ydotool_available,
    }
}

fn pick_typer(req: &InsertRequest) -> Option<Typer> {
    if available(req, req.prefer_typer) {
        return Some(req.prefer_typer);
    }
    let other = match req.prefer_typer {
        Typer::Wtype => Typer::Ydotool,
        Typer::Ydotool => Typer::Wtype,
    };
    available(req, other).then_some(other)
}

fn fallback_typer(req: &InsertRequest, used: Typer) -> Option<Typer> {
    let other = match used {
        Typer::Wtype => Typer::Ydotool,
        Typer::Ydotool => Typer::Wtype,
    };
    available(req, other).then_some(other)
}

/// Choose the action for a request without touching external state.
pub fn plan_insertion(req: &InsertRequest) -> InsertAction {
    if req.mode == InsertMode::Copy {
        return InsertAction::Copy {
            reason: "mode=copy".into(),
        };
    }
    let Some(before) = req
        .target_before
        .as_ref()
        .filter(|target| !target.address.is_empty())
    else {
        return InsertAction::Copy {
            reason: "no target captured before opening".into(),
        };
    };
    let Some(after) = req
        .target_after
        .as_ref()
        .filter(|target| !target.address.is_empty())
    else {
        return InsertAction::Copy {
            reason: "no focused window after closing".into(),
        };
    };
    if after.address != before.address {
        return InsertAction::Copy {
            reason: "focus moved to another window".into(),
        };
    }
    let Some(typer) = pick_typer(req) else {
        return InsertAction::Copy {
            reason: "no typer available (wtype/ydotool)".into(),
        };
    };
    if req.mode == InsertMode::Type {
        return InsertAction::Type {
            typer,
            reason: "direct typing".into(),
        };
    }
    let terminal = req
        .terminal_classes
        .iter()
        .any(|class| class == &after.class);
    InsertAction::Paste {
        typer,
        chord: if terminal {
            PasteChord::CtrlShiftV
        } else {
            PasteChord::CtrlV
        },
        reason: if terminal {
            "terminal target".into()
        } else {
            "window target".into()
        },
    }
}

/// Run the insertion ladder. The glyph reaches the clipboard before any
/// injection attempt, so every degrade path leaves it pasteable.
pub fn execute_insertion(
    deps: &dyn InsertDeps,
    req: &InsertRequest,
    prior_clipboard: Option<&str>,
) -> InsertOutcome {
    let action = plan_insertion(req);
    if let Err(_error) = deps.copy_to_clipboard(&req.glyph) {
        return InsertOutcome {
            action: InsertAction::Copy {
                reason: "clipboard write failed".into(),
            },
            injected_argv: None,
            restore_clipboard: false,
            clipboard_written: false,
        };
    }
    if matches!(action, InsertAction::Copy { .. }) {
        return InsertOutcome {
            action,
            injected_argv: None,
            restore_clipboard: false,
            clipboard_written: true,
        };
    }
    let argv_for = |typer: Typer| match &action {
        InsertAction::Type { .. } => type_argv(typer, &req.glyph),
        InsertAction::Paste { chord, .. } => chord_argv(typer, *chord),
        InsertAction::Copy { .. } => Vec::new(),
    };
    let mut used = match &action {
        InsertAction::Paste { typer, .. } | InsertAction::Type { typer, .. } => *typer,
        InsertAction::Copy { .. } => Typer::Wtype,
    };
    let mut argv = argv_for(used);
    let mut ok = deps.run(&argv).is_ok_and(|exit| exit == 0);
    if !ok && let Some(alt) = fallback_typer(req, used) {
        used = alt;
        argv = argv_for(alt);
        ok = deps.run(&argv).is_ok_and(|exit| exit == 0);
    }
    if !ok {
        return InsertOutcome {
            action: InsertAction::Copy {
                reason: "injection failed — glyph copied".into(),
            },
            injected_argv: None,
            restore_clipboard: false,
            clipboard_written: true,
        };
    }
    let final_action = match action {
        InsertAction::Paste { chord, reason, .. } => InsertAction::Paste {
            typer: used,
            chord,
            reason,
        },
        InsertAction::Type { reason, .. } => InsertAction::Type {
            typer: used,
            reason,
        },
        InsertAction::Copy { reason } => InsertAction::Copy { reason },
    };
    let restore_clipboard = matches!(final_action, InsertAction::Paste { .. })
        && req.restore_clipboard
        && prior_clipboard.is_some();
    InsertOutcome {
        action: final_action,
        injected_argv: Some(argv),
        restore_clipboard,
        clipboard_written: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct StubDeps {
        copies: RefCell<Vec<String>>,
        runs: RefCell<Vec<Vec<String>>>,
        exit_codes: RefCell<Vec<i32>>,
        fail_copy: bool,
    }

    impl InsertDeps for StubDeps {
        fn has_binary(&self, _name: &str) -> bool {
            true
        }
        fn copy_to_clipboard(&self, text: &str) -> Result<(), String> {
            if self.fail_copy {
                return Err("clipboard unavailable".into());
            }
            self.copies.borrow_mut().push(text.to_string());
            Ok(())
        }
        fn run(&self, argv: &[String]) -> Result<i32, String> {
            self.runs.borrow_mut().push(argv.to_vec());
            Ok(self.exit_codes.borrow_mut().remove(0))
        }
    }

    fn request() -> InsertRequest {
        InsertRequest {
            glyph: "😀".into(),
            mode: InsertMode::Paste,
            prefer_typer: Typer::Wtype,
            terminal_classes: vec!["kitty".into()],
            restore_clipboard: true,
            target_before: Some(TargetInfo {
                address: "0x1".into(),
                class: "firefox".into(),
            }),
            target_after: Some(TargetInfo {
                address: "0x1".into(),
                class: "firefox".into(),
            }),
            wtype_available: true,
            ydotool_available: true,
        }
    }

    fn stub_deps() -> StubDeps {
        StubDeps {
            copies: RefCell::new(Vec::new()),
            runs: RefCell::new(Vec::new()),
            exit_codes: RefCell::new(vec![0, 0]),
            fail_copy: false,
        }
    }

    #[test]
    fn copy_floor_runs_first_and_window_paste_uses_ctrl_v() {
        let deps = stub_deps();
        let outcome = execute_insertion(&deps, &request(), Some("prior"));
        assert_eq!(deps.copies.borrow().as_slice(), ["😀"]);
        assert_eq!(
            outcome.injected_argv,
            Some(vec![
                "wtype".into(),
                "-M".into(),
                "ctrl".into(),
                "-k".into(),
                "v".into()
            ])
        );
        assert!(outcome.restore_clipboard);
    }

    #[test]
    fn terminal_paste_uses_ctrl_shift_v_and_type_mode_has_no_restore() {
        let mut req = request();
        req.target_after.as_mut().unwrap().class = "kitty".into();
        let deps = stub_deps();
        let outcome = execute_insertion(&deps, &req, Some("prior"));
        assert_eq!(
            outcome.injected_argv,
            Some(vec![
                "wtype".into(),
                "-M".into(),
                "ctrl".into(),
                "-M".into(),
                "shift".into(),
                "-k".into(),
                "v".into()
            ])
        );
        let mut typed = request();
        typed.mode = InsertMode::Type;
        typed.prefer_typer = Typer::Ydotool;
        let deps = stub_deps();
        let outcome = execute_insertion(&deps, &typed, Some("prior"));
        assert_eq!(
            outcome.injected_argv,
            Some(vec!["ydotool".into(), "type".into(), "😀".into()])
        );
        assert!(!outcome.restore_clipboard);
    }

    #[test]
    fn uncertain_target_and_missing_typer_degrade_to_copy() {
        let mut moved = request();
        moved.target_after.as_mut().unwrap().address = "0x2".into();
        let deps = stub_deps();
        let outcome = execute_insertion(&deps, &moved, None);
        assert_eq!(deps.copies.borrow().as_slice(), ["😀"]);
        assert!(outcome.injected_argv.is_none());
        assert!(matches!(outcome.action, InsertAction::Copy { .. }));

        let mut no_typer = request();
        no_typer.wtype_available = false;
        no_typer.ydotool_available = false;
        let deps = stub_deps();
        let outcome = execute_insertion(&deps, &no_typer, None);
        assert!(outcome.injected_argv.is_none());
        assert_eq!(deps.copies.borrow().as_slice(), ["😀"]);
    }

    #[test]
    fn failed_typer_falls_back_once_and_then_copy() {
        let deps = stub_deps();
        *deps.exit_codes.borrow_mut() = vec![1, 0];
        let outcome = execute_insertion(&deps, &request(), None);
        assert_eq!(deps.runs.borrow().len(), 2);
        assert_eq!(deps.runs.borrow()[1][0], "ydotool");
        assert!(matches!(
            outcome.action,
            InsertAction::Paste {
                typer: Typer::Ydotool,
                ..
            }
        ));

        let deps = stub_deps();
        *deps.exit_codes.borrow_mut() = vec![1, 1];
        let outcome = execute_insertion(&deps, &request(), None);
        assert_eq!(deps.runs.borrow().len(), 2);
        assert!(outcome.injected_argv.is_none());
        assert!(matches!(outcome.action, InsertAction::Copy { .. }));
    }

    #[test]
    fn clipboard_failure_never_injects() {
        let mut deps = stub_deps();
        deps.fail_copy = true;
        let outcome = execute_insertion(&deps, &request(), None);
        assert!(deps.runs.borrow().is_empty());
        assert!(!outcome.clipboard_written);
    }
}
