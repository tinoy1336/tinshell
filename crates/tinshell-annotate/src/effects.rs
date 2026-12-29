//! Clipboard and notification side effects, injectable for tests.

use std::fs::File;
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
        spawn_image_copy("wl-copy", path, mime);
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

fn normalized_image_mime(mime: &str) -> &'static str {
    if mime == "image/gif" {
        "image/gif"
    } else {
        "image/png"
    }
}

fn spawn_image_copy(program: &str, path: &Path, mime: &str) {
    let Ok(file) = File::open(path) else {
        return;
    };
    let mut command = Command::new(program);
    command
        .arg("-t")
        .arg(normalized_image_mime(mime))
        .stdin(Stdio::from(file));
    spawn_and_reap(command);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    #[test]
    fn image_mime_only_preserves_gif_and_defaults_to_png() {
        assert_eq!(normalized_image_mime("image/gif"), "image/gif");
        assert_eq!(normalized_image_mime("image/png"), "image/png");
        assert_eq!(normalized_image_mime("text/plain"), "image/png");
    }

    #[test]
    fn image_copy_spawns_program_with_mime_and_file_stdin() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-annotate-effects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("frame.gif");
        let bytes = b"GIF89a-annotate";
        std::fs::write(&image, bytes).unwrap();
        let args_path = dir.join("args");
        let stdin_path = dir.join("stdin");
        let fake = dir.join("fake-wl-copy");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\ncat > '{}'\n",
                args_path.display(),
                stdin_path.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        spawn_image_copy(fake.to_str().unwrap(), &image, "image/gif");
        let deadline = Instant::now() + Duration::from_secs(2);
        while std::fs::read(&stdin_path).ok().as_deref() != Some(bytes) && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            std::fs::read_to_string(&args_path).unwrap(),
            "-t\nimage/gif\n"
        );
        assert_eq!(std::fs::read(&stdin_path).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
