//! Bounded clipboard image paste reads for annotate.

use std::path::Path;

use tinshell_app::clipboard::{
    ClipboardTransport, GNOME_COPIED_FILES_MIME, KDE_CUT_SELECTION_MIME, MAX_FILE_LIST_BYTES,
    SystemClipboardTransport, URI_LIST_MIME, parse_file_list,
};
use tinshell_paths::Deployment;

/// Maximum clipboard image payload accepted for paste.
pub const MAX_PASTE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TYPE_LIST_BYTES: usize = 64 * 1024;

/// One image payload read from the clipboard, still to be decoded by the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedImage {
    pub bytes: Vec<u8>,
    pub name: String,
}

/// Image paste boundary, injectable for tests.
pub trait ImageClipboard {
    /// Return a pasted image payload when the selection offers image data or
    /// a file URI list pointing at a still image; `Ok(None)` means no image.
    fn read_pasted_image(&mut self) -> Result<Option<PastedImage>, String>;
}

fn offered_types(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn image_types(types: &[String]) -> Vec<&str> {
    let has_prefix = |prefix: &str| types.iter().any(|kind| kind.starts_with(prefix));
    let mut out = Vec::new();
    let mut push_unique = |mime: &'static str| {
        if types.iter().any(|kind| kind == mime) && !out.contains(&mime) {
            out.push(mime);
        }
    };
    push_unique("image/png");
    push_unique("image/gif");
    for kind in types {
        if kind.starts_with("image/") && kind != "image/png" && kind != "image/gif" {
            out.push(kind.as_str());
        }
    }
    if out.is_empty() && has_prefix("image/") {
        out.push("image/png");
    }
    out
}

fn file_list_types(types: &[String]) -> Vec<&'static str> {
    let has = |mime: &str| types.iter().any(|kind| kind == mime);
    let mut mimes = Vec::new();
    if has(URI_LIST_MIME) || has(KDE_CUT_SELECTION_MIME) {
        mimes.push(URI_LIST_MIME);
    }
    if has(GNOME_COPIED_FILES_MIME) {
        mimes.push(GNOME_COPIED_FILES_MIME);
    }
    mimes
}

fn image_name_for_mime(mime: &str) -> String {
    match mime {
        "image/png" => "pasted-image.png".to_string(),
        "image/gif" => "pasted-image.gif".to_string(),
        "image/jpeg" => "pasted-image.jpg".to_string(),
        _ => "pasted-image".to_string(),
    }
}

fn read_image_file(path: &Path) -> Option<PastedImage> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_PASTE_BYTES as u64 {
        return None;
    }
    let path_text = path.to_string_lossy();
    if !tinshell_media::is_still_image(&path_text) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "pasted-image".to_string());
    Some(PastedImage { bytes, name })
}

/// Live clipboard backed by the shared bounded `wl-paste` transport. Refuses
/// reads outside production deployments.
pub struct SystemClipboard {
    transport: Box<dyn ClipboardTransport>,
}

impl SystemClipboard {
    pub fn new(deployment: Deployment) -> Self {
        Self {
            transport: Box::new(SystemClipboardTransport::new(deployment)),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_transport(transport: Box<dyn ClipboardTransport>) -> Self {
        Self { transport }
    }

    fn read_file_list_image(&mut self, types: &[String]) -> Result<Option<PastedImage>, String> {
        for mime in file_list_types(types) {
            let Ok(bytes) = self
                .transport
                .run_paste(&["--type", mime], MAX_FILE_LIST_BYTES)
            else {
                continue;
            };
            for path in parse_file_list(&String::from_utf8_lossy(&bytes)) {
                if let Some(image) = read_image_file(Path::new(&path)) {
                    return Ok(Some(image));
                }
            }
        }
        Ok(None)
    }
}

impl ImageClipboard for SystemClipboard {
    fn read_pasted_image(&mut self) -> Result<Option<PastedImage>, String> {
        let types_bytes = self
            .transport
            .run_paste(&["--list-types"], MAX_TYPE_LIST_BYTES)?;
        let types = offered_types(&types_bytes);
        for mime in image_types(&types) {
            let Ok(bytes) = self.transport.run_paste(&["--type", mime], MAX_PASTE_BYTES) else {
                continue;
            };
            if !bytes.is_empty() && bytes.len() <= MAX_PASTE_BYTES {
                return Ok(Some(PastedImage {
                    bytes,
                    name: image_name_for_mime(mime),
                }));
            }
        }
        self.read_file_list_image(&types)
    }
}

#[cfg(test)]
pub(crate) struct FakeImageClipboard {
    pub result: Option<Result<Option<PastedImage>, String>>,
}

#[cfg(test)]
impl ImageClipboard for FakeImageClipboard {
    fn read_pasted_image(&mut self) -> Result<Option<PastedImage>, String> {
        self.result.clone().unwrap_or(Ok(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    #[derive(Default)]
    struct FakeTransport {
        types: Vec<String>,
        payloads: HashMap<String, Vec<u8>>,
        calls: Rc<RefCell<Vec<String>>>,
    }

    impl ClipboardTransport for FakeTransport {
        fn run_paste(&mut self, args: &[&str], max_bytes: usize) -> Result<Vec<u8>, String> {
            self.calls.borrow_mut().push(args.join(" "));
            if args == ["--list-types"] {
                return Ok((self.types.join("\n") + "\n").into_bytes());
            }
            let Some(mime) = args.get(1) else {
                return Err("missing mime".to_string());
            };
            let bytes = self
                .payloads
                .get(*mime)
                .cloned()
                .ok_or_else(|| "no payload".to_string())?;
            if bytes.len() > max_bytes {
                return Err("too large".to_string());
            }
            Ok(bytes)
        }

        fn run_copy(&mut self, _mime: &str, _bytes: &[u8]) -> Result<(), String> {
            Err("unused".to_string())
        }
    }

    fn png_bytes() -> Vec<u8> {
        use tinshell_draw::{Paint, Rect};
        use tinshell_ui::{HeadlessSurface, RenderTarget};
        HeadlessSurface::render_png(RenderTarget::new(8.0, 6.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 8.0, 6.0),
                Paint::from_rgb8(20, 40, 60, 1.0),
            );
        })
        .unwrap()
    }

    #[test]
    fn clipboard_image_data_wins_and_is_returned_with_a_safe_name() {
        let bytes = png_bytes();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let transport = FakeTransport {
            types: vec!["text/plain;charset=utf-8".into(), "image/png".into()],
            payloads: HashMap::from([("image/png".into(), bytes.clone())]),
            calls: Rc::clone(&calls),
        };
        let mut clipboard = SystemClipboard::with_transport(Box::new(transport));
        assert_eq!(
            clipboard.read_pasted_image(),
            Ok(Some(PastedImage {
                bytes,
                name: "pasted-image.png".into(),
            }))
        );
        assert_eq!(calls.borrow()[0], "--list-types");
        assert!(calls.borrow().iter().any(|call| call == "--type image/png"));
    }

    #[test]
    fn file_uri_list_picks_the_first_still_image_path() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-annotate-clipboard-{}-uri",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("note.txt");
        std::fs::write(&text, b"not an image").unwrap();
        let image = dir.join("shot one.png");
        std::fs::write(&image, png_bytes()).unwrap();
        let uri = |path: &Path| tinshell_app::clipboard::file_uri(&path.to_string_lossy());
        let payload = format!("{}\r\n{}\r\n", uri(&text), uri(&image));
        let transport = FakeTransport {
            types: vec!["text/uri-list".into()],
            payloads: HashMap::from([("text/uri-list".into(), payload.into_bytes())]),
            calls: Rc::new(RefCell::new(Vec::new())),
        };
        let mut clipboard = SystemClipboard::with_transport(Box::new(transport));
        let pasted = clipboard.read_pasted_image().unwrap().unwrap();
        assert_eq!(pasted.name, "shot one.png");
        assert_eq!(pasted.bytes, std::fs::read(&image).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_or_non_image_file_lists_return_none() {
        let transport = FakeTransport {
            types: vec!["text/plain;charset=utf-8".into()],
            payloads: HashMap::new(),
            calls: Rc::new(RefCell::new(Vec::new())),
        };
        let mut clipboard = SystemClipboard::with_transport(Box::new(transport));
        assert_eq!(clipboard.read_pasted_image(), Ok(None));
    }
}
