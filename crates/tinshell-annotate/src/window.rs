//! Annotation editor window descriptor helpers.

use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

/// One editor window's image path and configured map size.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotateWindowSpec {
    pub image_path: String,
    pub width: f64,
    pub height: f64,
}

impl AnnotateWindowSpec {
    pub fn new(image_path: impl Into<String>, width: f64, height: f64) -> Self {
        Self {
            image_path: image_path.into(),
            width,
            height,
        }
    }

    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        WindowSpec::xdg(
            identity.app_id(WindowAppId::Annotate),
            "annotate",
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
    fn window_uses_annotate_app_id_and_pinned_size() {
        let window = AnnotateWindowSpec::new("/tmp/shot.png", 630.0, 450.0);
        let spec = window.window_spec(&WindowIdentity::production());
        match spec.kind {
            WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.annotate");
                assert_eq!(title, "annotate");
                assert_eq!(size.resolve(None, None), (630, 450));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
    }
}
