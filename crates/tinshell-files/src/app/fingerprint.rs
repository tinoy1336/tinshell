use super::*;

impl FilesApp {
    /// Hash of everything the browser renderers read. The host compares it
    /// between polls so background listing and state changes present without
    /// redrawing an unchanged window.
    pub fn render_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for window in self.registry.windows() {
            self.hash_window(window, &mut hasher);
        }
        hasher.finish()
    }

    pub(super) fn hash_window(&self, window: &BrowserWindow, hasher: &mut DefaultHasher) {
        self.session.is_sole_tiled(&window.key).hash(hasher);
        hash_window_core(window, hasher);
        hash_window_status(window, hasher);
        hash_window_preview(window, hasher);
    }
}

fn hash_window_core(window: &BrowserWindow, hasher: &mut DefaultHasher) {
    window.id.hash(hasher);
    window.width.to_bits().hash(hasher);
    window.height.to_bits().hash(hasher);
    window.path.hash(hasher);
    window.loading.hash(hasher);
    window.generation.hash(hasher);
    window.error.hash(hasher);
    window.footer_flash.hash(hasher);
    window.caret_pulse.hash(hasher);
    window
        .caret_pulse
        .opacity(window.now_ms)
        .to_bits()
        .hash(hasher);
    window.rows.len().hash(hasher);
    window.selection.hash(hasher);
    window.selection_revision.hash(hasher);
    window.hover_row.hash(hasher);
    window.hover_segment.hash(hasher);
    window
        .hover_column
        .map(|key| match key {
            SortKey::Name => 0u8,
            SortKey::Size => 1,
            SortKey::Modified => 2,
        })
        .hash(hasher);
    window.hover_breadcrumb_menu_row.hash(hasher);
    if let Some(menu) = &window.breadcrumb_menu {
        1u8.hash(hasher);
        menu.arrow_index.hash(hasher);
        menu.parent.hash(hasher);
        menu.scroll_offset.to_bits().hash(hasher);
        menu.horizontal_scroll_offset.to_bits().hash(hasher);
        for entry in &menu.entries {
            entry.label.hash(hasher);
            entry.path.hash(hasher);
            entry.current.hash(hasher);
        }
    } else {
        0u8.hash(hasher);
    }
    window
        .breadcrumb_fade
        .map(|fade| fade.opacity(window.now_ms).to_bits())
        .hash(hasher);
    window
        .closing_breadcrumb_menu
        .as_ref()
        .map(|closing| {
            (
                closing.menu.arrow_index,
                closing.fade.opacity(window.now_ms).to_bits(),
            )
        })
        .hash(hasher);
    window
        .confirm_fade
        .map(|fade| fade.opacity(window.now_ms).to_bits())
        .hash(hasher);
    window
        .closing_confirmation
        .as_ref()
        .map(|closing| closing.fade.opacity(window.now_ms).to_bits())
        .hash(hasher);
}

fn hash_window_status(window: &BrowserWindow, hasher: &mut DefaultHasher) {
    window.hover_status_name.hash(hasher);
    window.column_widths.size.map(f64::to_bits).hash(hasher);
    window.column_widths.modified.map(f64::to_bits).hash(hasher);
    window
        .status_rename
        .as_ref()
        .map(|rename| {
            (
                rename.target_path.as_str(),
                rename.input.text(),
                rename.input.cursor(),
                rename.input.selection(),
            )
        })
        .hash(hasher);
    window
        .drag_ghost
        .as_ref()
        .map(|ghost| {
            (
                ghost.x.to_bits(),
                ghost.y.to_bits(),
                ghost.emoji,
                ghost.count,
            )
        })
        .hash(hasher);
    window
        .pending_confirmation
        .as_ref()
        .map(|pending| {
            (
                pending.popup.title.as_str(),
                pending.popup.body.as_deref(),
                matches!(
                    pending.popup.focus,
                    tinshell_ui::confirm_popup::ConfirmAction::Confirm
                ),
                pending.popup.hovered.map(|action| {
                    matches!(action, tinshell_ui::confirm_popup::ConfirmAction::Confirm)
                }),
                pending.popup.pressed.map(|action| {
                    matches!(action, tinshell_ui::confirm_popup::ConfirmAction::Confirm)
                }),
                match &pending.kind {
                    crate::browser::PendingConfirmationKind::Trash { paths, use_trash } => (
                        0u8,
                        paths.first().map(String::as_str).unwrap_or(""),
                        *use_trash,
                    ),
                    crate::browser::PendingConfirmationKind::RenameOverwrite {
                        source_path,
                        target_path,
                        ..
                    } => (1u8, source_path.as_str(), !target_path.is_empty()),
                    crate::browser::PendingConfirmationKind::PasteOverwrite {
                        sources,
                        dest_dir,
                        ..
                    } => (
                        2u8,
                        sources.first().map(String::as_str).unwrap_or(""),
                        !dest_dir.is_empty(),
                    ),
                    crate::browser::PendingConfirmationKind::DropOverwrite {
                        sources,
                        action,
                        ..
                    } => (
                        3u8,
                        sources.first().map(String::as_str).unwrap_or(""),
                        matches!(action, DropAction::Move),
                    ),
                },
            )
        })
        .hash(hasher);
    window.hover_control.map(BrowserControl::id).hash(hasher);
    window.pressed_control.map(BrowserControl::id).hash(hasher);
}

fn hash_window_preview(window: &BrowserWindow, hasher: &mut DefaultHasher) {
    window
        .swipe_glow
        .map(|direction| match direction {
            SwipeDirection::Back => 0u8,
            SwipeDirection::Forward => 1,
        })
        .hash(hasher);
    window.show_hidden.hash(hasher);
    window.order.ascending.hash(hasher);
    let order_key = match window.order.key {
        SortKey::Name => 0u8,
        SortKey::Size => 1,
        SortKey::Modified => 2,
    };
    order_key.hash(hasher);
    window.policy.dirs_first.hash(hasher);
    window.policy.show_size.hash(hasher);
    window.policy.show_modified.hash(hasher);
    window.scroll.offset.to_bits().hash(hasher);
    window.preview.details_scroll.offset.to_bits().hash(hasher);
    window.listing_scrollbar.opacity().to_bits().hash(hasher);
    window.preview.enabled.hash(hasher);
    window.drop_target.hash(hasher);
    window.drop_pulse_phase().to_bits().hash(hasher);
    let preview_mode = match window.preview.mode {
        PreviewMode::Pane => 0u8,
        PreviewMode::Full => 1,
    };
    preview_mode.hash(hasher);
    window.preview.width.to_bits().hash(hasher);
    window
        .preview
        .current
        .as_ref()
        .map(|entry| &entry.path)
        .hash(hasher);
    window.preview.identity.hash(hasher);
    window.preview.openable.hash(hasher);
    match &window.preview.content {
        crate::preview::PreviewContent::Empty => 0u8.hash(hasher),
        crate::preview::PreviewContent::Loading { frame } => {
            1u8.hash(hasher);
            frame.hash(hasher);
        }
        crate::preview::PreviewContent::Still { .. } => 2u8.hash(hasher),
        crate::preview::PreviewContent::Animated { player, .. } => {
            4u8.hash(hasher);
            player.identity().hash(hasher);
            player.current_index().hash(hasher);
        }
        crate::preview::PreviewContent::Placeholder { .. } => 3u8.hash(hasher),
    }
    window.tooltip.map(BrowserControl::id).hash(hasher);
    window.path_tooltip.hash(hasher);
    window.path_bar.is_editing().hash(hasher);
    window.path_scroll.map(f64::to_bits).hash(hasher);
    window.path_bar.input().text().hash(hasher);
    window.path_bar.input().cursor().hash(hasher);
    window.header_state.hovered.map(|id| id.0).hash(hasher);
    window
        .free_space
        .map(|space| (space.free, space.total))
        .hash(hasher);
}
