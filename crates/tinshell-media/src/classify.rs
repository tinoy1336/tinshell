//! Media-kind predicate derived from file extensions.

/// Kind of media a path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    AnimatedImage,
    Audio,
    Video,
    Other,
}

/// Media kind for one path. An unknown extension or a dotfile is `Other`.
pub fn media_kind(path: &str) -> MediaKind {
    let name = path.rsplit('/').next().unwrap_or(path);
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

/// True when the path names an image a still consumer can render. Animated
/// images count because their first frame renders as a still.
pub fn is_still_image(path: &str) -> bool {
    matches!(
        media_kind(path),
        MediaKind::Image | MediaKind::AnimatedImage
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_map_to_media_kinds() {
        assert_eq!(media_kind("/tmp/photo.PNG"), MediaKind::Image);
        assert_eq!(media_kind("/tmp/loop.webp"), MediaKind::AnimatedImage);
        assert_eq!(media_kind("/tmp/song.flac"), MediaKind::Audio);
        assert_eq!(media_kind("/tmp/clip.mkv"), MediaKind::Video);
        assert_eq!(media_kind("/tmp/notes.md"), MediaKind::Other);
        assert_eq!(media_kind("/tmp/.bashrc"), MediaKind::Other);
        assert_eq!(media_kind("plain"), MediaKind::Other);
        assert!(is_still_image("/tmp/shot.jpeg"));
        assert!(is_still_image("/tmp/anim.gif"));
        assert!(!is_still_image("/tmp/song.mp3"));
    }
}
