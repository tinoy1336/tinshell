//! Cross-app file clipboard offers, URI list payloads and bounded `wl-copy` /
//! `wl-paste` transport.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use tinshell_paths::Deployment;

/// Freedesktop file-list clipboard MIME.
pub const URI_LIST_MIME: &str = "text/uri-list";
/// UTF-8 plain-text MIME offered by drag sources that carry text.
pub const TEXT_PLAIN_UTF8_MIME: &str = "text/plain;charset=utf-8";
/// GNOME's copy/cut file-list MIME (`copy`/`cut` header then URIs).
pub const GNOME_COPIED_FILES_MIME: &str = "x-special/gnome-copied-files";
/// KDE marks cut file selections with this flag alongside `text/uri-list`.
pub const KDE_CUT_SELECTION_MIME: &str = "application/x-kde-cutselection";
/// Upper bound for one clipboard file-list payload read.
pub const MAX_FILE_LIST_BYTES: usize = 4 * 1024 * 1024;

/// Encode one absolute filesystem path as a `file://` URI.
pub fn file_uri(path: &str) -> String {
    let mut out = String::from("file://");
    for &byte in path.as_bytes() {
        if byte == b'/' || byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// RFC 2483 `text/uri-list` payload with CRLF line endings.
pub fn uri_list_payload(paths: &[String]) -> String {
    let mut out = String::new();
    for path in paths {
        out.push_str(&file_uri(path));
        out.push_str("\r\n");
    }
    out
}

/// GNOME copied-files payload with its `copy`/`cut` header line.
pub fn gnome_copied_files_payload(paths: &[String], cut: bool) -> String {
    let header = if cut { "cut" } else { "copy" };
    let uris: Vec<String> = paths.iter().map(|path| file_uri(path)).collect();
    if uris.is_empty() {
        header.to_string()
    } else {
        format!("{header}\n{}", uris.join("\n"))
    }
}

/// Parse a `text/uri-list` or GNOME copied-files payload into local paths.
/// Non-file URIs, comments, blank lines and the GNOME header are ignored.
pub fn parse_file_list(payload: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for raw in payload.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || matches!(line, "copy" | "cut") {
            continue;
        }
        if let Some(path) = parse_file_uri(line) {
            paths.push(path);
        }
    }
    paths
}

fn parse_file_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let encoded = if let Some(path) = rest.strip_prefix("localhost/") {
        format!("/{path}")
    } else if rest.starts_with('/') {
        rest.to_string()
    } else {
        return None;
    };
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    let path = String::from_utf8_lossy(&out).into_owned();
    path.starts_with('/').then_some(path)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Bounded process access for the file clipboard. Tests inject a stub.
pub trait ClipboardTransport {
    fn run_paste(&mut self, args: &[&str], max_bytes: usize) -> Result<Vec<u8>, String>;
    fn run_copy(&mut self, mime: &str, bytes: &[u8]) -> Result<(), String>;
}

/// Live `wl-paste` / `wl-copy` transport. Development deployments refuse both.
#[derive(Debug, Clone, Copy)]
pub struct SystemClipboardTransport {
    deployment: Deployment,
}

impl SystemClipboardTransport {
    pub fn new(deployment: Deployment) -> Self {
        Self { deployment }
    }

    fn live_allowed(&self) -> bool {
        self.deployment == Deployment::Production
    }
}

impl ClipboardTransport for SystemClipboardTransport {
    fn run_paste(&mut self, args: &[&str], max_bytes: usize) -> Result<Vec<u8>, String> {
        if !self.live_allowed() {
            return Err("development-isolation".to_string());
        }
        let mut child = Command::new("timeout")
            .arg("1")
            .arg("wl-paste")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        let mut stdout = child.stdout.take().ok_or("wl-paste has no stdout")?;
        let mut bytes = Vec::new();
        let read = (&mut stdout)
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut bytes);
        if read.is_err() || bytes.len() > max_bytes {
            let _ = child.kill();
            let _ = child.wait();
            return Err("clipboard read failed or exceeded bound".to_string());
        }
        let status = child.wait().map_err(|error| error.to_string())?;
        if !status.success() {
            return Err("wl-paste failed".to_string());
        }
        Ok(bytes)
    }

    fn run_copy(&mut self, mime: &str, bytes: &[u8]) -> Result<(), String> {
        if !self.live_allowed() {
            return Err("development-isolation".to_string());
        }
        let mut child = Command::new("wl-copy")
            .arg("--type")
            .arg(mime)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        let write_failed = match child.stdin.take() {
            Some(mut stdin) => stdin.write_all(bytes).is_err(),
            None => true,
        };
        if write_failed {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|error| error.to_string())?;
        if write_failed || !status.success() {
            return Err("wl-copy failed".to_string());
        }
        Ok(())
    }
}

/// Publish file paths as a `text/uri-list` selection.
pub fn publish_files_with(
    transport: &mut dyn ClipboardTransport,
    paths: &[String],
) -> Result<(), String> {
    if paths.is_empty() {
        return Err("nothing to copy".to_string());
    }
    let payload = uri_list_payload(paths);
    transport.run_copy(URI_LIST_MIME, payload.as_bytes())
}

/// Read copied files from the current selection. `Ok(None)` means the
/// selection exists but offers no file list; `Err` means the clipboard could
/// not be queried.
pub fn read_files_with(
    transport: &mut dyn ClipboardTransport,
) -> Result<Option<Vec<String>>, String> {
    let types_bytes = transport.run_paste(&["--list-types"], 64 * 1024)?;
    let types = String::from_utf8_lossy(&types_bytes);
    let offered: Vec<&str> = types
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let mut mimes = Vec::new();
    if offered.contains(&URI_LIST_MIME) || offered.contains(&KDE_CUT_SELECTION_MIME) {
        mimes.push(URI_LIST_MIME);
    }
    if offered.contains(&GNOME_COPIED_FILES_MIME) {
        mimes.push(GNOME_COPIED_FILES_MIME);
    }
    if mimes.is_empty() {
        return Ok(None);
    }
    for mime in mimes {
        let Ok(bytes) = transport.run_paste(&["--type", mime], MAX_FILE_LIST_BYTES) else {
            continue;
        };
        let paths = parse_file_list(&String::from_utf8_lossy(&bytes));
        if !paths.is_empty() {
            return Ok(Some(paths));
        }
    }
    Ok(None)
}

/// File clipboard operations used by file browsers.
pub trait FileClipboard {
    fn publish_files(&mut self, paths: &[String]) -> Result<(), String>;
    fn read_files(&mut self) -> Result<Option<Vec<String>>, String>;
}

/// Live file clipboard built on the bounded Wayland clipboard transport.
#[derive(Debug, Clone, Copy)]
pub struct SystemFileClipboard {
    transport: SystemClipboardTransport,
}

impl SystemFileClipboard {
    pub fn new(deployment: Deployment) -> Self {
        Self {
            transport: SystemClipboardTransport::new(deployment),
        }
    }
}

impl FileClipboard for SystemFileClipboard {
    fn publish_files(&mut self, paths: &[String]) -> Result<(), String> {
        publish_files_with(&mut self.transport, paths)
    }

    fn read_files(&mut self) -> Result<Option<Vec<String>>, String> {
        read_files_with(&mut self.transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubTransport {
        types: Result<String, String>,
        payloads: Vec<(String, String)>,
        copied: Vec<(String, Vec<u8>)>,
    }

    impl ClipboardTransport for StubTransport {
        fn run_paste(&mut self, args: &[&str], _max_bytes: usize) -> Result<Vec<u8>, String> {
            if args == ["--list-types"] {
                return self.types.clone().map(String::into_bytes);
            }
            let mime = args.get(1).copied().unwrap_or("");
            self.payloads
                .iter()
                .find(|(kind, _)| kind == mime)
                .map(|(_, payload)| payload.as_bytes().to_vec())
                .ok_or_else(|| "missing mime".to_string())
        }

        fn run_copy(&mut self, mime: &str, bytes: &[u8]) -> Result<(), String> {
            self.copied.push((mime.to_string(), bytes.to_vec()));
            Ok(())
        }
    }

    fn stub(types: &str, payloads: &[(&str, &str)]) -> StubTransport {
        StubTransport {
            types: Ok(types.to_string()),
            payloads: payloads
                .iter()
                .map(|(mime, payload)| ((*mime).to_string(), (*payload).to_string()))
                .collect(),
            copied: Vec::new(),
        }
    }

    #[test]
    fn file_uri_list_and_gnome_payloads_encode_and_round_trip() {
        let paths = vec!["/tmp/a b/c#d.txt".to_string(), "/tmp/café".to_string()];
        assert_eq!(file_uri("/tmp/a b"), "file:///tmp/a%20b");
        let uri_list = uri_list_payload(&paths);
        assert_eq!(
            uri_list,
            "file:///tmp/a%20b/c%23d.txt\r\nfile:///tmp/caf%C3%A9\r\n"
        );
        assert_eq!(parse_file_list(&uri_list), paths);
        let gnome = gnome_copied_files_payload(&paths, false);
        assert_eq!(
            gnome,
            "copy\nfile:///tmp/a%20b/c%23d.txt\nfile:///tmp/caf%C3%A9"
        );
        assert_eq!(parse_file_list(&gnome), paths);
        assert_eq!(
            parse_file_list("# comment\r\nfile://localhost/tmp/x\r\nhttps://example.com/a"),
            vec!["/tmp/x".to_string()]
        );
    }

    #[test]
    fn publish_files_offers_text_uri_list_and_refuses_empty_selection() {
        let mut transport = stub("", &[]);
        let paths = vec!["/tmp/one two".to_string(), "/tmp/three".to_string()];
        publish_files_with(&mut transport, &paths).unwrap();
        assert_eq!(
            transport.copied,
            vec![(
                URI_LIST_MIME.to_string(),
                b"file:///tmp/one%20two\r\nfile:///tmp/three\r\n".to_vec()
            )]
        );
        assert_eq!(
            publish_files_with(&mut transport, &[]),
            Err("nothing to copy".to_string())
        );
    }

    #[test]
    fn read_files_reads_uri_list_and_gnome_and_handles_non_file_and_unavailable() {
        let mut external = stub(
            "text/plain\ntext/uri-list\nx-special/gnome-copied-files",
            &[
                (URI_LIST_MIME, "file:///tmp/a%20b\r\nfile:///tmp/c\r\n"),
                (GNOME_COPIED_FILES_MIME, "copy\nfile:///tmp/gnome\r\n"),
            ],
        );
        assert_eq!(
            read_files_with(&mut external),
            Ok(Some(vec!["/tmp/a b".to_string(), "/tmp/c".to_string()]))
        );
        let mut gnome = stub(
            GNOME_COPIED_FILES_MIME,
            &[(GNOME_COPIED_FILES_MIME, "cut\nfile:///tmp/gnome")],
        );
        assert_eq!(
            read_files_with(&mut gnome),
            Ok(Some(vec!["/tmp/gnome".to_string()]))
        );
        let mut kde = stub(KDE_CUT_SELECTION_MIME, &[]);
        assert_eq!(read_files_with(&mut kde), Ok(None));
        let mut text = stub("text/plain", &[]);
        assert_eq!(read_files_with(&mut text), Ok(None));
        let mut unavailable = StubTransport {
            types: Err("no clipboard".to_string()),
            payloads: Vec::new(),
            copied: Vec::new(),
        };
        assert_eq!(
            read_files_with(&mut unavailable),
            Err("no clipboard".to_string())
        );
    }

    #[test]
    fn development_system_clipboard_refuses_without_spawning() {
        let mut clipboard = SystemFileClipboard::new(Deployment::Development);
        assert_eq!(
            clipboard.publish_files(&["/tmp/a".to_string()]),
            Err("development-isolation".to_string())
        );
        assert_eq!(
            clipboard.read_files(),
            Err("development-isolation".to_string())
        );
    }

    fn fake_tool(path: &std::path::Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).unwrap();
    }

    #[test]
    fn production_transport_uses_fake_wl_copy_and_paste_scripts() {
        if std::env::var("TINSHELL_APP_CLIPBOARD_CHILD").as_deref() == Ok("1") {
            let copy_path = std::path::PathBuf::from(std::env::var("TINSHELL_FAKE_COPY").unwrap());
            let paste_path =
                std::path::PathBuf::from(std::env::var("TINSHELL_FAKE_PASTE").unwrap());
            let marker = std::path::PathBuf::from(std::env::var("TINSHELL_FAKE_MARKER").unwrap());
            std::fs::write(&paste_path, "file:///tmp/a%20b\r\nfile:///tmp/c\r\n").unwrap();
            let mut clipboard = SystemFileClipboard::new(Deployment::Production);
            clipboard
                .publish_files(&["/tmp/one two".to_string(), "/tmp/three".to_string()])
                .unwrap();
            assert_eq!(
                std::fs::read_to_string(&copy_path).unwrap(),
                "file:///tmp/one%20two\r\nfile:///tmp/three\r\n"
            );
            assert_eq!(
                clipboard.read_files(),
                Ok(Some(vec!["/tmp/a b".to_string(), "/tmp/c".to_string()]))
            );
            let calls = std::fs::read_to_string(&marker).unwrap();
            assert!(calls.contains("wl-copy --type text/uri-list"), "{calls}");
            assert!(calls.contains("wl-paste --list-types"), "{calls}");
            assert!(calls.contains("wl-paste --type text/uri-list"), "{calls}");
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("tinshell-app-clipboard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        fake_tool(
            &bin.join("wl-copy"),
            "#!/bin/sh\nprintf 'wl-copy %s\\n' \"$*\" >> \"$TINSHELL_FAKE_MARKER\"\ncat > \"$TINSHELL_FAKE_COPY\"\n",
        );
        fake_tool(
            &bin.join("wl-paste"),
            "#!/bin/sh\nprintf 'wl-paste %s\\n' \"$*\" >> \"$TINSHELL_FAKE_MARKER\"\ncase \"$1\" in\n  --list-types) printf 'text/plain\\ntext/uri-list\\n' ;;\n  --type) [ \"$2\" = \"text/uri-list\" ] && cat \"$TINSHELL_FAKE_PASTE\" || exit 1 ;;\n  *) exit 1 ;;\nesac\n",
        );
        fake_tool(&bin.join("timeout"), "#!/bin/sh\nshift\nexec \"$@\"\n");
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let output = std::process::Command::new("timeout")
            .arg("20")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "clipboard::tests::production_transport_uses_fake_wl_copy_and_paste_scripts",
                "--nocapture",
            ])
            .env("TINSHELL_APP_CLIPBOARD_CHILD", "1")
            .env("TINSHELL_FAKE_COPY", dir.join("copy.out"))
            .env("TINSHELL_FAKE_PASTE", dir.join("paste.in"))
            .env("TINSHELL_FAKE_MARKER", dir.join("calls.log"))
            .env("PATH", path)
            .env_remove("TINSHELL_DEV")
            .env_remove("TINSHELL_HOST_INSTANCE")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            output.status.success(),
            "child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
