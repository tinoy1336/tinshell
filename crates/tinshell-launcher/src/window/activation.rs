use super::*;

impl LauncherWindow {
    /// Activate one result row.
    pub fn activate_index(&mut self, index: usize, ctx: &SourceContext<'_>) -> Option<Activation> {
        let row = self.results.get(index)?.clone();
        if !row.emoji_entries.is_empty() {
            if self.selected != index {
                self.selected = index;
                return Some(Activation {
                    action: RowAction::Emoji,
                    hide: false,
                    selected: self.selected,
                    count: self.results.len(),
                    ran: true,
                });
            }
            self.emoji_confirm();
            return Some(Activation {
                action: RowAction::Emoji,
                hide: !self.visible,
                selected: self.selected,
                count: self.results.len(),
                ran: true,
            });
        }
        let action = row.action.clone();
        match action.clone() {
            RowAction::Refuse => {
                self.last_activation = Some(Activation {
                    action,
                    hide: false,
                    selected: index,
                    count: self.results.len(),
                    ran: true,
                });
                self.last_activation.clone()
            }
            RowAction::Preview => Some(Activation {
                action,
                hide: false,
                selected: index,
                count: self.results.len(),
                ran: false,
            }),
            RowAction::ApplyBang(prefix) => {
                let next = splice_bang_token(self.input.text(), &prefix);
                self.set_query(&next, ctx);
                Some(Activation {
                    action,
                    hide: false,
                    selected: self.selected,
                    count: self.results.len(),
                    ran: true,
                })
            }
            RowAction::SetQuery(query) => {
                self.set_query(&query, ctx);
                Some(Activation {
                    action,
                    hide: false,
                    selected: self.selected,
                    count: self.results.len(),
                    ran: true,
                })
            }
            RowAction::CommitQuery(query) => self.commit_recent_query(&query, ctx),
            RowAction::Copy(_) => {
                if let Some(query) = self.activation_query(&row, ctx) {
                    self.record_activation_history(&query);
                }
                self.hide();
                Some(Activation {
                    action,
                    hide: true,
                    selected: index,
                    count: self.results.len(),
                    ran: true,
                })
            }
            RowAction::Open(_)
            | RowAction::Launch { .. }
            | RowAction::Spawn(_)
            | RowAction::CreateOpen { .. } => {
                if let Some(query) = self.activation_query(&row, ctx) {
                    self.record_activation_history(&query);
                }
                self.hide();
                let activation = Activation {
                    action,
                    hide: true,
                    selected: index,
                    count: self.results.len(),
                    ran: true,
                };
                self.last_activation = Some(activation.clone());
                Some(activation)
            }
            RowAction::Emoji => None,
        }
    }

    pub(super) fn commit_recent_query(
        &mut self,
        query: &str,
        ctx: &SourceContext<'_>,
    ) -> Option<Activation> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        let mut probe = Combiner::new();
        let batch = probe.query_did_change(query, ctx);
        let executable = batch
            .results
            .first()
            .is_some_and(|row| row_executes(&row.action));
        if !executable {
            self.set_query(query, ctx);
            return Some(Activation {
                action: RowAction::SetQuery(query.to_string()),
                hide: false,
                selected: self.selected,
                count: self.results.len(),
                ran: true,
            });
        }
        self.recent_commit_snapshot = Some(RecentCommitSnapshot {
            query: query.to_string(),
            input_text: self.input.text().to_string(),
            cursor: self.input.cursor(),
            selection: self.input.selection(),
            selection_start: self.selection_start,
            selection_end: self.selection_end,
            results: self.results.clone(),
            selected: self.selected,
            noninteractive_deadline_ms: self.noninteractive_deadline_ms,
        });
        self.set_query(query, ctx);
        if self
            .results
            .first()
            .is_some_and(|row| row_executes(&row.action))
        {
            self.recent_commit_snapshot = None;
            return self.activate_index(0, ctx);
        }
        self.restore_recent_commit_snapshot(ctx);
        Some(Activation {
            action: RowAction::Refuse,
            hide: false,
            selected: self.selected,
            count: self.results.len(),
            ran: false,
        })
    }

    pub fn clear_recent_commit_snapshot(&mut self) {
        self.recent_commit_snapshot = None;
    }

    pub fn restore_recent_commit_snapshot(&mut self, ctx: &SourceContext<'_>) {
        let Some(snapshot) = self.recent_commit_snapshot.take() else {
            return;
        };
        if self.input.text().trim() != snapshot.query {
            return;
        }
        self.set_query(&snapshot.input_text, ctx);
        self.results = snapshot.results;
        self.selected = if self.results.is_empty() {
            0
        } else {
            snapshot.selected.min(self.results.len() - 1)
        };
        let max_cursor = snapshot.input_text.chars().count();
        self.input.set_cursor(snapshot.cursor.min(max_cursor));
        if let Some((start, end)) = snapshot.selection {
            self.input.set_selection(start, end);
        } else {
            self.input.clear_selection();
        }
        self.selection_start = snapshot.selection_start;
        self.selection_end = snapshot.selection_end;
        self.noninteractive_deadline_ms = snapshot.noninteractive_deadline_ms;
    }

    pub(super) fn recent_query_for_row(
        &self,
        row: &LauncherRow,
        ctx: &SourceContext<'_>,
    ) -> Option<String> {
        if let RowAction::CommitQuery(query) = &row.action {
            let query = query.trim();
            return (!query.is_empty()).then(|| query.to_string());
        }
        self.history.iter().find_map(|entry| {
            let candidate = entry.trim();
            (!candidate.is_empty()
                && ctx
                    .apps
                    .search(candidate)
                    .into_iter()
                    .next()
                    .is_some_and(|app| app.id == row.id))
            .then(|| candidate.to_string())
        })
    }

    pub(super) fn activation_query(
        &self,
        row: &LauncherRow,
        ctx: &SourceContext<'_>,
    ) -> Option<String> {
        let input = self.input.text();
        let trimmed = input.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
        if let Some(query) = self.recent_query_for_row(row, ctx) {
            return Some(query);
        }
        let current = self.combiner.query().trim();
        (!current.is_empty()).then(|| current.to_string())
    }

    /// Commit the final settled executable query of a visible non-interactive
    /// chain, replacing an earlier provisional endpoint from the same chain.
    pub fn commit_noninteractive_async(&mut self, query: &str) {
        if !self.visible {
            return;
        }
        let query = query.trim();
        if query.is_empty() || self.input.text().trim() != query {
            return;
        }
        if !rows_settle_history(&self.results) {
            return;
        }
        self.noninteractive_deadline_ms = None;
        self.record_noninteractive_history(query);
    }

    pub(super) fn record_activation_history(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        self.noninteractive_deadline_ms = None;
        self.suppress_noninteractive_hide = true;
        if let Some(previous) = self.provisional_history.take()
            && previous != query
        {
            self.history.retain(|entry| entry.trim() != previous);
        }
        self.record_history_entry(query);
    }

    pub(super) fn record_noninteractive_history(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        if let Some(previous) = self.provisional_history.take() {
            if previous == query {
                self.provisional_history = Some(query.to_string());
                return;
            }
            self.history.retain(|entry| entry.trim() != previous);
        }
        let existed = self.history.iter().any(|entry| entry.trim() == query);
        self.record_history_entry(query);
        if !existed {
            self.provisional_history = Some(query.to_string());
        }
    }

    pub(super) fn record_history_entry(&mut self, query: &str) {
        let query = query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let before = self.history.clone();
        self.history.retain(|entry| entry.trim() != query);
        self.history.insert(0, query.clone());
        if self.history.len() > crate::state::HISTORY_LIMIT {
            self.history.truncate(crate::state::HISTORY_LIMIT);
        }
        if self.history != before {
            self.pending_history.push(query);
        }
    }

    /// Drain newly recorded queries for persistence.
    pub fn take_pending_history(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_history)
    }
}
