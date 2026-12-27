use super::*;

impl BrowserWindow {
    pub fn selected(&self) -> Option<&DirEntry> {
        self.selection.and_then(|index| self.rows.get(index))
    }

    pub fn selected_path(&self) -> Option<&str> {
        self.selected().map(|entry| entry.path.as_str())
    }

    /// True when `index` is part of the current selection.
    pub fn is_row_selected(&self, index: usize) -> bool {
        let Some(entry) = self.rows.get(index) else {
            return false;
        };
        if self.selection == Some(index) {
            return true;
        }
        let Some(primary) = self.selected_path() else {
            return false;
        };
        self.multi_selection_for(primary) && self.picked.contains(&entry.path)
    }

    pub(super) fn multi_selection_for(&self, primary: &str) -> bool {
        self.picked.len() > 1 || (self.picked.len() == 1 && self.picked.contains(primary))
    }

    /// Selected entries in listing order.
    pub fn selected_entries(&self) -> Vec<&DirEntry> {
        let Some(primary) = self.selected_path() else {
            return Vec::new();
        };
        if !self.multi_selection_for(primary) {
            return self.selected().into_iter().collect();
        }
        self.rows
            .iter()
            .enumerate()
            .filter(|(index, entry)| {
                self.selection == Some(*index) || self.picked.contains(&entry.path)
            })
            .map(|(_, entry)| entry)
            .collect()
    }

    /// Select every visible row, keeping the current row as primary when set.
    pub fn select_all(&mut self) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let primary = self
            .selection
            .filter(|index| *index < self.rows.len())
            .unwrap_or(0);
        self.picked = self.rows.iter().map(|entry| entry.path.clone()).collect();
        self.selection = Some(primary);
        self.selection_anchor = Some(self.rows[primary].path.clone());
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.scroll.ensure_visible(primary, ROW_HEIGHT);
        self.follow_preview();
        self.update_status();
        true
    }

    /// Select one row by index and move the preview to it.
    pub fn select(&mut self, index: Option<usize>) {
        let next = index.and_then(|candidate| {
            if self.rows.is_empty() {
                None
            } else {
                Some(candidate.min(self.rows.len() - 1))
            }
        });
        self.selection = next;
        self.picked.clear();
        self.selection_anchor = None;
        if let Some(entry) = next.and_then(|index| self.rows.get(index)) {
            self.picked.insert(entry.path.clone());
            self.selection_anchor = Some(entry.path.clone());
        }
        self.selection_revision = self.selection_revision.wrapping_add(1);
        if let Some(index) = next {
            self.scroll.ensure_visible(index, ROW_HEIGHT);
        }
        self.follow_preview();
        self.update_status();
    }

    /// Extend the selection from its anchor to `index`.
    pub fn extend_selection_to(&mut self, index: usize) {
        if self.rows.is_empty() {
            return;
        }
        let target = index.min(self.rows.len() - 1);
        let anchor = self
            .selection_anchor
            .as_deref()
            .and_then(|path| self.rows.iter().position(|entry| entry.path == path))
            .or(self.selection)
            .unwrap_or(target);
        let (low, high) = if anchor <= target {
            (anchor, target)
        } else {
            (target, anchor)
        };
        if self.selection_anchor.is_none() {
            self.selection_anchor = self.rows.get(anchor).map(|entry| entry.path.clone());
        }
        self.picked = self.rows[low..=high]
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        self.selection = Some(target);
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.scroll.ensure_visible(target, ROW_HEIGHT);
        self.follow_preview();
        self.update_status();
    }

    pub fn click_row(&mut self, index: usize) {
        self.select(Some(index));
    }

    /// Toggle one row in the picked set for Ctrl-click selection.
    pub fn toggle_row(&mut self, index: usize) -> bool {
        let Some(path) = self.rows.get(index).map(|entry| entry.path.clone()) else {
            return false;
        };
        if self.is_row_selected(index) {
            self.picked.remove(&path);
            let was_anchor = self.selection_anchor.as_deref() == Some(path.as_str());
            if self.selection == Some(index) {
                self.selection = self
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(row, entry)| *row != index && self.picked.contains(&entry.path))
                    .min_by_key(|(row, _)| row.abs_diff(index))
                    .map(|(row, _)| row);
            }
            if self.picked.is_empty() {
                self.selection = None;
                self.selection_anchor = None;
            } else if was_anchor
                || self
                    .selection_anchor
                    .as_deref()
                    .is_some_and(|anchor| !self.picked.contains(anchor))
            {
                self.selection_anchor = self
                    .selection
                    .and_then(|row| self.rows.get(row))
                    .map(|entry| entry.path.clone());
            }
        } else {
            self.picked.insert(path.clone());
            self.selection = Some(index);
            self.selection_anchor = Some(path);
            self.scroll.ensure_visible(index, ROW_HEIGHT);
        }
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.follow_preview();
        self.update_status();
        true
    }

    /// Step selection by `delta`, clamped to the rows.
    pub fn step_selection(&mut self, delta: isize) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let current = self.selection.unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, self.rows.len() as isize - 1);
        self.select(Some(next as usize));
        true
    }

    /// Extend selection by `delta`, keeping the selection anchor fixed.
    pub fn step_selection_extend(&mut self, delta: isize) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let current = self.selection.unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, self.rows.len() as isize - 1);
        self.extend_selection_to(next as usize);
        true
    }

    /// Enter on the selected row.
    pub fn open_selected(&mut self, hub: &ListingHub) -> Option<RowAction> {
        let entry = self.selected()?.clone();
        self.open_entry(&entry, hub)
    }

    /// Activate one row: directories navigate, other rows return a launch action.
    pub fn open_entry(&mut self, entry: &DirEntry, hub: &ListingHub) -> Option<RowAction> {
        let action = row_action(entry);
        if let RowAction::Navigate(target) = &action {
            self.navigate(target, hub);
            return None;
        }
        Some(action)
    }

    /// Activate a row by index.
    pub fn activate_row(&mut self, index: usize, hub: &ListingHub) -> Option<RowAction> {
        self.select(Some(index));
        self.open_selected(hub)
    }

    /// Sort by one column; a second click inverts the direction.
    pub fn sort_by_column(&mut self, key: SortKey) {
        if !self.policy.visible_columns().contains(&key) {
            return;
        }
        if self.order.key == key {
            self.order.ascending = !self.order.ascending;
        } else {
            self.order = SortOrder {
                key,
                ascending: true,
            };
        }
        self.rerender();
    }

    pub fn toggle_preview(&mut self, store: &mut PreviewStore) {
        self.preview_session.toggle(store);
        self.preview_settings = store.settings();
        self.sync_preview_layout();
        self.follow_preview();
    }

    pub fn set_error(&mut self, message: Option<String>) {
        self.error = message.clone();
        if let Some(message) = message {
            self.footer_flash.set_error(message);
        } else if self.footer_flash.kind() == Some(tinshell_ui::FooterMessageKind::Error) {
            self.footer_flash.clear();
        }
        self.update_status();
    }

    pub(crate) fn selected_count(&self) -> usize {
        let Some(primary) = self.selected_path() else {
            return 0;
        };
        if !self.multi_selection_for(primary) {
            return 1;
        }
        self.picked.len() + usize::from(!self.picked.contains(primary))
    }

    /// Selected entry's display label shown at the start of the status bar.
    pub fn status_name_label(&self) -> Option<String> {
        if self.error.is_some() {
            return None;
        }
        let count = self.selected_count();
        if count > 1 {
            return Some(format!("{count} selected"));
        }
        let selected = self.selected()?;
        let mut label = selected.display_name.clone();
        if selected.is_dir {
            label.push('/');
        }
        Some(label)
    }

    /// Count and free-space part of the status line.
    pub fn status_counts_text(&self) -> String {
        let mut parts = vec![format!(
            "{} item{}",
            self.rows.len(),
            if self.rows.len() == 1 { "" } else { "s" }
        )];
        if let Some(space) = self.free_space
            && space.total > 0
        {
            parts.push(format!("{} free", crate::fs::format_bytes(space.free)));
        }
        parts.join(STATUS_SEPARATOR)
    }

    /// Status line text: error, or selection, count and free space.
    pub fn status_text(&self) -> String {
        let base = if self.error.is_some() {
            String::new()
        } else {
            match self.status_name_label() {
                Some(name) => format!("{name}{STATUS_SEPARATOR}{}", self.status_counts_text()),
                None => self.status_counts_text(),
            }
        };
        self.footer_flash
            .format_status(&base, self.now_ms, STATUS_SEPARATOR)
    }
}
