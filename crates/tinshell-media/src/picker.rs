//! Shared portal OpenFile request used by the media file-picker footer.

use tinshell_services::portal::{FileFilter, FileFilterRule, OpenFileRequest};

/// Filters offered by the media file chooser.
pub fn media_filters() -> Vec<FileFilter> {
    vec![FileFilter {
        name: "Media".to_string(),
        rules: vec![
            FileFilterRule::Mime("image/*".to_string()),
            FileFilterRule::Mime("audio/*".to_string()),
            FileFilterRule::Mime("video/*".to_string()),
        ],
    }]
}

/// Single-file OpenFile request for the media footer chooser.
pub fn media_open_request() -> OpenFileRequest {
    // The media window is a Wayland XDG toplevel without an xdg-foreign
    // export handle, so the portal call carries no parent window id.
    OpenFileRequest::new("", "Open media", media_filters())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_filter_lists_mime_wildcards() {
        let filters = media_filters();
        assert_eq!(filters.len(), 1);
        assert_eq!(filters[0].name, "Media");
        let patterns: Vec<&str> = filters[0]
            .rules
            .iter()
            .map(|rule| match rule {
                FileFilterRule::Mime(pattern) => pattern.as_str(),
                FileFilterRule::Glob(pattern) => pattern.as_str(),
            })
            .collect();
        assert_eq!(patterns, vec!["image/*", "audio/*", "video/*"]);
        assert!(
            filters[0]
                .rules
                .iter()
                .all(|rule| matches!(rule, FileFilterRule::Mime(_)))
        );
    }
}
