//! Note window descriptor helpers.

use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

/// One note window's file and configured map size.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteWindowSpec {
    pub path: String,
    pub width: f64,
    pub height: f64,
}

impl NoteWindowSpec {
    pub fn new(path: impl Into<String>, width: f64, height: f64) -> Self {
        Self {
            path: path.into(),
            width,
            height,
        }
    }

    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        WindowSpec::xdg(
            identity.app_id(WindowAppId::Notes),
            crate::session::map_title(&self.path),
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
    fn window_uses_notes_app_id_and_basename_title() {
        let window = NoteWindowSpec::new("/tmp/ideas.md", 250.0, 250.0);
        let spec = window.window_spec(&WindowIdentity::production());
        match spec.kind {
            WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.notes");
                assert_eq!(title, "ideas");
                assert_eq!(size.resolve(None, None), (250, 250));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
    }
}
