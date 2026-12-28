//! History, context menu, clipboard and insertion edits.

use super::*;

impl NoteEditor {
    pub fn history(&self) -> &NoteHistory {
        &self.history
    }

    pub fn history_writable(&self) -> bool {
        self.history_writable
    }

    pub fn is_torn(&self) -> bool {
        self.torn
    }

    pub fn is_restoring(&self) -> bool {
        self.restoring
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn blink_origin_ms(&self) -> u64 {
        self.blink_origin_ms
    }

    pub fn reset_blink(&mut self, now_ms: u64) {
        self.blink_origin_ms = now_ms;
    }

    /// Earliest cursor-blink frame deadline while focused without selection.
    pub fn blink_deadline(&self, now_ms: u64) -> Option<u64> {
        if self.torn
            || self.loading
            || !self.focused
            || self.restoring
            || self.buffer.selection().is_some()
        {
            return None;
        }
        tinshell_draw::caret::next_deadline(now_ms, self.blink_origin_ms)
    }

    pub fn context_menu(&self) -> Option<&NoteContextMenu> {
        self.context_menu.as_ref()
    }

    pub fn context_menu_mut(&mut self) -> Option<&mut NoteContextMenu> {
        self.context_menu.as_mut()
    }

    pub fn context_menu_frost(
        &self,
    ) -> &std::cell::RefCell<Option<tinshell_ui::PopupSurfaceCache>> {
        &self.context_menu_frost
    }

    /// Start the closing fade for the context menu.
    pub fn close_context_menu(&mut self, now_ms: u64) {
        if let Some(menu) = &mut self.context_menu {
            menu.dismiss(now_ms);
        }
    }

    /// Earliest frame deadline while the context menu fade is active.
    pub fn context_menu_deadline(&self, now_ms: u64) -> Option<u64> {
        self.context_menu
            .as_ref()
            .and_then(|menu| menu.deadline(now_ms))
    }

    /// Build the context menu geometry for the current window size.
    pub fn context_menu_layout(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> Option<crate::context_menu::NoteContextMenuLayout> {
        self.context_menu
            .as_ref()
            .map(|state| state.layout(tinshell_draw::Rect::new(0.0, 0.0, width, height), style))
    }

    /// Open the edit context menu at a pointer point.
    pub fn open_context_menu(&mut self, x: f64, y: f64, can_paste: bool, now_ms: u64) {
        if self.torn {
            return;
        }
        let has_selection = self.buffer.selection().is_some();
        let has_text = !self.buffer.text().is_empty();
        let capabilities =
            tinshell_ui::TextEditCapabilities::from_text(has_selection, has_text, true, can_paste);
        *self.context_menu_frost.borrow_mut() = None;
        self.context_menu = Some(NoteContextMenu::new(
            tinshell_draw::Point::new(x, y),
            capabilities,
            now_ms,
        ));
    }

    /// Selected text as a plain string.
    pub fn selected_text(&self) -> Option<String> {
        self.buffer.selected_text()
    }

    /// Cut the current selection and record the edit.
    pub fn cut_selection(&mut self, now_ms: u64) -> Option<String> {
        if self.torn {
            return None;
        }
        let (start, end) = self.buffer.selection()?;
        let text = self.buffer.cut_selection()?;
        self.on_user_edit_with_edit(
            now_ms,
            Some(crate::render::NoteEdit {
                start_char: start,
                removed_chars: end.saturating_sub(start),
                inserted_chars: 0,
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        Some(text)
    }

    /// Delete the current selection and record the edit.
    pub fn delete_selection(&mut self, now_ms: u64) -> bool {
        if self.torn {
            return false;
        }
        if let Some((start, end)) = self.buffer.selection()
            && images::image_for_selection(Path::new(&self.path), self.buffer.text(), (start, end))
                .is_some()
        {
            return self.delete_image_range(start, end, now_ms);
        }
        let selection = self.buffer.selection();
        if !self.buffer.delete_selection() {
            return false;
        }
        let edit = selection.map(|(start, end)| crate::render::NoteEdit {
            start_char: start,
            removed_chars: end.saturating_sub(start),
            inserted_chars: 0,
        });
        self.on_user_edit_with_edit(now_ms, edit);
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        true
    }

    pub(super) fn delete_image_range(&mut self, start: usize, end: usize, now_ms: u64) -> bool {
        if self.torn {
            return false;
        }
        let (remove_start, remove_end) =
            images::image_removal_range(self.buffer.text(), start, end);
        if remove_end <= remove_start {
            return false;
        }
        self.buffer.select_range(remove_start, remove_end);
        if !self.buffer.delete_selection() {
            return false;
        }
        self.on_user_edit_with_edit(
            now_ms,
            Some(crate::render::NoteEdit {
                start_char: remove_start,
                removed_chars: remove_end - remove_start,
                inserted_chars: 0,
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        true
    }

    /// Exact image block currently selected by the buffer.
    pub fn selected_image_for_copy(&self) -> Option<ClipboardImage> {
        let selection = self.buffer.selection()?;
        images::image_for_selection(Path::new(&self.path), self.buffer.text(), selection)
    }

    /// Resolved asset path when the buffer selects one exact image block.
    pub fn selected_image_path_for_drag(&self) -> Option<std::path::PathBuf> {
        let selection = self.buffer.selection()?;
        images::image_path_for_selection(Path::new(&self.path), self.buffer.text(), selection)
    }

    /// Insert clipboard text at the caret and record the edit.
    pub fn paste_text(&mut self, text: &str, now_ms: u64) -> bool {
        if self.torn || self.loading || text.is_empty() {
            return false;
        }
        let selection = self.buffer.selection();
        let start = selection
            .map(|(start, _)| start)
            .unwrap_or_else(|| self.buffer.cursor());
        let removed = selection
            .map(|(start, end)| end.saturating_sub(start))
            .unwrap_or(0);
        self.buffer.insert_str(text);
        self.on_user_edit_with_edit(
            now_ms,
            Some(crate::render::NoteEdit {
                start_char: start,
                removed_chars: removed,
                inserted_chars: text.chars().count(),
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        true
    }

    /// Save clipboard image bytes in the note sidecar and insert a block image
    /// markdown line at the caret.
    pub fn paste_image(&mut self, image: &ClipboardImage, now_ms: u64) -> bool {
        if self.torn || self.loading {
            return false;
        }
        let asset = match images::save_image_asset(Path::new(&self.path), &image.bytes) {
            Ok(asset) => asset,
            Err(error) => {
                eprintln!("tinshell-notes: image paste rejected: {error}");
                return false;
            }
        };
        let markdown = images::image_markdown("image", &asset.relative_link);
        self.insert_image_block(&markdown, now_ms)
    }

    pub(super) fn insert_image_block(&mut self, markdown: &str, now_ms: u64) -> bool {
        if self.torn || markdown.is_empty() {
            return false;
        }
        let chars: Vec<char> = self.buffer.text().chars().collect();
        let (start, end) = self
            .buffer
            .selection()
            .unwrap_or((self.buffer.cursor(), self.buffer.cursor()));
        let start = start.min(chars.len());
        let end = end.min(chars.len()).max(start);
        let before_text: String = chars[..start].iter().collect();
        let after_text: String = chars[end..].iter().collect();
        let mut insertion = String::new();
        if !before_text.is_empty() && !before_text.ends_with('\n') {
            insertion.push('\n');
        }
        let prefix_chars = insertion.chars().count();
        insertion.push_str(markdown);
        if !after_text.starts_with('\n') {
            insertion.push('\n');
        }
        if self.buffer.splice(start, end, &insertion).is_none() {
            return false;
        }
        let cursor =
            (start + prefix_chars + markdown.chars().count() + 1).min(self.buffer.char_count());
        self.buffer.set_cursor(cursor);
        self.on_user_edit_with_edit(
            now_ms,
            Some(crate::render::NoteEdit {
                start_char: start,
                removed_chars: end.saturating_sub(start),
                inserted_chars: insertion.chars().count(),
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        true
    }

    /// Select the whole buffer.
    pub fn select_all_text(&mut self) {
        self.buffer.select_all();
    }
}
