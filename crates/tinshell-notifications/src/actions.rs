//! Detached execution for notification action ids.

use std::path::Path;
use std::sync::Arc;

use crate::notifd::{NotificationEntry, NotificationStore};

/// Spawns detached screenshot action commands.
pub(crate) trait ActionSpawner: Send + Sync {
    fn spawn_detached(&self, argv: &[String]) -> Result<(), String>;
}

/// Production spawner using the shared detached spawn helper.
#[derive(Debug, Default)]
pub(crate) struct ShellActionSpawner;

impl ActionSpawner for ShellActionSpawner {
    fn spawn_detached(&self, argv: &[String]) -> Result<(), String> {
        let argv = argv.to_vec();
        std::thread::spawn(move || {
            if let Err(error) = tinshell_app::spawn_detached(&argv) {
                eprintln!("tinshell-notifications: screenshot action failed: {error}");
            }
        });
        Ok(())
    }
}

pub(crate) const SCREENSHOT_ACTIONS: [&str; 2] = ["annotate", "preview"];

fn router_command(home: &Path) -> String {
    let installed = home.join(".local/bin/tinshell-route");
    if installed.is_file() {
        installed.to_string_lossy().into_owned()
    } else {
        "tinshell-route".to_string()
    }
}

/// Router argv for one screenshot notification action and captured image.
pub(crate) fn screenshot_action_argv(
    action: &str,
    body: &str,
    router: &str,
) -> Option<Vec<String>> {
    let path = body.trim();
    if path.is_empty() {
        return None;
    }
    match action {
        "annotate" => Some(vec![
            router.to_string(),
            "annotate".to_string(),
            "open".to_string(),
            path.to_string(),
        ]),
        "preview" => Some(vec![
            router.to_string(),
            "media".to_string(),
            "new".to_string(),
            path.to_string(),
        ]),
        _ => None,
    }
}

/// Register detached route handlers for screenshot notification actions.
pub(crate) fn install_screenshot_action_handlers(
    store: &mut NotificationStore,
    home: &Path,
    spawner: Arc<dyn ActionSpawner>,
) {
    let router = router_command(home);
    for action in SCREENSHOT_ACTIONS {
        let router = router.clone();
        let spawner = Arc::clone(&spawner);
        store.register_action_handler(
            action,
            Box::new(move |entry: &NotificationEntry| {
                let Some(argv) = screenshot_action_argv(action, &entry.body, &router) else {
                    eprintln!("tinshell-notifications: {action} action has no image path");
                    return;
                };
                if let Err(error) = spawner.spawn_detached(&argv) {
                    eprintln!("tinshell-notifications: {action} action failed: {error}");
                }
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_action_commands_keep_exact_action_and_path() {
        let path = "/tmp/capture.png";
        assert_eq!(
            screenshot_action_argv("annotate", path, "/usr/bin/tinshell-route"),
            Some(vec![
                "/usr/bin/tinshell-route".to_string(),
                "annotate".to_string(),
                "open".to_string(),
                path.to_string(),
            ])
        );
        assert_eq!(
            screenshot_action_argv("preview", path, "/usr/bin/tinshell-route"),
            Some(vec![
                "/usr/bin/tinshell-route".to_string(),
                "media".to_string(),
                "new".to_string(),
                path.to_string(),
            ])
        );
        assert_eq!(screenshot_action_argv("annotate", "  ", "r"), None);
        assert_eq!(screenshot_action_argv("other", path, "r"), None);
    }

    #[test]
    fn installed_router_path_is_preferred() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-actions-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".local/bin")).unwrap();
        let router = dir.join(".local/bin/tinshell-route");
        std::fs::write(&router, "#!/bin/sh\n").unwrap();
        assert_eq!(router_command(&dir), router.to_string_lossy().into_owned());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
