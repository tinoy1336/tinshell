//! Clipboard and notification side effects, injectable for tests.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// External effects a save or copy performs.
pub trait SideEffects {
    fn notify_saved(&self, path: &Path);
    fn copy_image_file(&self, path: &Path);
    /// Copy an image with its MIME type; defaults to the PNG path for mocks.
    fn copy_image_file_mime(&self, path: &Path, _mime: &str) {
        self.copy_image_file(path);
    }
    fn copy_text(&self, text: &str);
    /// True for stubs that never launch external processes.
    fn is_noop(&self) -> bool {
        false
    }
}

/// Effects used by tests and development deployments; never spawns external
/// tools or touches live notification or clipboard services.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct NoopEffects;

impl SideEffects for NoopEffects {
    fn notify_saved(&self, _path: &Path) {}

    fn copy_image_file(&self, _path: &Path) {}

    fn copy_text(&self, _text: &str) {}

    fn is_noop(&self) -> bool {
        true
    }
}

/// System tools backing the default effects.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemEffects;

impl SideEffects for SystemEffects {
    fn notify_saved(&self, path: &Path) {
        let mut command = Command::new("notify-send");
        command
            .arg("-a")
            .arg("annotate")
            .arg("-i")
            .arg("image-x-generic")
            .arg("annotation saved")
            .arg(path);
        spawn_and_reap(command);
    }

    fn copy_image_file(&self, path: &Path) {
        self.copy_image_file_mime(path, "image/png");
    }

    fn copy_image_file_mime(&self, path: &Path, mime: &str) {
        let mime = if mime == "image/gif" {
            "image/gif"
        } else {
            "image/png"
        };
        let command_line = format!("wl-copy -t {mime} < {}", shell_quote(path));
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(command_line);
        spawn_and_reap(command);
    }

    fn copy_text(&self, text: &str) {
        let mut command = Command::new("wl-copy");
        command.stdin(Stdio::piped());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let Ok(mut child) = command.spawn() else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

fn spawn_and_reap(mut command: Command) {
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return;
    };
    let _ = std::thread::spawn(move || {
        let _ = child.wait();
    });
}

fn shell_quote(path: &Path) -> String {
    let text = path.to_string_lossy();
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_escapes_single_quotes() {
        assert_eq!(
            shell_quote(Path::new("/tmp/a b'c.png")),
            "'/tmp/a b'\\''c.png'"
        );
    }
}
