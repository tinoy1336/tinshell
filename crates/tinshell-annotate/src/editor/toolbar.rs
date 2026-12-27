//! Status text, tool selection, undo/redo and recent colours.

use super::*;

impl EditorWindow {
    /// Status bar text for the current state.
    pub fn status_text(&self) -> String {
        if self.loading {
            return "loading".to_string();
        }
        if let Some(error) = &self.error {
            return format!("error: {error}");
        }
        let Some(image) = &self.image else {
            return "no image".to_string();
        };
        let path = self.working_path.as_deref().unwrap_or(&image.path);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let mut parts = vec![
            format!("{}%", (self.status_scale * 100.0).round() as i64),
            name,
        ];
        if self.dirty {
            parts.push("unsaved".to_string());
        }
        if let Some(flash) = &self.flash
            && self
                .flash_until
                .is_none_or(|deadline| Instant::now() < deadline)
        {
            parts.push(flash.clone());
        }
        parts.join("  ·  ")
    }

    /// Segments for the shared status bar: the current file name plus
    /// dimensions, zoom, dirty state and any active flash.
    pub fn status_segments(&self) -> (Option<String>, Vec<String>) {
        let file_name = |path: &Path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned())
        };
        if let Some(error) = &self.error {
            return (Some(format!("error: {error}")), Vec::new());
        }
        if self.loading {
            return match self.source_path.as_deref() {
                Some(path) => (Some(file_name(path)), vec!["loading".to_string()]),
                None => (Some("loading".to_string()), Vec::new()),
            };
        }
        let Some(image) = &self.image else {
            return (Some("no image".to_string()), Vec::new());
        };
        let path = self.working_path.as_deref().unwrap_or(&image.path);
        let mut details = vec![format!("{}%", (self.status_scale * 100.0).round() as i64)];
        if self.dirty {
            details.push("unsaved".to_string());
        }
        if let Some(flash) = &self.flash
            && self
                .flash_until
                .is_none_or(|deadline| Instant::now() < deadline)
        {
            details.push(flash.clone());
        }
        (Some(file_name(path)), details)
    }

    /// Shared file-picker footer layout for the current editor state: file
    /// name first, then zoom and any dirty/flash state segments.
    pub fn status_bar_layout(
        &self,
        width: f64,
        height: f64,
    ) -> tinshell_ui::file_picker_footer::FilePickerFooterLayout {
        let font_family = tinshell_ui::UiStyle::builtin().font_family;
        let (name, details) = self.status_segments();
        let label = name.unwrap_or_default();
        let detail_pairs: Vec<(String, f64)> = details
            .into_iter()
            .map(|text| {
                let text_width = shared_chrome::measure_status_text_cached(&font_family, &text);
                (text, text_width)
            })
            .collect();
        tinshell_ui::file_picker_footer::layout_file_picker_footer(
            width,
            height,
            &font_family,
            &label,
            &detail_pairs,
        )
    }

    /// Rect of the interactive file-name segment in the status bar.
    pub fn status_name_rect(&self, width: f64, height: f64) -> Option<tinshell_draw::Rect> {
        let layout = self.status_bar_layout(width, height);
        (layout.name.width > 0.0).then_some(layout.name)
    }

    pub(super) fn sync_status(&mut self) {
        self.status_scale = self.last_scale;
    }

    /// Set a transient status flash. The caller clears it after the timeout.
    pub fn set_flash(&mut self, text: impl Into<String>) {
        self.flash = Some(text.into());
        self.flash_until =
            Some(Instant::now() + std::time::Duration::from_millis(FLASH_TIMEOUT_MS));
        self.sync_status();
    }

    pub fn clear_flash(&mut self) {
        self.flash = None;
        self.flash_until = None;
        self.sync_status();
    }

    pub fn set_mode(&mut self, mode: ToolMode) {
        if self.loading {
            return;
        }
        self.mode = mode;
        self.touch_session();
    }

    /// Clicking the active tool again deselects it into cursor mode.
    pub(super) fn toggle_tool(&mut self, mode: ToolMode) {
        self.mode = if self.mode == mode {
            ToolMode::Cursor
        } else {
            mode
        };
        self.touch_session();
    }

    pub fn set_colour(&mut self, colour: impl Into<String>) {
        if self.loading {
            return;
        }
        self.colour = colour.into();
        self.touch_session();
    }

    pub fn refresh_recent(&mut self, state: &mut AnnotateState, config: &ConfigStore) {
        self.recent_chips = state.recent_colours(config);
    }

    pub fn undo(&mut self) {
        if self.loading {
            return;
        }
        let Some(entry) = self.history.pop() else {
            return;
        };
        match entry {
            HistoryEntry::Stroke(stroke) => {
                self.strokes.pop();
                self.redo_stack.push(HistoryEntry::Stroke(stroke));
                self.dirty = !self.strokes.is_empty();
            }
            HistoryEntry::Image { before, after } => {
                // Capture the live document so a save made while the step was
                // present survives the redo round trip.
                let current = self.document_snapshot();
                let _ = after;
                self.restore_document_snapshot(&before);
                self.redo_stack.push(HistoryEntry::Image {
                    before,
                    after: Box::new(current),
                });
            }
        }
        self.touch_session();
        self.sync_status();
    }

    pub fn redo(&mut self) {
        if self.loading {
            return;
        }
        let Some(entry) = self.redo_stack.pop() else {
            return;
        };
        match entry {
            HistoryEntry::Stroke(stroke) => {
                self.strokes.push(stroke.clone());
                self.history.push(HistoryEntry::Stroke(stroke));
                self.dirty = true;
            }
            HistoryEntry::Image { before, after } => {
                let current = self.document_snapshot();
                let _ = before;
                self.restore_document_snapshot(&after);
                self.history.push(HistoryEntry::Image {
                    before: Box::new(current),
                    after,
                });
            }
        }
        self.touch_session();
        self.sync_status();
    }

    pub fn clear_all(&mut self) {
        if self.loading || self.strokes.is_empty() {
            return;
        }
        self.reset_history();
        self.dirty = false;
        self.touch_session();
        self.sync_status();
    }
}
