//! Annotated export path helpers.

use std::path::{Path, PathBuf};

/// Append `suffix` to the source file's stem and use the `.png` extension.
pub fn export_path(source: &Path, suffix: &str) -> PathBuf {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = format!("{stem}{suffix}.png");
    match source.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_path_replaces_extension_with_annotated_png() {
        assert_eq!(
            export_path(Path::new("/tmp/shot.jpg"), "-annotated"),
            PathBuf::from("/tmp/shot-annotated.png")
        );
        assert_eq!(
            export_path(Path::new("capture.png"), "-annotated"),
            PathBuf::from("capture-annotated.png")
        );
        assert_eq!(
            export_path(Path::new("/tmp/photo.v2.webp"), "-x"),
            PathBuf::from("/tmp/photo.v2-x.png")
        );
    }
}
