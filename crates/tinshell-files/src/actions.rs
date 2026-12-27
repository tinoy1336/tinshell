//! Row actions, promptd payloads and external launch fallbacks.

use std::fs;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::fs::{DirEntry, friendly_error_for, is_still_image};

/// What activating one row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowAction {
    Navigate(String),
    Media(String),
    Default(String),
}

/// Resolve the action for a row. Symlinks that point at directories navigate.
pub fn row_action(entry: &DirEntry) -> RowAction {
    if entry.is_dir {
        return RowAction::Navigate(entry.path.clone());
    }
    if entry.is_symlink && fs::metadata(&entry.path).is_ok_and(|meta| meta.is_dir()) {
        return RowAction::Navigate(entry.path.clone());
    }
    if is_still_image(&entry.path) {
        RowAction::Media(entry.path.clone())
    } else {
        RowAction::Default(entry.path.clone())
    }
}

/// Outcome of one external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunResult {
    pub exit: i32,
    pub stdout: String,
}

/// External command execution used by prompts and launches.
pub trait ProcessRunner {
    fn run(&mut self, argv: &[String], timeout_ms: Option<u64>) -> Result<RunResult, String>;
    fn spawn_detached(&mut self, argv: &[String]) -> Result<(), String>;
}

/// Runner backed by the operating system.
#[derive(Debug, Default)]
pub struct SystemRunner;

impl ProcessRunner for SystemRunner {
    fn run(&mut self, argv: &[String], timeout_ms: Option<u64>) -> Result<RunResult, String> {
        let Some((program, args)) = argv.split_first() else {
            return Err("empty command".to_string());
        };
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| friendly_error_for(&error))?;
        let mut reader = child.stdout.take();
        let read_thread = std::thread::Builder::new()
            .name("tinshell-files-stdout".to_string())
            .spawn(move || {
                let mut text = String::new();
                if let Some(pipe) = reader.as_mut() {
                    let _ = pipe.read_to_string(&mut text);
                }
                text
            })
            .map_err(|error| friendly_error_for(&error))?;
        let deadline = timeout_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    let message = friendly_error_for(&error);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(message);
                }
            }
        };
        let stdout = read_thread.join().unwrap_or_default();
        match status {
            Some(status) => Ok(RunResult {
                exit: status.code().unwrap_or(-1),
                stdout,
            }),
            None => Err(format!(
                "subprocess timed out after {}ms",
                timeout_ms.unwrap_or(0)
            )),
        }
    }

    fn spawn_detached(&mut self, argv: &[String]) -> Result<(), String> {
        if argv.is_empty() {
            return Err("empty command".to_string());
        }
        tinshell_app::spawn_detached(argv)
    }
}

/// One outstanding promptd request owned by the files app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptRequest {
    ConfirmTrash {
        window_id: u64,
        path: String,
        display_name: String,
        is_dir: bool,
        use_trash: bool,
    },
    NewFolder {
        window_id: u64,
        dir: String,
    },
}

impl PromptRequest {
    pub fn window_id(&self) -> u64 {
        match self {
            PromptRequest::ConfirmTrash { window_id, .. } => *window_id,
            PromptRequest::NewFolder { window_id, .. } => *window_id,
        }
    }

    /// JSON payload the prompt receives, base64 encoded.
    pub fn payload_b64(&self) -> String {
        let payload = match self {
            PromptRequest::ConfirmTrash {
                display_name,
                is_dir,
                use_trash,
                ..
            } => {
                let body = if *is_dir {
                    format!("{display_name}/")
                } else {
                    display_name.clone()
                };
                if *use_trash {
                    json!({
                        "title": "Move to trash?",
                        "body": body,
                        "okLabel": "Trash",
                        "cancelLabel": "Cancel",
                    })
                } else {
                    json!({
                        "title": "Delete permanently?",
                        "body": body,
                        "okLabel": "Delete",
                        "cancelLabel": "Cancel",
                    })
                }
            }
            PromptRequest::NewFolder { dir, .. } => json!({
                "mode": "text",
                "title": "new folder",
                "body": format!("Create a folder in {dir}"),
                "placeholder": "untitled folder",
            }),
        };
        let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
        encode_base64(text.as_bytes())
    }

    /// Router argv for this prompt.
    pub fn argv(&self, router: &str) -> Vec<String> {
        let verb = match self {
            PromptRequest::ConfirmTrash { .. } => "confirm",
            PromptRequest::NewFolder { .. } => "input",
        };
        vec![
            router.to_string(),
            "promptd".to_string(),
            verb.to_string(),
            self.payload_b64(),
        ]
    }

    /// Status-bar text when the prompt process cannot start.
    pub fn failure_message(&self) -> String {
        match self {
            PromptRequest::ConfirmTrash { use_trash, .. } => {
                if *use_trash {
                    "cannot trash: confirm prompt failed".to_string()
                } else {
                    "cannot delete: confirm prompt failed".to_string()
                }
            }
            PromptRequest::NewFolder { .. } => "cannot create folder: prompt failed".to_string(),
        }
    }
}

/// Standard router location under the user's home.
pub fn router_path(home: &str) -> String {
    crate::fs::join(home, ".local/bin/tinshell-route")
}

/// True when a confirm prompt answered with `ok`.
pub fn confirm_accepted(stdout: &str) -> bool {
    stdout.trim() == "ok"
}

/// Trimmed prompt input; empty or error replies are cancellations.
pub fn prompt_input(stdout: &str) -> Option<String> {
    let out = stdout.trim();
    if out.is_empty() || out.starts_with("error:") {
        None
    } else {
        Some(out.to_string())
    }
}

/// Launch the default application for a path.
pub fn launch_default(path: &str, runner: &mut dyn ProcessRunner) -> Result<(), String> {
    let argv = vec!["xdg-open".to_string(), path.to_string()];
    match runner.spawn_detached(&argv) {
        Ok(()) => Ok(()),
        Err(error) => Err(if error.is_empty() {
            "no default application".to_string()
        } else {
            error
        }),
    }
}

/// Open a still image in the media app and fall back to the default
/// application when the router cannot be spawned. The router runs detached
/// because the Files app lives in the host process whose socket it calls.
pub fn launch_media_then_default(
    path: &str,
    router: &str,
    runner: &mut dyn ProcessRunner,
) -> Result<(), String> {
    let argv = vec![
        router.to_string(),
        "media".to_string(),
        "open".to_string(),
        path.to_string(),
    ];
    match runner.spawn_detached(&argv) {
        Ok(()) => Ok(()),
        Err(_) => launch_default(path, runner),
    }
}

/// Launch one resolved row action.
pub fn launch_row_action(
    action: &RowAction,
    router: &str,
    runner: &mut dyn ProcessRunner,
) -> Result<(), String> {
    match action {
        RowAction::Navigate(_) => Ok(()),
        RowAction::Media(path) => launch_media_then_default(path, router, runner),
        RowAction::Default(path) => launch_default(path, runner),
    }
}

/// Standard base64 encoder with padding.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for chunk in &mut chunks {
        let value = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(TABLE[((value >> 18) & 63) as usize] as char);
        out.push(TABLE[((value >> 12) & 63) as usize] as char);
        out.push(TABLE[((value >> 6) & 63) as usize] as char);
        out.push(TABLE[(value & 63) as usize] as char);
    }
    let rest = chunks.remainder();
    match rest.len() {
        1 => {
            let value = u32::from(rest[0]) << 16;
            out.push(TABLE[((value >> 18) & 63) as usize] as char);
            out.push(TABLE[((value >> 12) & 63) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let value = (u32::from(rest[0]) << 16) | (u32::from(rest[1]) << 8);
            out.push(TABLE[((value >> 18) & 63) as usize] as char);
            out.push(TABLE[((value >> 12) & 63) as usize] as char);
            out.push(TABLE[((value >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::EntryKind;
    use std::collections::VecDeque;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-actions-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry(dir: &str, name: &str, is_dir: bool, is_symlink: bool) -> DirEntry {
        DirEntry {
            name: name.into(),
            display_name: name.into(),
            path: crate::fs::join(dir, name),
            kind: if is_dir {
                EntryKind::Directory
            } else if is_symlink {
                EntryKind::Symlink
            } else {
                EntryKind::File
            },
            is_dir,
            is_symlink,
            is_executable: false,
            hidden: false,
            size: 0,
            modified_ms: 0,
        }
    }

    #[derive(Default)]
    struct RecordingRunner {
        run_results: VecDeque<Result<RunResult, String>>,
        spawn_results: VecDeque<Result<(), String>>,
        runs: Vec<Vec<String>>,
        spawns: Vec<Vec<String>>,
    }

    impl ProcessRunner for RecordingRunner {
        fn run(&mut self, argv: &[String], _timeout_ms: Option<u64>) -> Result<RunResult, String> {
            self.runs.push(argv.to_vec());
            self.run_results.pop_front().unwrap_or(Ok(RunResult {
                exit: 0,
                stdout: String::new(),
            }))
        }

        fn spawn_detached(&mut self, argv: &[String]) -> Result<(), String> {
            self.spawns.push(argv.to_vec());
            self.spawn_results.pop_front().unwrap_or(Ok(()))
        }
    }

    #[test]
    fn row_actions_route_directories_symlinks_images_and_plain_files() {
        let dir = scratch("rows");
        let root = dir.to_string_lossy().into_owned();
        fs::create_dir(dir.join("folder")).unwrap();
        fs::write(dir.join("note.txt"), b"x").unwrap();
        fs::write(dir.join("shot.png"), b"x").unwrap();
        symlink(dir.join("folder"), dir.join("folder-link")).unwrap();
        symlink(dir.join("missing"), dir.join("broken")).unwrap();
        assert_eq!(
            row_action(&entry(&root, "folder", true, false)),
            RowAction::Navigate(crate::fs::join(&root, "folder"))
        );
        assert_eq!(
            row_action(&entry(&root, "folder-link", false, true)),
            RowAction::Navigate(crate::fs::join(&root, "folder-link"))
        );
        assert_eq!(
            row_action(&entry(&root, "note.txt", false, false)),
            RowAction::Default(crate::fs::join(&root, "note.txt"))
        );
        assert_eq!(
            row_action(&entry(&root, "shot.png", false, false)),
            RowAction::Media(crate::fs::join(&root, "shot.png"))
        );
        assert_eq!(
            row_action(&entry(&root, "broken", false, true)),
            RowAction::Default(crate::fs::join(&root, "broken"))
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prompt_payloads_match_expected_json_and_base64() {
        let trash = PromptRequest::ConfirmTrash {
            window_id: 3,
            path: "/tmp/work/draft.txt".into(),
            display_name: "draft.txt".into(),
            is_dir: false,
            use_trash: true,
        };
        assert_eq!(
            trash.payload_b64(),
            "eyJ0aXRsZSI6Ik1vdmUgdG8gdHJhc2g/IiwiYm9keSI6ImRyYWZ0LnR4dCIsIm9rTGFiZWwiOiJUcmFzaCIsImNhbmNlbExhYmVsIjoiQ2FuY2VsIn0="
        );
        let router = "/tmp/t/.local/bin/tinshell-route";
        assert_eq!(
            trash.argv(router),
            vec![
                router.to_string(),
                "promptd".to_string(),
                "confirm".to_string(),
                trash.payload_b64(),
            ]
        );
        assert_eq!(trash.window_id(), 3);
        let delete = PromptRequest::ConfirmTrash {
            window_id: 1,
            path: "/tmp/work/folder".into(),
            display_name: "folder".into(),
            is_dir: true,
            use_trash: false,
        };
        assert_eq!(
            delete.payload_b64(),
            "eyJ0aXRsZSI6IkRlbGV0ZSBwZXJtYW5lbnRseT8iLCJib2R5IjoiZm9sZGVyLyIsIm9rTGFiZWwiOiJEZWxldGUiLCJjYW5jZWxMYWJlbCI6IkNhbmNlbCJ9"
        );
        let folder = PromptRequest::NewFolder {
            window_id: 2,
            dir: "/tmp/work".into(),
        };
        assert_eq!(
            folder.payload_b64(),
            "eyJtb2RlIjoidGV4dCIsInRpdGxlIjoibmV3IGZvbGRlciIsImJvZHkiOiJDcmVhdGUgYSBmb2xkZXIgaW4gL3RtcC93b3JrIiwicGxhY2Vob2xkZXIiOiJ1bnRpdGxlZCBmb2xkZXIifQ=="
        );
        assert_eq!(folder.argv("/r")[2], "input");
        assert_eq!(
            folder.failure_message(),
            "cannot create folder: prompt failed"
        );
        assert_eq!(
            trash.failure_message(),
            "cannot trash: confirm prompt failed"
        );
        assert_eq!(
            delete.failure_message(),
            "cannot delete: confirm prompt failed"
        );
        assert!(confirm_accepted("ok\n"));
        assert!(!confirm_accepted("cancel"));
        assert_eq!(prompt_input("my folder\n"), Some("my folder".to_string()));
        assert_eq!(prompt_input("error: no window"), None);
        assert_eq!(prompt_input("  "), None);
        assert_eq!(encode_base64(b"ok"), "b2s=");
        assert_eq!(router_path("/tmp/t"), "/tmp/t/.local/bin/tinshell-route");
    }

    #[test]
    fn media_launch_spawns_router_detached_and_falls_back_on_spawn_failure() {
        let mut runner = RecordingRunner::default();
        let result = launch_row_action(
            &RowAction::Media("/tmp/a.png".into()),
            "/router",
            &mut runner,
        );
        assert_eq!(result, Ok(()));
        assert!(
            runner.runs.is_empty(),
            "blocking router run froze host loop"
        );
        assert_eq!(
            runner.spawns[0],
            vec![
                "/router".to_string(),
                "media".to_string(),
                "open".to_string(),
                "/tmp/a.png".to_string()
            ]
        );
        assert_eq!(runner.spawns.len(), 1);

        let mut fallback = RecordingRunner::default();
        fallback
            .spawn_results
            .push_back(Err("router missing".into()));
        let result = launch_media_then_default("/tmp/a.png", "/router", &mut fallback);
        assert_eq!(result, Ok(()));
        assert!(fallback.runs.is_empty());
        assert_eq!(
            fallback.spawns,
            vec![
                vec![
                    "/router".to_string(),
                    "media".to_string(),
                    "open".to_string(),
                    "/tmp/a.png".to_string()
                ],
                vec!["xdg-open".to_string(), "/tmp/a.png".to_string()]
            ]
        );

        let mut failed = RecordingRunner::default();
        failed
            .spawn_results
            .push_back(Err("no default application".into()));
        assert_eq!(
            launch_default("/tmp/none.zzz", &mut failed),
            Err("no default application".to_string())
        );
    }
}
