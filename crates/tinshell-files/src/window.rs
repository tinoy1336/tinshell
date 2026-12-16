//! Files browser window descriptor helpers.

use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

/// One browser window's configured map size and current directory.
#[derive(Debug, Clone, PartialEq)]
pub struct FilesWindowSpec {
    pub width: f64,
    pub height: f64,
    pub directory: String,
}

impl FilesWindowSpec {
    pub fn new(width: f64, height: f64, directory: impl Into<String>) -> Self {
        Self {
            width,
            height,
            directory: directory.into(),
        }
    }

    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        WindowSpec::xdg(
            identity.app_id(WindowAppId::Files),
            "files",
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
    fn window_uses_files_app_id_and_pinned_size() {
        let window = FilesWindowSpec::new(620.0, 390.0, "~");
        let spec = window.window_spec(&WindowIdentity::production());
        match spec.kind {
            WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.files");
                assert_eq!(title, "files");
                assert_eq!(size.resolve(None, None), (620, 390));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
    }
}
