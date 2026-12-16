//! Card path bar state: breadcrumb segments and typed-path edit mode.

use crate::card::header::glyph;
use crate::text_input::TextInput;

/// One breadcrumb segment and the path it navigates to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSegment {
    pub label: String,
    pub target: String,
    pub current: bool,
}

/// Breadcrumb entries including the separator markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathBarItem {
    Segment(PathSegment),
    Separator,
}

/// Build the breadcrumb items for an absolute path.
pub fn path_bar_items(path: &str) -> Vec<PathBarItem> {
    let mut items = Vec::new();
    if path == "/" || path.is_empty() {
        items.push(PathBarItem::Segment(PathSegment {
            label: glyph::HOME.to_string(),
            target: "/".to_string(),
            current: true,
        }));
        return items;
    }
    items.push(PathBarItem::Segment(PathSegment {
        label: glyph::HOME.to_string(),
        target: "/".to_string(),
        current: false,
    }));
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let mut target = String::new();
    for (index, part) in parts.iter().enumerate() {
        target.push('/');
        target.push_str(part);
        items.push(PathBarItem::Separator);
        items.push(PathBarItem::Segment(PathSegment {
            label: (*part).to_string(),
            target: target.clone(),
            current: index + 1 == parts.len(),
        }));
    }
    items
}

/// Breadcrumb/edit-mode state for a card window.
#[derive(Debug, Clone, PartialEq)]
pub struct PathBarState {
    path: String,
    editing: bool,
    input: TextInput,
}

impl Default for PathBarState {
    fn default() -> Self {
        Self::new()
    }
}

impl PathBarState {
    pub fn new() -> Self {
        Self {
            path: "/".to_string(),
            editing: false,
            input: TextInput::new(),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn is_editing(&self) -> bool {
        self.editing
    }

    pub fn input(&self) -> &TextInput {
        &self.input
    }

    pub fn input_mut(&mut self) -> &mut TextInput {
        &mut self.input
    }

    pub fn items(&self) -> Vec<PathBarItem> {
        path_bar_items(&self.path)
    }

    /// Update the displayed path; an active edit keeps its text and picks the
    /// new path up when it ends.
    pub fn set_path(&mut self, path: impl Into<String>) {
        self.path = path.into();
    }

    /// Enter edit mode with the current path selected for replacement.
    pub fn begin_edit(&mut self) {
        self.input.set_text(self.path.clone());
        self.input.select_all();
        self.editing = true;
    }

    /// Leave edit mode and restore the breadcrumbs.
    pub fn end_edit(&mut self) {
        self.editing = false;
        self.input.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_cover_root_and_nested_paths() {
        let root = path_bar_items("/");
        assert_eq!(
            root,
            vec![PathBarItem::Segment(PathSegment {
                label: glyph::HOME.to_string(),
                target: "/".to_string(),
                current: true,
            })]
        );
        let nested = path_bar_items("/home/tester/docs");
        assert_eq!(nested.len(), 7);
        match &nested[2] {
            PathBarItem::Segment(segment) => {
                assert_eq!(segment.label, "home");
                assert_eq!(segment.target, "/home");
                assert!(!segment.current);
            }
            other => panic!("expected segment, got {other:?}"),
        }
        match &nested[6] {
            PathBarItem::Segment(segment) => {
                assert_eq!(segment.label, "docs");
                assert_eq!(segment.target, "/home/tester/docs");
                assert!(segment.current);
            }
            other => panic!("expected segment, got {other:?}"),
        }
    }

    #[test]
    fn edit_mode_prefills_the_path_and_returns_to_breadcrumbs() {
        let mut bar = PathBarState::new();
        bar.set_path("/home/tester");
        bar.begin_edit();
        assert!(bar.is_editing());
        assert_eq!(bar.input().text(), "/home/tester");
        assert_eq!(bar.input().selection(), Some((0, 12)));
        bar.input_mut().set_text("/tmp");
        bar.end_edit();
        assert!(!bar.is_editing());
        assert!(bar.input().text().is_empty());
        assert_eq!(bar.path(), "/home/tester");
    }
}
