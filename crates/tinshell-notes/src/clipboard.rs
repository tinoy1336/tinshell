//! Production-only bounded clipboard adapters for notes.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tinshell_paths::Deployment;
use tinshell_ui::TextClipboard;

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
#[derive(Debug, Clone)]
pub(crate) struct SystemClipboard {
    deployment: Deployment,
    wl_paste: PathBuf,
    wl_copy: PathBuf,
}

impl SystemClipboard {
    pub(crate) fn new(deployment: Deployment) -> Self {
        Self {
            deployment,
            wl_paste: PathBuf::from("wl-paste"),
            wl_copy: PathBuf::from("wl-copy"),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_programs(
        deployment: Deployment,
        wl_paste: impl Into<PathBuf>,
        wl_copy: impl Into<PathBuf>,
    ) -> Self {
        Self {
            deployment,
            wl_paste: wl_paste.into(),
            wl_copy: wl_copy.into(),
        }
    }

    fn live_allowed(&self) -> bool {
        self.deployment == Deployment::Production
    }

    fn list_types(&self) -> Vec<String> {
        if !self.live_allowed() {
            return Vec::new();
        }
        let Ok(output) = run_bounded(&self.wl_paste, &["--list-types"], PROBE_TIMEOUT) else {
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

    fn read_text_selection(&self, mime: &str) -> Option<String> {
        let Ok(output) = run_bounded(
            &self.wl_paste,
            &["--type", mime, "--no-newline"],
            PROBE_TIMEOUT,
        ) else {
            return None;
        };
        if output.status != Some(0) || output.stdout.is_empty() {
            return None;
        }
        let text = String::from_utf8(output.stdout).ok()?;
        if text.contains('\0') {
            return None;
        }
        Some(text)
    }

    fn write_selection(&self, mime: &str, bytes: &[u8]) -> bool {
        let mut command = Command::new(&self.wl_copy);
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

/// Offered image kinds in paste precedence order. Returns none when plain text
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

/// First offered plain-text MIME type, matching the exact offering so
/// `wl-paste --type` succeeds for charset-qualified text.
fn offered_text_type(types: &[String]) -> Option<&str> {
    types
        .iter()
        .find(|kind| kind.starts_with("text/plain"))
        .map(String::as_str)
}

impl TextClipboard for SystemClipboard {
    fn read_text(&mut self) -> Option<String> {
        if !self.live_allowed() {
            return None;
        }
        let types = self.list_types();
        let mime = offered_text_type(&types)?;
        self.read_text_selection(mime)
    }

    fn write_text(&mut self, text: &str) {
        if !self.live_allowed() {
            return;
        }
        let mut child = match Command::new(&self.wl_copy)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => return,
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

impl ImageClipboard for SystemClipboard {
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
            let Ok(output) = run_bounded(&self.wl_paste, &["--type", mime], PROBE_TIMEOUT) else {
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
pub(crate) mod test_support {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    pub(crate) struct FakeClipboardPrograms {
        pub paste: PathBuf,
        pub copy: PathBuf,
        pub marker: PathBuf,
    }

    fn quote(path: &Path) -> String {
        format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
    }

    fn write_executable(path: &Path, contents: &str) {
        fs::write(path, contents).unwrap();
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    /// Write fake `wl-paste` and `wl-copy` scripts that answer from generated
    /// fixture files and record every invocation in a marker file.
    pub(crate) fn install(
        dir: &Path,
        list_types: &str,
        payloads: &[(&str, &[u8])],
    ) -> FakeClipboardPrograms {
        fs::create_dir_all(dir).unwrap();
        let types_path = dir.join("types.txt");
        let mut types_text = list_types.to_string();
        if !types_text.ends_with('\n') {
            types_text.push('\n');
        }
        fs::write(&types_path, types_text).unwrap();
        let mut branches = String::new();
        for (index, (mime, payload)) in payloads.iter().enumerate() {
            let payload_path = dir.join(format!("payload-{index}.bin"));
            fs::write(&payload_path, payload).unwrap();
            branches.push_str(&format!(
                "      {}) cat {} ;;\n",
                quote(Path::new(mime)),
                quote(&payload_path)
            ));
        }
        let marker = dir.join("calls.log");
        let paste = dir.join("wl-paste");
        let copy = dir.join("wl-copy");
        let paste_script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {marker}\ncase \"$1\" in\n  --list-types) cat {types} ;;\n  --type)\n    case \"$2\" in\n{branches}      *) exit 1 ;;\n    esac ;;\n  *) exit 1 ;;\nesac\n",
            marker = quote(&marker),
            types = quote(&types_path),
            branches = branches
        );
        write_executable(&paste, &paste_script);
        let copy_script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {marker}\ncat >/dev/null\nexit 0\n",
            marker = quote(&marker)
        );
        write_executable(&copy, &copy_script);
        FakeClipboardPrograms {
            paste,
            copy,
            marker,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::install;
    use super::*;

    const TINY_PNG_HEADER: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x04,
    ];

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
        let types = |items: &[&str]| {
            let items = items
                .iter()
                .map(|item| (*item).to_string())
                .collect::<Vec<_>>();
            offered_text_type(&items).map(ToString::to_string)
        };
        assert_eq!(
            types(&["image/png", "text/plain;charset=utf-8"]).as_deref(),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(types(&["image/png"]), None);
    }

    #[test]
    fn production_adapter_reads_text_first_and_refuses_invalid_utf8() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-clipboard-text-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let programs = install(
            &dir.join("text"),
            "text/plain;charset=utf-8\nimage/png",
            &[
                ("text/plain;charset=utf-8", b"hello text"),
                ("image/png", TINY_PNG_HEADER),
            ],
        );
        let mut adapter =
            SystemClipboard::with_programs(Deployment::Production, &programs.paste, &programs.copy);
        assert_eq!(adapter.read_text().as_deref(), Some("hello text"));
        assert!(adapter.read_image().is_none());
        let calls = std::fs::read_to_string(&programs.marker).unwrap();
        assert!(calls.contains("--list-types"), "calls: {calls}");
        assert!(
            calls.contains("--type text/plain;charset=utf-8 --no-newline"),
            "calls: {calls}"
        );
        assert!(!calls.contains("--type image/png"), "calls: {calls}");

        let invalid = install(
            &dir.join("invalid"),
            "text/plain",
            &[("text/plain", TINY_PNG_HEADER)],
        );
        let mut adapter =
            SystemClipboard::with_programs(Deployment::Production, &invalid.paste, &invalid.copy);
        assert!(adapter.read_text().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn production_adapter_reads_png_when_only_image_offered() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-clipboard-image-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let programs = install(&dir, "image/png", &[("image/png", TINY_PNG_HEADER)]);
        let mut adapter =
            SystemClipboard::with_programs(Deployment::Production, &programs.paste, &programs.copy);
        assert!(adapter.read_text().is_none());
        assert!(adapter.has_image());
        let image = adapter.read_image().expect("png image");
        assert_eq!(image.format, ImageFormat::Png);
        assert_eq!(image.bytes, TINY_PNG_HEADER);
        let calls = std::fs::read_to_string(&programs.marker).unwrap();
        assert!(calls.contains("--type image/png"), "calls: {calls}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn development_adapter_refuses_without_spawning() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-clipboard-dev-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let programs = install(&dir, "image/png", &[("image/png", TINY_PNG_HEADER)]);
        let mut adapter = SystemClipboard::with_programs(
            Deployment::Development,
            &programs.paste,
            &programs.copy,
        );
        assert!(adapter.read_text().is_none());
        assert!(!adapter.has_image());
        assert!(adapter.read_image().is_none());
        let image = ClipboardImage {
            bytes: vec![1, 2, 3],
            format: ImageFormat::Png,
        };
        assert!(!adapter.write_image(&image));
        adapter.write_text("ignored");
        assert!(!programs.marker.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
