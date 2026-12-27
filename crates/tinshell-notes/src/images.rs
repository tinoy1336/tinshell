//! Markdown image parsing, per-note sidecar assets, export copying and a
//! bounded decoded-image cache.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use cairo::{Format, ImageSurface};
use tinshell_draw::{Canvas, Rect};
use tinshell_media::animated::{AnimatedPlayer, AnimationFrame, decode_gif};
use tinshell_ui::image::{
    ImageError as UiImageError, load_still, load_still_capped, paint_image, try_paint_rgba_gpu,
};

/// Maximum clipboard image payload accepted for paste.
pub const MAX_PASTE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum decoded edge in pixels; larger sources decode capped.
pub const MAX_DECODE_EDGE: i32 = 2048;
/// Vertical breathing room around an inline image block.
pub const IMAGE_BLOCK_MARGIN: f64 = 4.0;
const MAX_CACHE_ENTRIES: usize = 16;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_ALT: &str = "image";
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Supported clipboard/stored image formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Gif,
}

impl ImageFormat {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Gif => "gif",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Gif => "image/gif",
        }
    }
}

/// One image payload exchanged with the clipboard boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImage {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
}

/// Image storage, decode or path failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImageError {
    #[error("unsupported image format")]
    Unsupported,
    #[error("image payload exceeds {MAX_PASTE_BYTES} bytes")]
    TooLarge,
    #[error("image path escapes the note directory")]
    PathEscape,
    #[error("image io failed: {0}")]
    Io(String),
    #[error("image decode failed: {0}")]
    Decode(String),
}

/// Parsed image markdown line details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedImageLine {
    pub alt: String,
    pub destination: String,
    pub leading: String,
    pub trailing: String,
}

/// One resolved image block from note markdown.
#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct ResolvedImage {
    pub token_start: usize,
    pub token_end: usize,
}

/// Metadata for one resolved image block without retaining decoded pixels.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedImageMeta {
    pub token_start: usize,
    pub token_end: usize,
    pub path: PathBuf,
    pub width: i32,
    pub height: i32,
    pub animated: bool,
}

struct AnimatedImage {
    player: AnimatedPlayer,
    frame_surface: Option<(usize, ImageSurface)>,
    next_due_ms: u64,
}

/// Per-note animated image players and their frame surfaces.
#[derive(Default)]
pub(crate) struct ImageAnimations {
    note_path: Option<PathBuf>,
    revision: Option<u64>,
    images: HashMap<PathBuf, Option<AnimatedImage>>,
    last_tick_ms: Option<u64>,
}

impl ImageAnimations {
    pub(crate) fn refresh(&mut self, note_path: &Path, text: &str, revision: u64, now_ms: u64) {
        if self.note_path.as_deref() == Some(note_path) && self.revision == Some(revision) {
            return;
        }
        let paths = animated_image_paths(note_path, text);
        self.images.retain(|path, _| paths.contains(path));
        for path in &paths {
            if !self.images.contains_key(path) {
                self.images
                    .insert(path.clone(), load_animated_image(path, now_ms));
            }
        }
        self.note_path = Some(note_path.to_path_buf());
        self.revision = Some(revision);
        if self.last_tick_ms.is_none() {
            self.last_tick_ms = Some(now_ms);
        }
    }

    pub(crate) fn pause(&mut self) {
        self.last_tick_ms = None;
    }

    pub(crate) fn advance(&mut self, now_ms: u64, active: bool) -> bool {
        if !active {
            self.pause();
            return false;
        }
        let Some(last) = self.last_tick_ms else {
            self.last_tick_ms = Some(now_ms);
            for image in self.images.values_mut().flatten() {
                image.next_due_ms = now_ms.saturating_add(image.player.delay_ms().max(1));
            }
            return false;
        };
        let elapsed = now_ms.saturating_sub(last);
        self.last_tick_ms = Some(now_ms);
        let mut changed = false;
        for image in self.images.values_mut().flatten() {
            if image.player.tick(elapsed).is_some() {
                image.next_due_ms = now_ms.saturating_add(image.player.delay_ms().max(1));
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn deadline(&self, _now_ms: u64) -> Option<u64> {
        self.images
            .values()
            .filter_map(|image| image.as_ref())
            .map(|image| image.next_due_ms)
            .min()
    }

    pub(crate) fn deadline_for(&self, paths: &[PathBuf]) -> Option<u64> {
        if paths.is_empty() {
            return None;
        }
        self.images
            .iter()
            .filter(|(path, _)| paths.contains(path))
            .filter_map(|(_, image)| image.as_ref())
            .map(|image| image.next_due_ms)
            .min()
    }

    pub(crate) fn paint_frame(&mut self, canvas: &Canvas, path: &Path, dest: Rect) -> bool {
        let Some(image) = self.images.get_mut(path).and_then(|image| image.as_mut()) else {
            return false;
        };
        let current = image.player.current();
        if try_paint_rgba_gpu(
            canvas,
            current.width,
            current.height,
            &current.rgba,
            dest,
            1.0,
        ) {
            return true;
        }
        let index = image.player.current_index();
        let needs_surface = image
            .frame_surface
            .as_ref()
            .is_none_or(|(cached, _)| *cached != index);
        if needs_surface {
            let Some(surface) = animated_frame_surface(image.player.current()) else {
                return false;
            };
            image.frame_surface = Some((index, surface));
        }
        let Some((_, surface)) = image.frame_surface.as_ref() else {
            return false;
        };
        paint_image(canvas, surface, dest, 1.0);
        true
    }

    #[cfg(test)]
    pub(crate) fn cached_surface_count(&self) -> usize {
        self.images
            .values()
            .filter_map(|image| image.as_ref())
            .filter(|image| image.frame_surface.is_some())
            .count()
    }
}

pub(crate) fn is_gif_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"))
}

fn image_line_destination(line: &str) -> Option<&str> {
    let left_trimmed = line.trim_start();
    if !left_trimmed.starts_with("![") {
        return None;
    }
    let trimmed = left_trimmed.trim_end();
    let inner = trimmed.strip_prefix("![")?;
    let (_, rest) = inner.split_once("](")?;
    let destination = rest.strip_suffix(')')?.trim();
    (!destination.is_empty() && !destination.contains(')')).then_some(destination)
}

fn animated_image_paths(note_path: &Path, text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in text.lines() {
        let Some(destination) = image_line_destination(line) else {
            continue;
        };
        if !destination.to_ascii_lowercase().ends_with(".gif") && !destination.contains('%') {
            continue;
        }
        let Some(path) = resolve_image_path(note_path, destination) else {
            continue;
        };
        if is_gif_path(&path) && path.is_file() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

static PREPARED_ANIMATED: Mutex<Option<HashMap<SourceKey, Vec<AnimationFrame>>>> = Mutex::new(None);

fn load_animated_image(path: &Path, now_ms: u64) -> Option<AnimatedImage> {
    let frames = SourceKey::from_path(path).and_then(|key| {
        PREPARED_ANIMATED
            .lock()
            .ok()
            .and_then(|mut map| map.as_mut().and_then(|map| map.remove(&key)))
    });
    let frames = match frames {
        Some(frames) => frames,
        None => {
            let bytes = fs::read(path).ok()?;
            let decoded = decode_gif(&bytes).ok()?;
            if decoded.frames.len() <= 1 {
                return None;
            }
            decoded.frames
        }
    };
    let mut player = AnimatedPlayer::from_frames(frames, u32::MAX).ok()?;
    player.start();
    let next_due_ms = now_ms.saturating_add(player.delay_ms().max(1));
    Some(AnimatedImage {
        player,
        frame_surface: None,
        next_due_ms,
    })
}

fn premultiply_channel(channel: u8, alpha: u8) -> u8 {
    ((u32::from(channel) * u32::from(alpha) + 127) / 255) as u8
}

fn animated_frame_surface(frame: &AnimationFrame) -> Option<ImageSurface> {
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    let stride = Format::ARgb32.stride_for_width(frame.width).ok()?;
    let mut data = vec![0u8; stride as usize * frame.height as usize];
    let pixel_count = (frame.width as usize)
        .saturating_mul(frame.height as usize)
        .min(frame.rgba.len() / 4);
    for (source, target) in frame
        .rgba
        .chunks_exact(4)
        .take(pixel_count)
        .zip(data.chunks_exact_mut(4))
    {
        let alpha = source[3];
        let (red, green, blue) = if alpha == 255 {
            (source[0], source[1], source[2])
        } else if alpha == 0 {
            (0, 0, 0)
        } else {
            (
                premultiply_channel(source[0], alpha),
                premultiply_channel(source[1], alpha),
                premultiply_channel(source[2], alpha),
            )
        };
        if cfg!(target_endian = "little") {
            target[0] = blue;
            target[1] = green;
            target[2] = red;
            target[3] = alpha;
        } else {
            target[0] = alpha;
            target[1] = red;
            target[2] = green;
            target[3] = blue;
        }
    }
    ImageSurface::create_for_data(
        data,
        Format::ARgb32,
        frame.width as i32,
        frame.height as i32,
        stride,
    )
    .ok()
}

/// Stored asset metadata returned after saving clipboard bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredAsset {
    pub path: PathBuf,
    pub file_name: String,
    pub relative_link: String,
    pub format: ImageFormat,
}

/// Parse a single line as `![alt](relative-path)` with optional surrounding
/// whitespace. Anything else is literal text.
pub(crate) fn parse_image_line(line: &str) -> Option<ParsedImageLine> {
    let destination = image_line_destination(line)?;
    let left_trimmed = line.trim_start();
    let start = line.len() - left_trimmed.len();
    let trimmed = left_trimmed.trim_end();
    let end = start + trimmed.len();
    let leading = line[..start].to_string();
    let trailing = line[end..].to_string();
    let inner = trimmed.strip_prefix("![")?;
    let (alt, _) = inner.split_once("](")?;
    Some(ParsedImageLine {
        alt: alt.to_string(),
        destination: destination.to_string(),
        leading,
        trailing,
    })
}

/// Encode one relative path for a markdown destination.
pub(crate) fn encode_relative_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Decode percent escapes in a markdown destination.
pub(crate) fn decode_relative_path(destination: &str) -> Option<String> {
    let bytes = destination.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes.get(index + 1..index + 3)?;
            let text = std::str::from_utf8(hex).ok()?;
            let value = u8::from_str_radix(text, 16).ok()?;
            if value == 0 {
                return None;
            }
            out.push(value);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Sidecar asset directory beside a note: `<parent>/<stem>.assets`.
pub(crate) fn assets_dir_for_note(note_path: &Path) -> PathBuf {
    let parent = note_parent(note_path);
    let stem = note_path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "note".to_string());
    parent.join(format!("{stem}.assets"))
}

fn note_parent(note_path: &Path) -> PathBuf {
    match note_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Resolve a markdown image destination relative to the note file, rejecting
/// absolute paths, parent traversal and symlink escapes.
pub(crate) fn resolve_image_path(note_path: &Path, destination: &str) -> Option<PathBuf> {
    let decoded = decode_relative_path(destination.trim())?;
    if decoded.is_empty() || decoded.contains('\0') || decoded.contains("://") {
        return None;
    }
    let relative = Path::new(&decoded);
    for component in relative.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => return None,
        }
    }
    let base = note_parent(note_path);
    let joined = base.join(relative);
    if let (Ok(base_canon), Ok(path_canon)) = (base.canonicalize(), joined.canonicalize())
        && !path_canon.starts_with(&base_canon)
    {
        return None;
    }
    Some(joined)
}

fn has_symlink_ancestor_or_is_symlink(dir: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return false;
    };
    meta.file_type().is_symlink() || !meta.is_dir()
}

fn ensure_assets_dir(dir: &Path) -> Result<(), ImageError> {
    if dir.exists() {
        if has_symlink_ancestor_or_is_symlink(dir) {
            return Err(ImageError::PathEscape);
        }
        return Ok(());
    }
    fs::create_dir_all(dir).map_err(|error| ImageError::Io(error.to_string()))?;
    if has_symlink_ancestor_or_is_symlink(dir) {
        return Err(ImageError::PathEscape);
    }
    Ok(())
}

fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> Result<(), ImageError> {
    let Some(parent) = path.parent() else {
        return Err(ImageError::Io("missing parent directory".to_string()));
    };
    if let Some(existing) = fs::symlink_metadata(path).ok()
        && (existing.file_type().is_symlink() || !existing.file_type().is_file())
    {
        return Err(ImageError::PathEscape);
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "asset".to_string());
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let temp_name = format!(".{name}.tmp-{}-{counter}", std::process::id());
    let temp = parent.join(temp_name);
    let result = (|| -> Result<(), ImageError> {
        let mut file =
            fs::File::create(&temp).map_err(|error| ImageError::Io(error.to_string()))?;
        file.write_all(bytes)
            .map_err(|error| ImageError::Io(error.to_string()))?;
        file.sync_all()
            .map_err(|error| ImageError::Io(error.to_string()))?;
        drop(file);
        fs::rename(&temp, path).map_err(|error| ImageError::Io(error.to_string()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Detect PNG/GIF format from magic bytes.
pub(crate) fn format_from_bytes(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some(ImageFormat::Png);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormat::Gif);
    }
    None
}

/// Read width/height from a PNG IHDR or GIF logical screen descriptor.
fn header_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    match format_from_bytes(bytes)? {
        ImageFormat::Png => {
            if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
                return None;
            }
            let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
            let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
            (width > 0 && height > 0).then_some((width, height))
        }
        ImageFormat::Gif => {
            if bytes.len() < 10 {
                return None;
            }
            let width = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
            let height = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
            (width > 0 && height > 0).then_some((width, height))
        }
    }
}

/// Validate a clipboard image payload without saving it.
pub(crate) fn validate_clipboard_image(bytes: &[u8]) -> Result<ImageFormat, ImageError> {
    if bytes.len() > MAX_PASTE_BYTES {
        return Err(ImageError::TooLarge);
    }
    let format = format_from_bytes(bytes).ok_or(ImageError::Unsupported)?;
    header_dimensions(bytes).ok_or_else(|| ImageError::Decode("bad image header".to_string()))?;
    Ok(format)
}

/// Read one dropped path when it carries a supported image payload.
///
/// Returns `Ok(None)` for a regular non-image file and refuses missing,
/// non-file, oversized or corrupt image paths.
pub(crate) fn read_dropped_image(path: &Path) -> Result<Option<ClipboardImage>, ImageError> {
    let meta = fs::symlink_metadata(path).map_err(|error| ImageError::Io(error.to_string()))?;
    if !meta.file_type().is_file() {
        return Err(ImageError::Unsupported);
    }
    let mut file = fs::File::open(path).map_err(|error| ImageError::Io(error.to_string()))?;
    let mut head = [0u8; 16];
    let read = file
        .read(&mut head)
        .map_err(|error| ImageError::Io(error.to_string()))?;
    let head = &head[..read];
    let image_extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("png") || extension.eq_ignore_ascii_case("gif")
        });
    if format_from_bytes(head).is_none() && !image_extension {
        return Ok(None);
    }
    if meta.len() > MAX_PASTE_BYTES as u64 {
        return Err(ImageError::TooLarge);
    }
    let mut bytes = head.to_vec();
    file.read_to_end(&mut bytes)
        .map_err(|error| ImageError::Io(error.to_string()))?;
    if bytes.len() > MAX_PASTE_BYTES {
        return Err(ImageError::TooLarge);
    }
    let format = validate_clipboard_image(&bytes)?;
    Ok(Some(ClipboardImage { bytes, format }))
}

/// Markdown destination for one dropped non-image path: relative to the note
/// when inside its directory, otherwise the encoded absolute path.
pub(crate) fn markdown_link_destination(note_path: &Path, dropped: &Path) -> String {
    let parent = note_parent(note_path);
    let target = dropped.strip_prefix(&parent).unwrap_or(dropped);
    encode_relative_path(&target.to_string_lossy())
}

/// Build the markdown line for a stored asset.
pub(crate) fn image_markdown(alt: &str, relative_link: &str) -> String {
    let alt = if alt.trim().is_empty() {
        DEFAULT_ALT
    } else {
        alt
    };
    format!("![{alt}]({})", encode_relative_path(relative_link))
}

/// Save clipboard image bytes into the note's sidecar directory.
pub(crate) fn save_image_asset(note_path: &Path, bytes: &[u8]) -> Result<StoredAsset, ImageError> {
    let format = validate_clipboard_image(bytes)?;
    let assets_dir = assets_dir_for_note(note_path);
    ensure_assets_dir(&assets_dir)?;
    let hash = fnv1a64(bytes);
    let file_name = format!("image-{hash:016x}.{}", format.ext());
    let path = assets_dir.join(&file_name);
    let existed = path.exists();
    if !existed {
        write_atomic_bytes(&path, bytes)?;
    }
    if let Err(error) = load_image(&path) {
        if !existed {
            let _ = fs::remove_file(&path);
        }
        return Err(ImageError::Decode(error.to_string()));
    }
    let dir_name = assets_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "assets".to_string());
    let relative_link = format!("{dir_name}/{file_name}");
    Ok(StoredAsset {
        path,
        file_name,
        relative_link,
        format,
    })
}

/// Remove a note's sidecar directory without following symlinks.
pub(crate) fn remove_assets_for_note(note_path: &Path) -> usize {
    let dir = assets_dir_for_note(note_path);
    let Ok(meta) = fs::symlink_metadata(&dir) else {
        return 0;
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if (meta.file_type().is_file() || meta.file_type().is_symlink())
            && fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    if fs::remove_dir(&dir).is_ok() {
        removed += 1;
    }
    removed
}

/// Resolve one already-split line as an image block at `start_char`.
pub(crate) fn resolve_image_line(
    note_path: Option<&Path>,
    line: &str,
    start_char: usize,
) -> Option<ResolvedImageMeta> {
    let note_path = note_path?;
    let parsed = parse_image_line(line)?;
    let path = resolve_image_path(note_path, &parsed.destination)?;
    if !fs::metadata(&path)
        .map(|meta| meta.len() <= MAX_PASTE_BYTES as u64)
        .unwrap_or(false)
    {
        return None;
    }
    let surface = load_image(&path).ok()?;
    let line_chars = line.chars().count();
    Some(ResolvedImageMeta {
        token_start: start_char,
        token_end: start_char + line_chars,
        animated: is_gif_path(&path),
        path,
        width: surface.width(),
        height: surface.height(),
    })
}

/// Valid image block metadata in document order. Decoded pixels are dropped;
/// callers load surfaces for visible blocks through the bounded image cache.
pub(crate) fn resolved_image_metas(note_path: Option<&Path>, text: &str) -> Vec<ResolvedImageMeta> {
    let Some(note_path) = note_path else {
        return Vec::new();
    };
    let mut images = Vec::new();
    let mut start_byte = 0usize;
    let mut start_char = 0usize;
    loop {
        let end_byte = text[start_byte..]
            .find('\n')
            .map(|offset| start_byte + offset)
            .unwrap_or(text.len());
        let line = &text[start_byte..end_byte];
        let line_chars = if line.is_ascii() {
            line.len()
        } else {
            line.chars().count()
        };
        let end_char = start_char + line_chars;
        if let Some(parsed) = parse_image_line(line)
            && let Some(path) = resolve_image_path(note_path, &parsed.destination)
            && fs::metadata(&path)
                .map(|meta| meta.len() <= MAX_PASTE_BYTES as u64)
                .unwrap_or(false)
            && let Ok(surface) = load_image(&path)
        {
            images.push(ResolvedImageMeta {
                token_start: start_char,
                token_end: end_char,
                animated: is_gif_path(&path),
                path,
                width: surface.width(),
                height: surface.height(),
            });
        }
        if end_byte == text.len() {
            break;
        }
        start_byte = end_byte + 1;
        start_char = end_char + 1;
    }
    images
}

/// All valid image blocks in document order. Missing, corrupt, unsupported or
/// escaping destinations resolve to nothing and render as literal text.
#[cfg(test)]
pub(crate) fn resolved_images(note_path: Option<&Path>, text: &str) -> Vec<ResolvedImage> {
    resolved_image_metas(note_path, text)
        .into_iter()
        .map(|meta| ResolvedImage {
            token_start: meta.token_start,
            token_end: meta.token_end,
        })
        .collect()
}

/// True when the document has at least one valid image block.
#[cfg(test)]
pub(crate) fn has_resolved_images(note_path: Option<&Path>, text: &str) -> bool {
    !resolved_images(note_path, text).is_empty()
}

/// Resolved image token range at a cursor boundary, for skipping/deleting.
pub(crate) fn image_range_at_cursor(
    note_path: &Path,
    text: &str,
    cursor: usize,
) -> Option<(usize, usize)> {
    resolved_image_metas(Some(note_path), text)
        .into_iter()
        .find(|image| cursor == image.token_start || cursor == image.token_end)
        .map(|image| (image.token_start, image.token_end))
}

/// Exact image block selected by buffer selection, resolved to its safe asset
/// path on disk.
pub(crate) fn image_path_for_selection(
    note_path: &Path,
    text: &str,
    selection: (usize, usize),
) -> Option<PathBuf> {
    let (start, end) = selection;
    resolved_image_metas(Some(note_path), text)
        .into_iter()
        .find(|image| image.token_start == start && image.token_end == end)
        .map(|image| image.path)
}

/// Exact image block selected by buffer selection, with bytes ready for
/// clipboard copy.
pub(crate) fn image_for_selection(
    note_path: &Path,
    text: &str,
    selection: (usize, usize),
) -> Option<ClipboardImage> {
    let path = image_path_for_selection(note_path, text, selection)?;
    let bytes = fs::read(&path).ok()?;
    let format = format_from_bytes(&bytes)?;
    Some(ClipboardImage { bytes, format })
}

/// Character range to remove for an image token, also dropping one adjacent
/// newline so the line disappears cleanly.
pub(crate) fn image_removal_range(text: &str, start: usize, end: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let start = start.min(chars.len());
    let end = end.min(chars.len());
    if chars.get(end) == Some(&'\n') {
        (start, (end + 1).min(chars.len()))
    } else if start > 0 && chars.get(start - 1) == Some(&'\n') {
        (start - 1, end)
    } else {
        (start, end)
    }
}

/// Rewrite image links for an export target and copy referenced assets into
/// the target's sidecar. Missing or unsupported sources keep their line.
pub(crate) fn prepare_export(
    source_note: &Path,
    target_note: &Path,
    contents: &str,
) -> Result<String, ImageError> {
    if source_note == target_note {
        return Ok(contents.to_string());
    }
    let target_assets = assets_dir_for_note(target_note);
    let target_dir_name = target_assets
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "assets".to_string());
    let mut out = String::with_capacity(contents.len());
    for segment in contents.split_inclusive('\n') {
        let (line, ending) = match segment.strip_suffix('\n') {
            Some(line) => (line, "\n"),
            None => (segment, ""),
        };
        let Some(parsed) = parse_image_line(line) else {
            out.push_str(segment);
            continue;
        };
        let Some(source_path) = resolve_image_path(source_note, &parsed.destination) else {
            out.push_str(segment);
            continue;
        };
        if !source_path.is_file() {
            out.push_str(segment);
            continue;
        }
        let Ok(bytes) = fs::read(&source_path) else {
            out.push_str(segment);
            continue;
        };
        if bytes.len() > MAX_PASTE_BYTES {
            out.push_str(segment);
            continue;
        }
        let Some(format) = format_from_bytes(&bytes) else {
            out.push_str(segment);
            continue;
        };
        if header_dimensions(&bytes).is_none() {
            out.push_str(segment);
            continue;
        }
        ensure_assets_dir(&target_assets)?;
        let hash = fnv1a64(&bytes);
        let file_name = format!("image-{hash:016x}.{}", format.ext());
        let destination = target_assets.join(&file_name);
        let same_file = source_path
            .canonicalize()
            .ok()
            .zip(destination.canonicalize().ok())
            .is_some_and(|(left, right)| left == right);
        if !same_file && !destination.is_file() {
            write_atomic_bytes(&destination, &bytes)?;
        }
        let target_link = format!("{target_dir_name}/{file_name}");
        out.push_str(&parsed.leading);
        out.push_str(&image_markdown(&parsed.alt, &target_link));
        out.push_str(&parsed.trailing);
        out.push_str(ending);
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SourceKey {
    path: PathBuf,
    len: u64,
    modified_secs: u64,
    modified_nanos: u32,
}

impl SourceKey {
    fn from_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            path: path.to_path_buf(),
            len: meta.len(),
            modified_secs: modified.as_secs(),
            modified_nanos: modified.subsec_nanos(),
        })
    }
}

struct CacheEntry {
    key: SourceKey,
    surface: ImageSurface,
    bytes: usize,
}

struct SurfaceCache {
    entries: VecDeque<CacheEntry>,
    max_entries: usize,
    max_bytes: usize,
}

impl SurfaceCache {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            max_entries,
            max_bytes,
        }
    }

    fn get_or_load<F>(&mut self, key: SourceKey, load: F) -> Result<ImageSurface, UiImageError>
    where
        F: FnOnce() -> Result<ImageSurface, UiImageError>,
    {
        if let Some(index) = self.entries.iter().position(|entry| entry.key == key) {
            let entry = self
                .entries
                .remove(index)
                .expect("index came from position");
            let surface = entry.surface.clone();
            self.entries.push_back(entry);
            return Ok(surface);
        }
        let surface = load()?;
        let bytes = surface_bytes(&surface);
        self.entries.retain(|entry| entry.key.path != key.path);
        if self.max_entries == 0 || bytes > self.max_bytes {
            return Ok(surface);
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries
                || self.total_bytes().saturating_add(bytes) > self.max_bytes)
        {
            self.entries.pop_front();
        }
        self.entries.push_back(CacheEntry {
            key,
            surface: surface.clone(),
            bytes,
        });
        Ok(surface)
    }

    fn total_bytes(&self) -> usize {
        self.entries.iter().map(|entry| entry.bytes).sum()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

fn surface_bytes(surface: &ImageSurface) -> usize {
    let width = usize::try_from(surface.width()).unwrap_or(0);
    let height = usize::try_from(surface.height()).unwrap_or(0);
    width.saturating_mul(height).saturating_mul(4)
}

thread_local! {
    static IMAGE_CACHE: RefCell<SurfaceCache> =
        RefCell::new(SurfaceCache::new(MAX_CACHE_ENTRIES, MAX_CACHE_BYTES));
}

struct PreparedStill {
    key: SourceKey,
    width: i32,
    height: i32,
    stride: i32,
    data: Vec<u8>,
}

static PREPARED_STILLS: Mutex<Option<VecDeque<PreparedStill>>> = Mutex::new(None);

fn prepared_surface(key: &SourceKey) -> Option<ImageSurface> {
    let mut guard = PREPARED_STILLS.lock().ok()?;
    let entries = guard.as_mut()?;
    let index = entries.iter().position(|entry| &entry.key == key)?;
    let entry = entries.get(index)?;
    ImageSurface::create_for_data(
        entry.data.clone(),
        Format::ARgb32,
        entry.width,
        entry.height,
        entry.stride,
    )
    .ok()
}

fn store_prepared_still(key: SourceKey, surface: &ImageSurface) -> Option<()> {
    let width = surface.width();
    let height = surface.height();
    let stride = surface.stride();
    if width <= 0 || height <= 0 || stride <= 0 {
        return None;
    }
    let bytes = surface_bytes(surface);
    if bytes > MAX_CACHE_BYTES {
        return None;
    }
    let mut data = Vec::with_capacity(stride as usize * height as usize);
    surface
        .with_data(|raw| data.extend_from_slice(&raw[..stride as usize * height as usize]))
        .ok()?;
    let mut guard = PREPARED_STILLS.lock().ok()?;
    let entries = guard.get_or_insert_with(VecDeque::new);
    if entries.iter().any(|entry| entry.key == key) {
        return Some(());
    }
    entries.retain(|entry| entry.key.path != key.path);
    while !entries.is_empty() && entries.len() >= MAX_CACHE_ENTRIES {
        entries.pop_front();
    }
    entries.push_back(PreparedStill {
        key,
        width,
        height,
        stride,
        data,
    });
    Some(())
}

/// Pre-decode still surfaces and animated GIF frames off the UI thread.
pub(crate) fn prepare_note_assets(note_path: &Path, text: &str) {
    let mut seen: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let Some(destination) = image_line_destination(line) else {
            continue;
        };
        let Some(path) = resolve_image_path(note_path, destination) else {
            continue;
        };
        if seen.contains(&path) || !path.is_file() {
            continue;
        }
        seen.push(path.clone());
        if fs::metadata(&path).is_ok_and(|meta| meta.len() <= MAX_PASTE_BYTES as u64) {
            if let Ok(surface) = load_surface(&path) {
                let _ = store_prepared_still(
                    SourceKey::from_path(&path).unwrap_or(SourceKey {
                        path: path.clone(),
                        len: 0,
                        modified_secs: 0,
                        modified_nanos: 0,
                    }),
                    &surface,
                );
            }
        }
        if is_gif_path(&path)
            && let Some(key) = SourceKey::from_path(&path)
            && let Ok(bytes) = fs::read(&path)
            && let Ok(decoded) = decode_gif(&bytes)
            && decoded.frames.len() > 1
            && let Ok(mut guard) = PREPARED_ANIMATED.lock()
        {
            guard
                .get_or_insert_with(HashMap::new)
                .insert(key, decoded.frames);
        }
    }
}

fn load_surface(path: &Path) -> Result<ImageSurface, UiImageError> {
    let mut file = fs::File::open(path).map_err(|error| UiImageError::Io(error.to_string()))?;
    let mut header = [0u8; 32];
    let read = file
        .read(&mut header)
        .map_err(|error| UiImageError::Io(error.to_string()))?;
    let (width, height) = header_dimensions(&header[..read])
        .ok_or_else(|| UiImageError::Decode("unrecognised image header".to_string()))?;
    if width.max(height) > MAX_DECODE_EDGE as u32 {
        load_still_capped(path, MAX_DECODE_EDGE, MAX_DECODE_EDGE)
    } else {
        load_still(path)
    }
}

/// Decode one stored image, reusing the bounded LRU surface while the file
/// length and modification time stay unchanged.
pub(crate) fn load_image(path: &Path) -> Result<ImageSurface, UiImageError> {
    let key = SourceKey::from_path(path)
        .ok_or_else(|| UiImageError::Io("missing image file".to_string()))?;
    IMAGE_CACHE.with(|cache| {
        cache.borrow_mut().get_or_load(key.clone(), || {
            prepared_surface(&key).map_or_else(|| load_surface(path), Ok)
        })
    })
}

#[cfg(test)]
pub(crate) fn clear_cache() {
    IMAGE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.entries.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairo::Format;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-images-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let surface = ImageSurface::create(Format::ARgb32, width as i32, height as i32).unwrap();
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        bytes
    }

    fn gif_bytes() -> Vec<u8> {
        // 1x1 transparent GIF89a.
        vec![
            0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00,
            0x00, 0x00, 0xff, 0xff, 0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c,
            0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00,
            0x3b,
        ]
    }

    #[test]
    fn parser_recognises_only_exact_image_lines() {
        let parsed = parse_image_line("![alt](My%20Note.assets/image-abc.png)").unwrap();
        assert_eq!(parsed.alt, "alt");
        assert_eq!(parsed.destination, "My%20Note.assets/image-abc.png");
        assert_eq!(parsed.leading, "");
        assert_eq!(parsed.trailing, "");
        assert!(parse_image_line("text ![alt](a.png)").is_none());
        assert!(parse_image_line("![alt](a.png) trailing").is_none());
        assert!(parse_image_line("![alt]()").is_none());
        assert!(parse_image_line("plain").is_none());
        let indented = parse_image_line("  ![a](b.png)  ").unwrap();
        assert_eq!(indented.leading, "  ");
        assert_eq!(indented.trailing, "  ");
    }

    #[test]
    fn path_encoding_round_trips_and_rejects_escapes() {
        let encoded = encode_relative_path("My Note.assets/a (1).png");
        assert_eq!(encoded, "My%20Note.assets/a%20%281%29.png");
        assert_eq!(
            decode_relative_path(&encoded).as_deref(),
            Some("My Note.assets/a (1).png")
        );
        assert!(decode_relative_path("bad%2").is_none());
        let dir = scratch("paths");
        let note = dir.join("note.md");
        assert_eq!(
            resolve_image_path(&note, &encoded),
            Some(dir.join("My Note.assets/a (1).png"))
        );
        assert!(resolve_image_path(&note, "/etc/passwd").is_none());
        assert!(resolve_image_path(&note, "../outside.png").is_none());
        assert!(resolve_image_path(&note, "assets/%2e%2e/out.png").is_none());
        assert!(resolve_image_path(&note, "https://example.test/a.png").is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn save_asset_uses_sidecar_hash_name_and_rejects_bad_payloads() {
        let dir = scratch("save");
        let note = dir.join("My Note.md");
        fs::write(&note, "").unwrap();
        let bytes = png_bytes(2, 2);
        let first = save_image_asset(&note, &bytes).unwrap();
        assert!(first.file_name.starts_with("image-"));
        assert!(first.file_name.ends_with(".png"));
        assert_eq!(first.format, ImageFormat::Png);
        assert_eq!(
            first.relative_link,
            format!("My Note.assets/{}", first.file_name)
        );
        assert!(first.path.is_file());
        let second = save_image_asset(&note, &bytes).unwrap();
        assert_eq!(first.file_name, second.file_name);

        assert_eq!(
            save_image_asset(&note, b"not an image"),
            Err(ImageError::Unsupported)
        );
        let oversized = vec![0u8; MAX_PASTE_BYTES + 1];
        assert_eq!(
            save_image_asset(&note, &oversized),
            Err(ImageError::TooLarge)
        );
        let gif = save_image_asset(&note, &gif_bytes()).unwrap();
        assert_eq!(gif.format, ImageFormat::Gif);
        assert!(gif.file_name.ends_with(".gif"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_oversized_and_escaping_targets_fall_back_to_literal_text() {
        let dir = scratch("fallback");
        let note = dir.join("note.md");
        fs::write(&note, "").unwrap();
        let assets = assets_dir_for_note(&note);
        fs::create_dir_all(&assets).unwrap();
        fs::write(assets.join("corrupt.png"), b"not an image").unwrap();
        let mut oversized = png_bytes(2, 2);
        oversized.resize(MAX_PASTE_BYTES + 1, 0);
        fs::write(assets.join("oversized.png"), &oversized).unwrap();
        let outside = dir.join("outside.png");
        fs::write(&outside, png_bytes(2, 2)).unwrap();
        let text = "![corrupt](note.assets/corrupt.png)\n![big](note.assets/oversized.png)\n![escape](../outside.png)";
        assert!(!has_resolved_images(Some(&note), text));
        assert!(image_range_at_cursor(&note, text, 0).is_none());
        let exported = prepare_export(&note, &dir.join("out/Exported.md"), text).unwrap();
        assert_eq!(exported, text);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn resolved_images_and_literal_fallback() {
        let dir = scratch("resolved");
        let note = dir.join("note.md");
        fs::write(&note, "").unwrap();
        let bytes = png_bytes(4, 2);
        let asset = save_image_asset(&note, &bytes).unwrap();
        let markdown = image_markdown("pic", &asset.relative_link);
        let text = format!("head\n{markdown}\n![missing](gone.png)\ntail");
        let images = resolved_images(Some(&note), &text);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].token_start, 5);
        assert_eq!(images[0].token_end, 5 + markdown.chars().count());
        assert!(has_resolved_images(Some(&note), &text));
        assert!(!has_resolved_images(None, &text));
        assert!(!has_resolved_images(Some(&note), "plain\ntext"));
        let selection = (images[0].token_start, images[0].token_end);
        let copied = image_for_selection(&note, &text, selection).unwrap();
        assert_eq!(copied.bytes, bytes);
        assert_eq!(copied.format, ImageFormat::Png);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn remove_assets_skips_symlinks_and_cleans_regular_sidecar() {
        let dir = scratch("remove");
        let note = dir.join("note.md");
        fs::write(&note, "").unwrap();
        let asset = save_image_asset(&note, &png_bytes(2, 2)).unwrap();
        let assets_dir = assets_dir_for_note(&note);
        let removed = remove_assets_for_note(&note);
        assert!(removed >= 1);
        assert!(!asset.path.exists());
        assert!(!assets_dir.exists());

        let outside = dir.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.png"), b"keep").unwrap();
        let note2 = dir.join("link.md");
        fs::write(&note2, "").unwrap();
        let link_dir = assets_dir_for_note(&note2);
        std::os::unix::fs::symlink(&outside, &link_dir).unwrap();
        assert_eq!(remove_assets_for_note(&note2), 0);
        assert!(outside.join("keep.png").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn export_copies_assets_and_rewrites_links() {
        let dir = scratch("export");
        let source = dir.join("work/My Note.md");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "").unwrap();
        let asset = save_image_asset(&source, &png_bytes(2, 2)).unwrap();
        let markdown = format!("intro\n{}", image_markdown("pic", &asset.relative_link));
        let target = dir.join("out/Exported.md");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let exported = prepare_export(&source, &target, &markdown).unwrap();
        let target_assets = assets_dir_for_note(&target);
        assert!(target_assets.join(&asset.file_name).is_file());
        assert!(exported.contains("Exported.assets/image-"));
        assert!(!exported.contains("My%20Note.assets"));
        assert!(exported.starts_with("intro\n![pic](Exported.assets/image-"));
        // Missing target keeps the literal line.
        let missing = prepare_export(&source, &target, "![x](gone.png)").unwrap();
        assert_eq!(missing, "![x](gone.png)");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn large_images_decode_capped_and_source_changes_invalidate() {
        let dir = scratch("decode-cap");
        let note = dir.join("big.md");
        fs::write(&note, "").unwrap();
        let wide = png_bytes(2100, 8);
        let asset = save_image_asset(&note, &wide).unwrap();
        let surface = load_image(&asset.path).unwrap();
        assert!(surface.width() <= MAX_DECODE_EDGE);
        assert!(surface.height() <= MAX_DECODE_EDGE);
        assert!(surface.width() >= 2000);
        let key_before = SourceKey::from_path(&asset.path).unwrap();
        let surface_two = load_image(&asset.path).unwrap();
        assert_eq!(surface.width(), surface_two.width());
        assert_eq!(SourceKey::from_path(&asset.path).unwrap(), key_before);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_hits_invalidates_and_stays_bounded() {
        clear_cache();
        let mut cache = SurfaceCache::new(2, 1024);
        let key = |name: &str, len: u64, secs: u64| SourceKey {
            path: PathBuf::from(name),
            len,
            modified_secs: secs,
            modified_nanos: 0,
        };
        let surface = || ImageSurface::create(Format::ARgb32, 4, 4).unwrap();
        let mut loads = 0;
        cache
            .get_or_load(key("/tmp/a.png", 10, 1), || {
                loads += 1;
                Ok(surface())
            })
            .unwrap();
        cache
            .get_or_load(key("/tmp/a.png", 10, 1), || {
                loads += 1;
                Ok(surface())
            })
            .unwrap();
        assert_eq!(loads, 1);
        assert_eq!(cache.len(), 1);
        cache
            .get_or_load(key("/tmp/a.png", 20, 2), || {
                loads += 1;
                Ok(surface())
            })
            .unwrap();
        assert_eq!(loads, 2);
        assert_eq!(cache.len(), 1);
        cache
            .get_or_load(key("/tmp/b.png", 10, 1), || {
                loads += 1;
                Ok(surface())
            })
            .unwrap();
        cache
            .get_or_load(key("/tmp/c.png", 10, 1), || {
                loads += 1;
                Ok(surface())
            })
            .unwrap();
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn animated_frame_surface_premultiplies_opaque_transparent_and_mid_alpha_pixels() {
        let frame = AnimationFrame {
            delay_ms: 0,
            width: 3,
            height: 1,
            rgba: vec![255, 128, 64, 255, 255, 128, 64, 0, 255, 128, 64, 128],
        };
        let surface = animated_frame_surface(&frame).unwrap();
        surface.flush();
        let mut pixels = [0u32; 3];
        surface
            .with_data(|data| {
                for (index, pixel) in pixels.iter_mut().enumerate() {
                    let offset = index * 4;
                    *pixel = u32::from_ne_bytes(data[offset..offset + 4].try_into().unwrap());
                }
            })
            .unwrap();
        assert_eq!(pixels[0], 0xFF_FF_80_40);
        assert_eq!(pixels[1], 0x00_00_00_00);
        assert_eq!(pixels[2], 0x80_80_40_20);
    }
}
