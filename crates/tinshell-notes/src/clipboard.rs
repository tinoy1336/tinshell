//! Production-only bounded clipboard image adapter for notes.

use std::io::Write;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tinshell_paths::Deployment;

use crate::images::{self, ClipboardImage, ImageFormat, MAX_PASTE_BYTES};
use crate::session::run_bounded;

const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Image side of the notes clipboard boundary.
pub(crate) trait ImageClipboard {
    fn has_image(&mut self) -> bool;
    fn read_image(&mut self) -> Option<ClipboardImage>;
    fn write_image(&mut self, image: &ClipboardImage) -> bool;
}

/// Live adapter backed by bounded `wl-paste` and `wl-copy`. Refuses reads and
/// writes outside production deployments.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SystemImageClipboard {
    deployment: Deployment,
}

impl SystemImageClipboard {
    pub(crate) fn new(deployment: Deployment) -> Self {
        Self { deployment }
    }

    fn live_allowed(&self) -> bool {
        self.deployment == Deployment::Production
    }

    fn list_types(&self) -> Vec<String> {
        let Ok(output) = run_bounded("wl-paste", &["--list-types"], PROBE_TIMEOUT) else {
            return Vec::new();
        };
        if output.status != Some(0) {
            return Vec::new();
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToString::to_string)
            .collect()
    }

    fn write_selection(&self, mime: &str, bytes: &[u8]) -> bool {
        let mut command = Command::new("wl-copy");
        command
            .args(["--type", mime])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let Ok(mut child) = command.spawn() else {
            return false;
        };
        let payload = bytes.to_vec();
        let writer = child.stdin.take().map(|mut stdin| {
            thread::spawn(move || {
                let _ = stdin.write_all(&payload);
            })
        });
        let deadline = Instant::now() + WRITE_TIMEOUT;
        let mut ok = false;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    ok = status.success();
                    break;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        ok
    }
}

/// Offered image kinds in paste precedence order. Returns None when plain text
/// is offered (text wins) or no supported image type is available.
fn offered_image_kinds(types: &[String]) -> Vec<ImageFormat> {
    let has = |mime: &str| types.iter().any(|kind| kind == mime);
    let has_prefix = |prefix: &str| types.iter().any(|kind| kind.starts_with(prefix));
    if has_prefix("text/plain") {
        return Vec::new();
    }
    let mut kinds = Vec::new();
    if has("image/gif") {
        kinds.push(ImageFormat::Gif);
    }
    if has("image/png") || has_prefix("image/") {
        kinds.push(ImageFormat::Png);
    }
    kinds
}

impl ImageClipboard for SystemImageClipboard {
    fn has_image(&mut self) -> bool {
        if !self.live_allowed() {
            return false;
        }
        !offered_image_kinds(&self.list_types()).is_empty()
    }

    fn read_image(&mut self) -> Option<ClipboardImage> {
        if !self.live_allowed() {
            return None;
        }
        let types = self.list_types();
        for kind in offered_image_kinds(&types) {
            let mime = kind.mime();
            let Ok(output) = run_bounded("wl-paste", &["--type", mime], PROBE_TIMEOUT) else {
                continue;
            };
            if output.status != Some(0)
                || output.stdout.is_empty()
                || output.stdout.len() > MAX_PASTE_BYTES
            {
                continue;
            }
            let Ok(format) = images::validate_clipboard_image(&output.stdout) else {
                continue;
            };
            return Some(ClipboardImage {
                bytes: output.stdout,
                format,
            });
        }
        None
    }

    fn write_image(&mut self, image: &ClipboardImage) -> bool {
        if !self.live_allowed() {
            return false;
        }
        if image.bytes.len() > MAX_PASTE_BYTES {
            return false;
        }
        self.write_selection(image.format.mime(), &image.bytes)
    }
}

/// Test fake for clipboard image reads and writes.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct FakeImageClipboard {
    pub available: Option<ClipboardImage>,
    pub writes: Vec<ClipboardImage>,
    pub allow_writes: bool,
}

#[cfg(test)]
impl ImageClipboard for FakeImageClipboard {
    fn has_image(&mut self) -> bool {
        self.available.is_some()
    }

    fn read_image(&mut self) -> Option<ClipboardImage> {
        self.available.clone()
    }

    fn write_image(&mut self, image: &ClipboardImage) -> bool {
        if !self.allow_writes {
            return false;
        }
        self.writes.push(image.clone());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flavour_order_is_text_first_gif_before_png() {
        let kinds = |items: &[&str]| {
            offered_image_kinds(
                &items
                    .iter()
                    .map(|item| (*item).to_string())
                    .collect::<Vec<_>>(),
            )
        };
        assert!(kinds(&["text/plain;charset=utf-8", "image/png"]).is_empty());
        assert_eq!(
            kinds(&["image/gif", "image/png"]),
            vec![ImageFormat::Gif, ImageFormat::Png]
        );
        assert_eq!(kinds(&["image/png"]), vec![ImageFormat::Png]);
        assert!(kinds(&["text/html"]).is_empty());
        assert!(kinds(&[]).is_empty());
    }

    #[test]
    fn development_adapter_refuses_without_spawning() {
        let mut adapter = SystemImageClipboard::new(Deployment::Development);
        assert!(!adapter.has_image());
        assert!(adapter.read_image().is_none());
        let image = ClipboardImage {
            bytes: vec![1, 2, 3],
            format: ImageFormat::Png,
        };
        assert!(!adapter.write_image(&image));
    }
}
