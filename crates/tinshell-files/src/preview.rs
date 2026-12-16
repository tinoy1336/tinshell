//! Per-window preview pane state. The shared preview preference lives in the
//! `media-preview` state store; this type holds only what one window shows.

/// Toggle and selection state for one browser window's preview pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewPaneState {
    pub enabled: bool,
    pub item: Option<String>,
}

impl PreviewPaneState {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            item: None,
        }
    }

    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.item = None;
        }
    }

    pub fn select(&mut self, path: Option<String>) {
        self.item = path;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_off_clears_the_previewed_item() {
        let mut preview = PreviewPaneState::new(false);
        preview.toggle();
        assert!(preview.enabled);
        preview.select(Some("/tmp/a.txt".into()));
        assert_eq!(preview.item.as_deref(), Some("/tmp/a.txt"));
        preview.toggle();
        assert!(!preview.enabled);
        assert_eq!(preview.item, None);
    }
}
