//! Media window kinds, titles and descriptors.

use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

/// Mode a media window switches to from the loaded file's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaWindowMode {
    Viewer,
    Transport,
}

/// Window title stem for the first media window and numbered later ones.
pub const MEDIA_TITLE_STEM: &str = "media";

/// Window title for a new window when `existing` windows are already open.
/// The first window is `media`; later windows are `media-2`, `media-3`, ...
pub fn window_title(existing: usize) -> String {
    if existing == 0 {
        MEDIA_TITLE_STEM.to_string()
    } else {
        format!("{MEDIA_TITLE_STEM}-{}", existing + 1)
    }
}

/// One media window's index, configured map size and mode.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaWindowSpec {
    pub index: usize,
    pub width: f64,
    pub height: f64,
    pub mode: MediaWindowMode,
    pub path: Option<String>,
}

impl MediaWindowSpec {
    pub fn new(index: usize, width: f64, height: f64) -> Self {
        Self {
            index,
            width,
            height,
            mode: MediaWindowMode::Viewer,
            path: None,
        }
    }

    pub fn title(&self) -> String {
        window_title(self.index)
    }

    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        WindowSpec::xdg(
            identity.app_id(WindowAppId::Media),
            self.title(),
            WindowSizeRules::pinned(
                self.width.round().max(1.0) as u32,
                self.height.round().max(1.0) as u32,
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_window::WindowKind;

    #[test]
    fn titles_cascade_by_window_index() {
        assert_eq!(window_title(0), "media");
        assert_eq!(window_title(1), "media-2");
        assert_eq!(window_title(4), "media-5");
    }

    #[test]
    fn window_uses_media_app_id_and_pinned_size() {
        let window = MediaWindowSpec::new(0, 670.0, 380.0);
        let spec = window.window_spec(&WindowIdentity::production());
        match spec.kind {
            WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.media");
                assert_eq!(title, "media");
                assert_eq!(size.resolve(None, None), (670, 380));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
    }
}
