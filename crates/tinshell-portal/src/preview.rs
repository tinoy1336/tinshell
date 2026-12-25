//! Preview pane content for one chooser window.

use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use cairo::ImageSurface;
use tinshell_ui::load_still;

use crate::fs::{basename, format_bytes_compact, format_modified, guess_mime};

pub const GLYPH_PREVIEW_FILE: &str = "\u{f0214}";
pub const GLYPH_PREVIEW_IMAGE: &str = "\u{f021f}";
pub const GLYPH_PREVIEW_VIDEO: &str = "\u{f022b}";
pub const GLYPH_PREVIEW_AUDIO: &str = "\u{f0223}";
pub const GLYPH_PREVIEW_FOLDER: &str = "\u{f024b}";

/// One label/value row under the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailRow {
    pub label: String,
    pub value: String,
}

/// Media kind derived from a path's extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaKind {
    Image,
    AnimatedImage,
    Audio,
    Video,
    Other,
}

fn media_kind(path: &str) -> MediaKind {
    let name = basename(path);
    let Some(dot) = name.rfind('.') else {
        return MediaKind::Other;
    };
    if dot == 0 {
        return MediaKind::Other;
    }
    match name[dot + 1..].to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "bmp" | "svg" | "tif" | "tiff" | "ico" | "heic" | "avif"
        | "jxl" => MediaKind::Image,
        "gif" | "webp" => MediaKind::AnimatedImage,
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" => MediaKind::Audio,
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "wmv" | "flv" => MediaKind::Video,
        _ => MediaKind::Other,
    }
}

fn is_still_image(path: &str) -> bool {
    matches!(
        media_kind(path),
        MediaKind::Image | MediaKind::AnimatedImage
    )
}

/// What the preview draws in its view slot.
#[derive(Debug)]
pub enum PreviewContent {
    Empty,
    Still {
        surface: Rc<ImageSurface>,
        width: u32,
        height: u32,
    },
    Placeholder {
        glyph: &'static str,
        note: &'static str,
    },
}

/// Decoded preview item, detail rows and action availability.
#[derive(Debug)]
pub struct PortalPreview {
    pub current_path: Option<String>,
    pub identity: String,
    pub content: PreviewContent,
    pub details: Vec<DetailRow>,
    pub openable: bool,
}

impl Default for PortalPreview {
    fn default() -> Self {
        Self::new()
    }
}

impl PortalPreview {
    pub fn new() -> Self {
        Self {
            current_path: None,
            identity: String::new(),
            content: PreviewContent::Empty,
            details: Vec::new(),
            openable: false,
        }
    }

    /// Release the decoded still and detail rows.
    pub fn clear(&mut self) {
        self.current_path = None;
        self.identity.clear();
        self.content = PreviewContent::Empty;
        self.details.clear();
        self.openable = false;
    }

    /// Load the item the chooser selection names, or clear when absent.
    pub fn follow(&mut self, enabled: bool, path: Option<&str>) {
        if !enabled {
            self.clear();
            return;
        }
        let Some(path) = path else {
            self.clear();
            return;
        };
        let identity = source_identity(path);
        if self.current_path.as_deref() == Some(path) && self.identity == identity {
            return;
        }
        self.identity = identity;
        self.current_path = Some(path.to_string());
        self.details.clear();
        self.openable = true;
        let kind = media_kind(path);
        if is_still_image(path) {
            if let Ok(surface) = load_still(Path::new(path)) {
                let width = surface.width().max(0) as u32;
                let height = surface.height().max(0) as u32;
                self.content = PreviewContent::Still {
                    surface: Rc::new(surface),
                    width,
                    height,
                };
                self.details = file_details(path, kind, Some((width, height)));
                // A decoded still fills the pane; only kinds the pane
                // cannot render keep the open action.
                self.openable = false;
                return;
            }
            self.content = PreviewContent::Placeholder {
                glyph: GLYPH_PREVIEW_IMAGE,
                note: "cannot preview",
            };
            self.details = file_details(path, kind, None);
            return;
        }
        let is_dir = fs::metadata(path).is_ok_and(|meta| meta.is_dir());
        let (glyph, note) = if is_dir {
            (GLYPH_PREVIEW_FOLDER, "folder")
        } else {
            match kind {
                MediaKind::Video => (GLYPH_PREVIEW_VIDEO, "video"),
                MediaKind::Audio => (GLYPH_PREVIEW_AUDIO, "audio"),
                _ => (GLYPH_PREVIEW_FILE, "no preview"),
            }
        };
        self.content = PreviewContent::Placeholder { glyph, note };
        self.details = file_details(path, kind, None);
    }
}

fn source_identity(path: &str) -> String {
    let Ok(meta) = fs::metadata(path) else {
        return path.to_string();
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| format!("{}.{}", duration.as_secs(), duration.subsec_nanos()))
        .unwrap_or_default();
    format!("{path}\0{}\0{modified}", meta.len())
}

fn file_details(path: &str, kind: MediaKind, still: Option<(u32, u32)>) -> Vec<DetailRow> {
    let mut rows = Vec::new();
    if let Some((width, height)) = still
        && width > 0
        && height > 0
    {
        rows.push(DetailRow {
            label: "dimensions".to_string(),
            value: format!("{width} × {height}"),
        });
        let megapixels = f64::from(width) * f64::from(height) / 1_000_000.0;
        if megapixels >= 1.0 {
            rows.push(DetailRow {
                label: "megapixels".to_string(),
                value: format!("{megapixels:.1} MP"),
            });
        }
    }
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > 0 {
            rows.push(DetailRow {
                label: "size".to_string(),
                value: format_bytes_compact(meta.len()),
            });
        }
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        if let Some(modified) = format_modified(modified_ms) {
            rows.push(DetailRow {
                label: "modified".to_string(),
                value: modified,
            });
        }
        let content_type = if meta.is_dir() {
            "inode/directory".to_string()
        } else {
            guess_mime(path)
        };
        rows.push(DetailRow {
            label: "type".to_string(),
            value: content_type,
        });
    }
    match kind {
        MediaKind::AnimatedImage => rows.push(DetailRow {
            label: "note".to_string(),
            value: "animated — first frame shown".to_string(),
        }),
        MediaKind::Video | MediaKind::Audio => rows.push(DetailRow {
            label: "note".to_string(),
            value: "opens in the media app".to_string(),
        }),
        _ => {}
    }
    rows
}

/// Glyph used by the pane for one entry kind.
pub fn preview_glyph(path: &str) -> &'static str {
    match media_kind(path) {
        MediaKind::Image | MediaKind::AnimatedImage => GLYPH_PREVIEW_IMAGE,
        MediaKind::Video => GLYPH_PREVIEW_VIDEO,
        MediaKind::Audio => GLYPH_PREVIEW_AUDIO,
        MediaKind::Other => {
            if fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
                GLYPH_PREVIEW_FOLDER
            } else {
                GLYPH_PREVIEW_FILE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-preview-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn preview_decodes_stills_and_classifies_kinds() {
        let dir = fixture("kinds");
        let image_path = dir.join("shot.png");
        let png = tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(40.0, 20.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_draw::Rect::new(0.0, 0.0, 40.0, 20.0),
                    tinshell_draw::Paint::new(0.2, 0.4, 0.8, 1.0),
                );
            },
        )
        .unwrap();
        fs::write(&image_path, png).unwrap();
        let mut preview = PortalPreview::new();
        preview.follow(true, Some(&image_path.to_string_lossy()));
        match &preview.content {
            PreviewContent::Still { width, height, .. } => assert_eq!((*width, *height), (40, 20)),
            other => panic!("expected decoded still, got {other:?}"),
        }
        assert!(
            !preview.openable,
            "decoded still suppresses the open action"
        );
        assert!(
            preview
                .details
                .iter()
                .any(|row| row.label == "dimensions" && row.value == "40 × 20")
        );
        assert!(
            preview
                .details
                .iter()
                .any(|row| row.label == "type" && row.value == "image/png")
        );

        let folder = dir.join("folder");
        fs::create_dir_all(&folder).unwrap();
        preview.follow(true, Some(&folder.to_string_lossy()));
        assert!(matches!(
            preview.content,
            PreviewContent::Placeholder {
                glyph: GLYPH_PREVIEW_FOLDER,
                note: "folder"
            }
        ));
        assert!(preview.openable);
        assert!(
            preview
                .details
                .iter()
                .any(|row| row.label == "type" && row.value == "inode/directory")
        );

        let text = dir.join("note.txt");
        fs::write(&text, b"hello").unwrap();
        preview.follow(true, Some(&text.to_string_lossy()));
        assert!(matches!(
            preview.content,
            PreviewContent::Placeholder {
                glyph: GLYPH_PREVIEW_FILE,
                note: "no preview"
            }
        ));
        assert!(preview.openable);

        let video = dir.join("clip.mp4");
        fs::write(&video, b"data").unwrap();
        preview.follow(true, Some(&video.to_string_lossy()));
        assert!(matches!(
            preview.content,
            PreviewContent::Placeholder {
                glyph: GLYPH_PREVIEW_VIDEO,
                note: "video"
            }
        ));
        assert!(
            preview
                .details
                .iter()
                .any(|row| row.label == "note" && row.value == "opens in the media app")
        );

        let broken = dir.join("broken.png");
        fs::write(&broken, b"not an image").unwrap();
        preview.follow(true, Some(&broken.to_string_lossy()));
        assert!(matches!(
            preview.content,
            PreviewContent::Placeholder {
                glyph: GLYPH_PREVIEW_IMAGE,
                note: "cannot preview"
            }
        ));
        assert!(preview.openable);

        preview.follow(false, Some(&text.to_string_lossy()));
        assert!(matches!(preview.content, PreviewContent::Empty));
        assert!(preview.current_path.is_none());
        preview.follow(true, None);
        assert!(matches!(preview.content, PreviewContent::Empty));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn details_report_megapixels_and_local_modified_time() {
        let dir = fixture("details");
        let path = dir.join("large.png");
        fs::write(&path, b"data").unwrap();
        let rows = file_details(
            &path.to_string_lossy(),
            MediaKind::Image,
            Some((1600, 1200)),
        );
        assert!(
            rows.iter()
                .any(|row| row.label == "megapixels" && row.value == "1.9 MP")
        );
        let rows = file_details(&path.to_string_lossy(), MediaKind::AnimatedImage, None);
        assert!(
            rows.iter()
                .any(|row| row.label == "note" && row.value == "animated — first frame shown")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn still_preview_reuses_decoded_surface_and_reloads_changed_source() {
        let dir = fixture("cache");
        let image_path = dir.join("shot.png");
        let sample_png = |width: f64, height: f64| {
            tinshell_ui::HeadlessSurface::render_png(
                tinshell_ui::RenderTarget::new(width, height, 1.0),
                |canvas| {
                    canvas.fill_rect(
                        tinshell_draw::Rect::new(0.0, 0.0, width, height),
                        tinshell_draw::Paint::new(0.2, 0.5, 0.8, 1.0),
                    );
                },
            )
            .unwrap()
        };
        fs::write(&image_path, sample_png(40.0, 20.0)).unwrap();
        let path = image_path.to_string_lossy().into_owned();
        let mut preview = PortalPreview::new();
        preview.follow(true, Some(&path));
        let first_surface = match &preview.content {
            PreviewContent::Still {
                surface,
                width,
                height,
            } => {
                assert_eq!((*width, *height), (40, 20));
                surface.clone()
            }
            other => panic!("expected decoded still, got {other:?}"),
        };
        let first_weak = Rc::downgrade(&first_surface);
        preview.follow(true, Some(&path));
        match &preview.content {
            PreviewContent::Still { surface, .. } => {
                assert!(
                    Rc::ptr_eq(surface, &first_surface),
                    "same path and metadata keep the decoded surface"
                );
            }
            other => panic!("expected decoded still, got {other:?}"),
        }
        drop(first_surface);
        fs::write(&image_path, sample_png(60.0, 30.0)).unwrap();
        preview.follow(true, Some(&path));
        let second_weak = match &preview.content {
            PreviewContent::Still {
                surface,
                width,
                height,
            } => {
                assert_eq!((*width, *height), (60, 30));
                assert!(
                    first_weak.upgrade().is_none(),
                    "changed source metadata replaces the cached surface"
                );
                Rc::downgrade(surface)
            }
            other => panic!("expected decoded still, got {other:?}"),
        };
        preview.clear();
        assert!(second_weak.upgrade().is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
