//! Chooser dialog state: navigation, listing, selection, filters, save names,
//! overwrite guards and the once-only response.

use std::collections::BTreeSet;
use std::path::Path;

use tinshell_paths::Paths;
use tinshell_ui::confirm_popup::ConfirmPopupLayout;
use tinshell_ui::file_browser::ColumnWidths;
use tinshell_ui::footer_flash::FooterFlash;
use tinshell_ui::path_navigator::{
    BreadcrumbPopupLayout, BreadcrumbPopupMenu, ClosingBreadcrumbPopup,
    breadcrumb_popup_deadline_ms, breadcrumb_popup_interactive, closing_breadcrumb_popup,
    open_breadcrumb_popup_for_path, reveal_breadcrumb_popup_current, route_breadcrumb_popup_key,
    tick_breadcrumb_popup_fade,
};
use tinshell_ui::text_input::TextInput;
use tinshell_ui::{Key, Modifiers, PopupFade, TextCaretPulse};

use crate::chooser::{ChooserMode, ChooserOptions};
use crate::config::PortalSettings;
use crate::fs::{
    DirEntry, Place, SortKey, SortOrder, absolute_path, basename, build_places, check_dir, dirname,
    guess_mime, join, list_dir, path_to_uri, sort_entries,
};
use crate::preview::PortalPreview;
use tinshell_services::media_preview::{
    PREVIEW_MIN_WIDTH, PreviewSession, PreviewSettings, PreviewStore, divider_drag,
};

/// A modal alert or overwrite confirmation.
#[derive(Debug, Clone, PartialEq)]
pub enum Modal {
    ConfirmOverwrite {
        target: String,
        detail: String,
        pending: PendingAccept,
    },
}

/// What accepting the overwrite confirmation will submit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingAccept {
    Save,
    SaveMany,
}

/// Field that currently owns typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    List,
    Name,
    Path,
}

/// The once-only response of one dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChooserResponse {
    pub code: u32,
    pub uris: Vec<String>,
}

/// What a key press did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOutcome {
    Handled,
    Ignored,
}

/// Portal modal retained while its close fade finishes.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosingPortalModal {
    pub modal: Modal,
    pub layout: ConfirmPopupLayout,
    pub fade: PopupFade,
}

/// State of one FileChooser dialog window.
pub struct ChooserWindow {
    pub mode: ChooserMode,
    pub options: ChooserOptions,
    pub settings: PortalSettings,
    pub home: String,
    pub places: Vec<Place>,
    pub preview_store: PreviewStore,
    pub preview_session: PreviewSession,
    pub preview_settings: PreviewSettings,
    pub path: String,
    /// Path shown in the breadcrumb bar when a renderer stages fixtures elsewhere.
    pub display_path: Option<String>,
    /// Free-space byte count shown in the status line for a staged fixture root.
    pub fixture_free_bytes: Option<u64>,
    pub entries: Vec<DirEntry>,
    pub error: Option<String>,
    pub footer_flash: FooterFlash,
    pub loading: bool,
    pub hidden: bool,
    pub sort: SortOrder,
    pub cursor: Option<String>,
    pub picked: BTreeSet<String>,
    pub pick_anchor: Option<usize>,
    pub name_input: TextInput,
    pub path_input: TextInput,
    pub path_editing: bool,
    pub focus: Focus,
    pub active_filter: Option<usize>,
    pub column_widths: ColumnWidths,
    pub modal: Option<Modal>,
    pub modal_fade: Option<PopupFade>,
    pub closing_modal: Option<ClosingPortalModal>,
    pub modal_frost_cache:
        std::cell::RefCell<Option<tinshell_ui::popup_surface::PopupSurfaceCache>>,
    pub modal_hover: Option<tinshell_ui::confirm_popup::ConfirmAction>,
    pub preview_path: Option<String>,
    pub preview: PortalPreview,
    pub scroll_offset: f64,
    pub places_scroll: f64,
    /// Horizontal breadcrumb strip scroll; `None` follows the path tail.
    pub path_scroll: Option<f64>,
    pub hover_segment: Option<usize>,
    /// Shared delayed lowercase tooltip state for header, places and footer actions.
    pub tooltip_state: tinshell_ui::TooltipState,
    pub caret_pulse: TextCaretPulse,
    /// Open breadcrumb sibling-directory popup and its shared fade timeline.
    pub breadcrumb_popup: Option<BreadcrumbPopupMenu>,
    pub breadcrumb_fade: Option<PopupFade>,
    pub closing_breadcrumb_popup: Option<ClosingBreadcrumbPopup>,
    pub hover_breadcrumb_row: Option<usize>,
    pub menu_frost_cache: std::cell::RefCell<Option<tinshell_ui::PopupSurfaceCache>>,
    pub now_ms: u64,
    pub flick_listing: tinshell_ui::scroll::FlickScroll,
    pub flick_places: tinshell_ui::scroll::FlickScroll,
    configured_size: Option<(f64, f64)>,
    back_stack: Vec<String>,
    fwd_stack: Vec<String>,
    pending_select: Option<String>,
    responded: Option<ChooserResponse>,
    destroyed: bool,
}

#[allow(unsafe_code)]
fn free_space(path: &str) -> Option<(u64, u64)> {
    let c_path = std::ffi::CString::new(path).ok()?;
    let mut info: libc::statvfs = unsafe { std::mem::zeroed() };
    let result = unsafe { libc::statvfs(c_path.as_ptr(), &mut info) };
    if result != 0 {
        return None;
    }
    let block = if info.f_frsize > 0 {
        info.f_frsize as u64
    } else {
        info.f_bsize as u64
    };
    Some((info.f_bavail as u64 * block, info.f_blocks as u64 * block))
}

impl ChooserWindow {
    /// Build a chooser and list its start folder.
    pub fn new(
        mode: ChooserMode,
        options: ChooserOptions,
        settings: PortalSettings,
        paths: &Paths,
    ) -> Self {
        let filters = options.filters.len();
        let active_filter = if filters > 0 {
            let wanted = options
                .active_filter
                .as_ref()
                .map(|filter| filter.name.as_str())
                .unwrap_or("");
            let found = options
                .filters
                .iter()
                .position(|filter| filter.name == wanted)
                .unwrap_or(0);
            Some(found)
        } else {
            None
        };
        let preview_store = PreviewStore::for_paths(paths);
        let preview_settings = preview_store.settings();
        let preview_session = PreviewSession::seeded(preview_settings);
        let home = paths.home.to_string_lossy().into_owned();
        let mut name_input = TextInput::new();
        if mode.is_save() {
            let initial = options
                .current_name
                .clone()
                .or_else(|| {
                    options
                        .current_file
                        .as_deref()
                        .map(|path| basename(&absolute_path(path, &home)))
                })
                .unwrap_or_default();
            if !initial.is_empty() {
                name_input.set_text(initial);
                // GtkEntry selects its contents when it receives focus on map.
                name_input.select_all();
            }
        }
        let pending_select = options
            .current_file
            .as_deref()
            .map(|path| absolute_path(path, &home));
        let mut window = Self {
            mode,
            options,
            settings,
            places: build_places(paths),
            home,
            preview_store,
            preview_session,
            preview_settings,
            path: String::new(),
            display_path: None,
            fixture_free_bytes: None,
            entries: Vec::new(),
            error: None,
            footer_flash: FooterFlash::default(),
            loading: true,
            hidden: false,
            sort: SortOrder::default(),
            cursor: None,
            picked: BTreeSet::new(),
            pick_anchor: None,
            name_input,
            path_input: TextInput::new(),
            path_editing: false,
            focus: if mode.is_save() {
                Focus::Name
            } else {
                Focus::List
            },
            active_filter,
            column_widths: ColumnWidths::default(),
            modal: None,
            modal_fade: None,
            closing_modal: None,
            modal_frost_cache: std::cell::RefCell::new(None),
            modal_hover: None,
            preview_path: None,
            preview: PortalPreview::new(),
            scroll_offset: 0.0,
            places_scroll: 0.0,
            path_scroll: None,
            hover_segment: None,
            tooltip_state: tinshell_ui::TooltipState::default(),
            caret_pulse: TextCaretPulse::default(),
            breadcrumb_popup: None,
            breadcrumb_fade: None,
            closing_breadcrumb_popup: None,
            hover_breadcrumb_row: None,
            menu_frost_cache: std::cell::RefCell::new(None),
            now_ms: 0,
            flick_listing: tinshell_ui::scroll::FlickScroll::new(),
            flick_places: tinshell_ui::scroll::FlickScroll::new(),
            configured_size: None,
            back_stack: Vec::new(),
            fwd_stack: Vec::new(),
            pending_select,
            responded: None,
            destroyed: false,
        };
        let start = window.start_folder();
        window.show_dir(&start);
        if !window.is_save() {
            window.focus = Focus::List;
        } else {
            window.caret_pulse.touch(window.now_ms);
        }
        window
    }

    fn start_folder(&self) -> String {
        if let Some(folder) = &self.options.current_folder
            && Path::new(folder).is_dir()
        {
            return folder.clone();
        }
        if let Some(file) = &self.options.current_file {
            return dirname(&absolute_path(file, &self.home));
        }
        self.home.clone()
    }

    /// Adopt a compositor configure extent for live layout and input geometry.
    pub fn configure(&mut self, width: u32, height: u32) {
        let (current_width, current_height) = self.surface_size();
        let width = if width > 0 {
            f64::from(width)
        } else {
            current_width
        };
        let height = if height > 0 {
            f64::from(height)
        } else {
            current_height
        };
        self.configured_size = Some((width, height));
    }

    /// Live chooser size: the latest configure extent, or the configured
    /// defaults before the compositor configures the window.
    pub fn surface_size(&self) -> (f64, f64) {
        self.configured_size.unwrap_or((
            self.settings.window.default_width.max(520.0),
            self.settings.window.default_height.max(360.0),
        ))
    }

    pub fn is_save(&self) -> bool {
        self.mode.is_save()
    }

    pub fn select_folder(&self) -> bool {
        self.mode == ChooserMode::OpenFile && self.options.directory
    }

    pub fn multi_select(&self) -> bool {
        self.mode == ChooserMode::SaveFiles
            || (self.mode == ChooserMode::OpenFile && self.options.multiple)
    }

    pub fn title(&self) -> &str {
        if self.options.title.is_empty() {
            "Open File"
        } else {
            &self.options.title
        }
    }

    pub fn accept_text(&self) -> String {
        self.options.accept_label(self.mode)
    }

    pub fn response(&self) -> Option<&ChooserResponse> {
        self.responded.as_ref()
    }

    pub fn take_response(&mut self) -> Option<ChooserResponse> {
        self.responded.take()
    }

    pub fn was_destroyed(&self) -> bool {
        self.destroyed
    }

    pub fn active_filter(&self) -> Option<&crate::chooser::Filter> {
        self.active_filter
            .and_then(|index| self.options.filters.get(index))
    }

    pub fn active_filter_name(&self) -> Option<&str> {
        self.active_filter().map(|filter| filter.name.as_str())
    }

    /// Visible rows in render order.
    pub fn visible_entries(&self) -> Vec<DirEntry> {
        let mut rows: Vec<DirEntry> = self
            .entries
            .iter()
            .filter(|entry| {
                if self.select_folder() && !entry.is_dir {
                    return false;
                }
                if !self.hidden && entry.hidden {
                    return false;
                }
                self.matches_filter(entry)
            })
            .cloned()
            .collect();
        sort_entries(&mut rows, self.sort, true);
        rows
    }

    fn matches_filter(&self, entry: &DirEntry) -> bool {
        let Some(filter) = self.active_filter() else {
            return true;
        };
        let path = entry.path.clone();
        filter.matches(&entry.name, entry.is_dir, || guess_mime(&path))
    }

    /// Show a directory and re-list it.
    pub fn show_dir(&mut self, target: &str) {
        if self.breadcrumb_popup.is_some() {
            self.close_breadcrumb_popup();
        }
        if self.modal.is_some() {
            self.dismiss_modal();
        }
        let changed = self.path != target;
        self.path = target.to_string();
        if changed {
            self.path_scroll = None;
            self.hover_segment = None;
        }
        self.path_input.set_text(target);
        self.error = None;
        self.footer_flash.clear();
        self.reload_now();
    }

    /// Mark the listing as loading before an asynchronous enumeration result.
    pub fn begin_reload(&mut self) {
        self.loading = true;
        self.entries.clear();
        self.cursor = None;
        self.picked.clear();
        self.pick_anchor = None;
    }

    /// Finish the pending enumeration.
    pub fn finish_reload(&mut self) {
        match list_dir(&self.path) {
            Ok(items) => {
                self.entries = items;
                self.error = None;
                if self.footer_flash.kind() == Some(tinshell_ui::FooterMessageKind::Error) {
                    self.footer_flash.clear();
                }
            }
            Err(message) => {
                self.entries.clear();
                let text = format!("error opening directory '{}': {message}", self.path);
                self.error = Some(text.clone());
                self.footer_flash.set_error(text);
            }
        }
        self.loading = false;
        self.apply_pending_select();
        self.follow_current_item();
    }

    /// Synchronously list the current directory.
    pub fn reload_now(&mut self) {
        self.begin_reload();
        self.finish_reload();
    }

    fn apply_pending_select(&mut self) {
        let Some(pending) = self.pending_select.clone() else {
            return;
        };
        let rows = self.visible_entries();
        if let Some(index) = rows.iter().position(|entry| entry.path == pending) {
            self.pending_select = None;
            self.cursor = Some(pending.clone());
            self.picked.clear();
            self.picked.insert(pending);
            self.pick_anchor = Some(index);
            self.follow_current_item();
        } else if !rows.is_empty() {
            self.pending_select = None;
        }
    }

    /// Navigate with optional history push.
    pub fn navigate(&mut self, target: &str, push: bool) {
        let current = self.path.clone();
        if push {
            if target != current && !current.is_empty() {
                self.back_stack.push(current);
            }
            self.fwd_stack.clear();
        }
        self.show_dir(target);
    }

    pub fn back(&mut self) {
        if let Some(target) = self.back_stack.pop() {
            self.fwd_stack.push(self.path.clone());
            self.show_dir(&target);
        }
    }

    pub fn forward(&mut self) {
        if let Some(target) = self.fwd_stack.pop() {
            self.back_stack.push(self.path.clone());
            self.show_dir(&target);
        }
    }

    pub fn up(&mut self) {
        let parent = dirname(&self.path);
        if parent != self.path {
            self.navigate(&parent, true);
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.fwd_stack.is_empty()
    }

    /// Enter a typed path. Refusals land on the status line and keep the entry.
    pub fn commit_typed_path(&mut self, text: &str) -> bool {
        let target = absolute_path(text, &self.home);
        if let Err(message) = check_dir(&target) {
            self.set_error(Some(message));
            return false;
        }
        self.navigate(&target, true);
        true
    }

    pub fn set_error(&mut self, message: Option<String>) {
        self.error = message.clone();
        if let Some(message) = message {
            self.footer_flash.set_error(message);
        } else if self.footer_flash.kind() == Some(tinshell_ui::FooterMessageKind::Error) {
            self.footer_flash.clear();
        }
    }

    /// Show a transient validation/error message in the footer strip.
    pub fn set_footer_flash(&mut self, message: impl Into<String>) {
        self.footer_flash.set_flash(message, self.now_ms);
    }

    pub fn clear_footer_flash(&mut self) {
        self.footer_flash.clear();
    }

    pub fn toggle_hidden(&mut self) {
        self.hidden = !self.hidden;
    }

    pub fn set_filter(&mut self, index: usize) {
        if index < self.options.filters.len() {
            self.active_filter = Some(index);
        }
    }

    pub fn set_sort(&mut self, key: SortKey) {
        if self.sort.key == key {
            self.sort.ascending = !self.sort.ascending;
        } else {
            self.sort = SortOrder {
                key,
                ascending: true,
            };
        }
    }

    pub fn begin_path_edit(&mut self) {
        if self.breadcrumb_popup.is_some() {
            self.close_breadcrumb_popup();
        }
        self.path_editing = true;
        self.path_input.set_text(self.path.clone());
        self.path_input.select_all();
        self.focus = Focus::Path;
        self.caret_pulse.touch(self.now_ms);
    }

    pub fn end_path_edit(&mut self) {
        self.path_editing = false;
        if self.focus == Focus::Path {
            self.focus = if self.is_save() {
                Focus::Name
            } else {
                Focus::List
            };
        }
    }

    /// Click or keyboard selection of one visible row.
    pub fn select_row(&mut self, index: usize, ctrl: bool, shift: bool) -> bool {
        let rows = self.visible_entries();
        let Some(entry) = rows.get(index).cloned() else {
            return false;
        };
        if self.multi_select() && ctrl {
            if self.picked.contains(&entry.path) {
                self.picked.remove(&entry.path);
            } else {
                self.picked.insert(entry.path.clone());
            }
            self.pick_anchor = Some(index);
            self.follow_current_item();
            return true;
        }
        if self.multi_select() && shift {
            let from = self.pick_anchor.unwrap_or(index);
            let (low, high) = if from <= index {
                (from, index)
            } else {
                (index, from)
            };
            self.picked.clear();
            for row in &rows[low..=high] {
                self.picked.insert(row.path.clone());
            }
            self.follow_current_item();
            return true;
        }
        self.set_cursor_index(&rows, index);
        true
    }

    fn set_cursor_index(&mut self, rows: &[DirEntry], index: usize) {
        let Some(entry) = rows.get(index).cloned() else {
            return;
        };
        self.cursor = Some(entry.path.clone());
        self.picked.clear();
        self.picked.insert(entry.path.clone());
        self.pick_anchor = Some(index);
        if self.is_save() && !entry.is_dir && self.name_input.text() != entry.name {
            self.name_input.set_text(entry.name.clone());
        }
        self.follow_current_item();
    }

    pub fn select_all(&mut self) {
        if !self.multi_select() {
            return;
        }
        let rows = self.visible_entries();
        self.picked.clear();
        for row in rows {
            self.picked.insert(row.path);
        }
        self.follow_current_item();
    }

    pub fn activate_row(&mut self, index: usize) {
        let rows = self.visible_entries();
        let Some(entry) = rows.get(index).cloned() else {
            return;
        };
        if entry.is_dir {
            self.navigate(&entry.path, true);
            return;
        }
        if self.is_save() {
            self.name_input.set_text(entry.name.clone());
            self.follow_current_item();
            return;
        }
        let _ = self.try_accept();
    }

    pub fn picked_entries(&self) -> Vec<DirEntry> {
        let rows = self.visible_entries();
        rows.into_iter()
            .filter(|entry| self.picked.contains(&entry.path))
            .collect()
    }

    pub fn current_item_path(&self) -> Option<String> {
        if self.select_folder() {
            return None;
        }
        if self.is_save() {
            let target = self.save_target_path()?;
            return Path::new(&target).exists().then_some(target);
        }
        self.picked_entries()
            .into_iter()
            .next()
            .map(|entry| entry.path)
    }

    fn follow_current_item(&mut self) {
        if !self.preview_session.enabled {
            self.clear_preview();
            return;
        }
        let path = self.current_item_path();
        self.preview_path = path.clone();
        self.preview.follow(true, path.as_deref());
    }

    fn clear_preview(&mut self) {
        self.preview_path = None;
        self.preview.clear();
    }

    pub fn save_target_path(&self) -> Option<String> {
        let name = self.name_input.text().trim();
        if name.is_empty() {
            None
        } else {
            Some(join(&self.path, name))
        }
    }

    pub fn collect_uris(&self) -> Vec<String> {
        if self.select_folder() {
            return vec![path_to_uri(&self.path)];
        }
        if self.mode == ChooserMode::SaveFiles && !self.options.input_files.is_empty() {
            return self
                .options
                .input_files
                .iter()
                .map(|name| path_to_uri(&join(&self.path, name)))
                .collect();
        }
        if self.mode == ChooserMode::SaveFile {
            return self
                .save_target_path()
                .map(|target| vec![path_to_uri(&target)])
                .unwrap_or_default();
        }
        self.picked_entries()
            .into_iter()
            .map(|entry| path_to_uri(&entry.path))
            .collect()
    }

    /// Attempt to finish the dialog. Sets modal state on validation failure and
    /// submits a success response when allowed.
    pub fn try_accept(&mut self) -> bool {
        if self.responded.is_some() {
            return true;
        }
        if self.select_folder() {
            self.respond(0, self.collect_uris());
            return true;
        }
        if self.mode == ChooserMode::OpenFile {
            let selected = self.picked_entries();
            if selected.is_empty() {
                let message = if self.multi_select() {
                    "please select at least one file"
                } else {
                    "please select a file"
                };
                self.set_footer_flash(message);
                return false;
            }
            let uris = self.collect_uris();
            self.respond(0, uris);
            return true;
        }
        if self.mode == ChooserMode::SaveFiles && !self.options.input_files.is_empty() {
            let folder = self.path.clone();
            let clashes: Vec<String> = self
                .options
                .input_files
                .iter()
                .filter(|name| Path::new(&join(&folder, name)).exists())
                .cloned()
                .collect();
            if !clashes.is_empty() {
                let detail = if clashes.len() == 1 {
                    "do you want to replace it".to_string()
                } else {
                    format!(
                        "{} of the {} files already exist, replace them",
                        clashes.len(),
                        self.options.input_files.len()
                    )
                };
                let target = join(&folder, &clashes[0]);
                self.set_modal(Modal::ConfirmOverwrite {
                    target,
                    detail,
                    pending: PendingAccept::SaveMany,
                });
                return true;
            }
            let uris = self.collect_uris();
            self.respond(0, uris);
            return true;
        }
        let name = self.name_input.text().trim().to_string();
        if name.is_empty() {
            self.set_footer_flash("please enter a file name");
            return false;
        }
        if name.contains('/') {
            self.set_footer_flash("a file name cannot contain a slash");
            return false;
        }
        let target = join(&self.path, &name);
        if Path::new(&target).exists() {
            if Path::new(&target).is_dir() {
                self.navigate(&target, true);
                return true;
            }
            self.set_modal(Modal::ConfirmOverwrite {
                target,
                detail: "do you want to replace it".to_string(),
                pending: PendingAccept::Save,
            });
            return true;
        }
        let uri = path_to_uri(&target);
        self.respond(0, vec![uri]);
        true
    }

    pub fn set_modal(&mut self, modal: Modal) {
        self.closing_modal = None;
        self.modal_frost_cache.borrow_mut().take();
        self.modal_fade = Some(PopupFade::opening(self.now_ms));
        self.modal_hover = None;
        self.modal = Some(modal);
    }

    fn dismiss_modal(&mut self) {
        let layout = crate::render::ChooserLayout::compute(self).modal_popup;
        let Some(modal) = self.modal.take() else {
            self.modal_fade = None;
            self.modal_hover = None;
            return;
        };
        if let Some(layout) = layout {
            self.closing_modal = Some(ClosingPortalModal {
                modal,
                layout,
                fade: PopupFade::closing(self.now_ms),
            });
        }
        self.modal_fade = None;
        self.modal_hover = None;
    }

    pub fn modal_ok(&mut self) {
        let Some(Modal::ConfirmOverwrite { pending, .. }) = self.modal.take() else {
            return;
        };
        self.modal_fade = None;
        self.modal_hover = None;
        match pending {
            PendingAccept::Save | PendingAccept::SaveMany => {
                let uris = self.collect_uris();
                self.respond(0, uris);
            }
        }
    }

    pub fn modal_cancel(&mut self) {
        self.dismiss_modal();
    }

    fn modal_cause_alive(&self) -> bool {
        match &self.modal {
            Some(Modal::ConfirmOverwrite { target, .. }) => {
                let target_path = Path::new(target);
                let parent_ok = target_path.parent().is_some_and(|parent| {
                    parent.to_string_lossy().trim_end_matches('/')
                        == self.path.trim_end_matches('/')
                });
                parent_ok && target_path.exists()
            }
            None => false,
        }
    }

    pub fn tick_modal(&mut self, now_ms: u64) -> bool {
        if self.modal.is_some() && !self.modal_cause_alive() {
            self.dismiss_modal();
        }
        if let Some(fade) = self.modal_fade.as_mut() {
            fade.tick(now_ms);
        }
        let mut dismiss = false;
        if let Some(closing) = self.closing_modal.as_mut() {
            closing.fade.tick(now_ms);
            dismiss = closing.fade.phase == tinshell_ui::popup_surface::PopupFadePhase::Closed;
        }
        if dismiss {
            self.closing_modal = None;
            if self.modal.is_none() {
                self.modal_frost_cache.borrow_mut().take();
            }
        }
        dismiss
    }

    /// Emit the response unless one was already sent.
    pub fn respond(&mut self, code: u32, uris: Vec<String>) -> bool {
        if self.responded.is_some() {
            return false;
        }
        self.responded = Some(ChooserResponse { code, uris });
        self.modal = None;
        self.modal_fade = None;
        self.closing_modal = None;
        self.modal_hover = None;
        self.clear_preview();
        self.destroyed = true;
        true
    }

    /// Cancel and answer code 1 once.
    pub fn close(&mut self) {
        self.respond(1, Vec::new());
    }

    /// Window teardown backstop answers code 2 when no reply was sent.
    pub fn destroy(&mut self) {
        self.respond(2, Vec::new());
        self.destroyed = true;
    }

    /// Cancel kinetic scrolling on the listing and places rail.
    pub fn cancel_flicks(&mut self) {
        self.flick_listing.cancel();
        self.flick_places.cancel();
    }

    /// Advance kinetic glides and popup fade deadlines.
    pub fn advance_flicks(&mut self, now_ms: u64) -> bool {
        let mut changed = self.tick_breadcrumb_popup(now_ms);
        changed |= self.tick_modal(now_ms);
        changed |= self.footer_flash.tick(now_ms);
        if self.flick_listing.is_active() {
            let layout = crate::render::ChooserLayout::compute(self);
            let viewport =
                (layout.listing.height - tinshell_ui::file_browser::COLUMN_HEADER_HEIGHT).max(0.0);
            let content =
                self.visible_entries().len() as f64 * tinshell_ui::file_browser::ROW_HEIGHT;
            let mut state = tinshell_ui::ScrollState {
                offset: self.scroll_offset,
                content,
                viewport,
            };
            let before = state.offset;
            let _ = self
                .flick_listing
                .advance_scroll_state(&mut state, now_ms as f64);
            if (state.offset - before).abs() > f64::EPSILON {
                self.scroll_offset = state.offset;
                changed = true;
            }
        }
        if self.flick_places.is_active() {
            let layout = crate::render::ChooserLayout::compute(self);
            let max = tinshell_ui::file_browser::places_max_scroll(
                self.places.len(),
                layout.places.height,
            );
            let mut offset = self.places_scroll.clamp(0.0, max);
            let before = offset;
            let _ = self.flick_places.advance(now_ms as f64, |_dx, dy| {
                let next = (offset + dy).clamp(0.0, max);
                let applied = next - offset;
                offset = next;
                (0.0, applied)
            });
            if (offset - before).abs() > f64::EPSILON {
                self.places_scroll = offset;
                changed = true;
            }
        }
        changed
    }

    /// True when one of the editable text fields owns the caret.
    pub fn caret_focused(&self) -> bool {
        (self.is_save() && self.focus == Focus::Name)
            || (self.path_editing && self.focus == Focus::Path)
    }

    /// Next kinetic frame, modal cause poll, popup fade or gesture deadline.
    pub fn flick_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        [
            self.flick_listing.next_deadline_ms(now_ms as f64, 60.0),
            self.flick_places.next_deadline_ms(now_ms as f64, 60.0),
        ]
        .into_iter()
        .flatten()
        .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
        .chain(breadcrumb_popup_deadline_ms(
            self.breadcrumb_fade.as_ref(),
            self.closing_breadcrumb_popup.as_ref(),
            now_ms,
        ))
        .chain(
            [
                self.modal_fade
                    .and_then(|fade| fade.next_deadline_ms(now_ms)),
                self.closing_modal
                    .as_ref()
                    .and_then(|closing| closing.fade.next_deadline_ms(now_ms)),
                self.footer_flash.next_deadline_ms(now_ms),
                self.modal
                    .as_ref()
                    .map(|_| now_ms.saturating_add(MODAL_CAUSE_POLL_MS)),
                self.caret_focused()
                    .then(|| self.caret_pulse.next_deadline_ms(now_ms))
                    .flatten(),
            ]
            .into_iter()
            .flatten(),
        )
        .min()
    }

    /// Scroll the listing by `dy` pixels, clamped to the visible rows.
    pub fn scroll_by(&mut self, dy: f64) -> bool {
        let layout = crate::render::ChooserLayout::compute(self);
        let viewport =
            (layout.listing.height - tinshell_ui::file_browser::COLUMN_HEADER_HEIGHT).max(0.0);
        let content = self.visible_entries().len() as f64 * tinshell_ui::file_browser::ROW_HEIGHT;
        let max = (content - viewport).max(0.0);
        let next = (self.scroll_offset + dy).clamp(0.0, max);
        let changed = (next - self.scroll_offset).abs() > f64::EPSILON;
        self.scroll_offset = next;
        changed
    }

    /// Scroll the places rail by `dy` pixels, clamped to its rows.
    pub fn scroll_places_by(&mut self, dy: f64) -> bool {
        let layout = crate::render::ChooserLayout::compute(self);
        let max =
            tinshell_ui::file_browser::places_max_scroll(self.places.len(), layout.places.height);
        let current = self.places_scroll.clamp(0.0, max);
        let next = (current + dy).clamp(0.0, max);
        let changed = (next - current).abs() > f64::EPSILON;
        self.places_scroll = next;
        changed
    }

    /// Focus the save name entry.
    pub fn focus_name(&mut self) {
        if self.is_save() {
            self.focus = Focus::Name;
            self.name_input.clear_selection();
            self.caret_pulse.touch(self.now_ms);
        }
    }

    pub fn toggle_preview(&mut self) {
        self.preview_session.toggle(&mut self.preview_store);
        self.preview_settings = self.preview_store.settings();
        self.follow_current_item();
    }

    pub fn preview_open(&mut self, path: &str) {
        if self.current_item_path().as_deref() == Some(path) {
            let _ = self.try_accept();
        }
    }

    pub fn divider_drag(&mut self, asked_width: f64) -> f64 {
        self.divider_drag_outcome(asked_width).width
    }

    /// Apply one shared divider drag step and report whether the pane folded.
    pub fn divider_drag_outcome(
        &mut self,
        asked_width: f64,
    ) -> tinshell_services::media_preview::DividerOutcome {
        let outcome = divider_drag(
            asked_width,
            &mut self.preview_session,
            &mut self.preview_store,
        );
        self.preview_settings = self.preview_store.settings();
        if outcome.folded {
            self.clear_preview();
        } else {
            self.follow_current_item();
        }
        outcome
    }

    /// Re-enable the preview while the held divider crosses back over the
    /// reopen threshold, matching Files snap-shut drag behaviour.
    pub fn reenable_preview(&mut self) {
        self.preview_session
            .set_enabled(true, &mut self.preview_store, false);
        self.preview_settings = self.preview_store.settings();
        self.follow_current_item();
    }

    /// Scroll the breadcrumb strip horizontally, clamped to its overflow.
    pub fn scroll_path_by(&mut self, delta: f64) -> bool {
        let layout = crate::render::ChooserLayout::compute(self);
        let max = layout.path_nav.path_scroll.max_offset;
        if max <= 0.0 {
            return false;
        }
        let current = layout.path_nav.path_scroll.offset;
        let next = (current + delta).clamp(0.0, max);
        let changed = (next - current).abs() > f64::EPSILON;
        self.path_scroll = Some(next);
        changed
    }

    /// Take the shared mode and width from the store and refresh the pane
    /// item. Returns true when the stored settings changed.
    pub fn sync_preview_settings(&mut self) -> bool {
        let settings = self.preview_store.settings();
        if self.preview_settings == settings {
            return false;
        }
        self.preview_settings = settings;
        if self.preview_session.enabled {
            self.follow_current_item();
        } else {
            self.clear_preview();
        }
        true
    }

    pub fn preview_width(&self) -> f64 {
        self.preview_store.settings().width.max(PREVIEW_MIN_WIDTH) as f64
    }

    /// Shared preview-store change counter for host fingerprinting.
    pub fn preview_revision(&self) -> u64 {
        self.preview_store.revision()
    }

    pub fn status_text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.error.is_none() {
            let picked = self.picked_entries();
            if picked.len() == 1 {
                let entry = &picked[0];
                parts.push(format!(
                    "{}{}",
                    entry.display_name,
                    if entry.is_dir { "/" } else { "" }
                ));
            } else if picked.len() > 1 {
                parts.push(format!("{} selected", picked.len()));
            }
            let count = self.visible_entries().len();
            parts.push(format!("{count} item{}", if count == 1 { "" } else { "s" }));
            let free = self.fixture_free_bytes.or_else(|| {
                free_space(&self.path)
                    .filter(|(_, total)| *total > 0)
                    .map(|(free, _)| free)
            });
            if let Some(free) = free {
                parts.push(format!("{} free", crate::fs::format_bytes(free)));
            }
        }
        let base = parts.join("  \u{00b7}  ");
        self.footer_flash
            .format_status(&base, self.now_ms, "  \u{00b7}  ")
    }

    pub fn empty_text(&self) -> &'static str {
        if self.loading {
            ""
        } else if self.error.is_some() {
            "cannot read this folder"
        } else {
            "empty folder"
        }
    }

    /// Insert a committed multi-character text event into the focused entry.
    pub fn insert_text(&mut self, text: &str) -> bool {
        if self.modal.is_some() || text.is_empty() {
            return false;
        }
        if self.path_editing {
            for ch in text.chars() {
                self.path_input.insert_char(ch);
            }
            self.caret_pulse.touch(self.now_ms);
            return true;
        }
        if self.is_save() && self.focus == Focus::Name {
            for ch in text.chars() {
                self.name_input.insert_char(ch);
            }
            self.caret_pulse.touch(self.now_ms);
            self.follow_current_item();
            return true;
        }
        false
    }

    /// Open the sibling-directory popup for one breadcrumb separator arrow.
    pub fn open_breadcrumb_popup(&mut self, arrow_index: usize) {
        let display = self.display_path.as_deref().unwrap_or(&self.path);
        let Some(menu) = open_breadcrumb_popup_for_path(display, arrow_index) else {
            return;
        };
        self.hover_breadcrumb_row = None;
        self.closing_breadcrumb_popup = None;
        self.menu_frost_cache.borrow_mut().take();
        self.breadcrumb_fade = Some(PopupFade::opening(self.now_ms));
        self.breadcrumb_popup = Some(menu);
        let layout = crate::render::ChooserLayout::compute(self).breadcrumb_popup;
        if let (Some(menu), Some(layout)) = (self.breadcrumb_popup.as_mut(), layout) {
            reveal_breadcrumb_popup_current(menu, &layout);
        }
    }

    /// Close the sibling popup, retaining a closing copy for the fade timeline.
    pub fn close_breadcrumb_popup(&mut self) {
        let layout = crate::render::ChooserLayout::compute(self).breadcrumb_popup;
        let Some(menu) = self.breadcrumb_popup.take() else {
            self.breadcrumb_fade = None;
            self.hover_breadcrumb_row = None;
            return;
        };
        if let Some(layout) = layout {
            self.closing_breadcrumb_popup =
                Some(closing_breadcrumb_popup(menu, layout, self.now_ms));
        }
        self.breadcrumb_fade = None;
        self.hover_breadcrumb_row = None;
    }

    pub fn breadcrumb_popup_interactive(&self) -> bool {
        breadcrumb_popup_interactive(
            self.breadcrumb_popup.as_ref(),
            self.breadcrumb_fade.as_ref(),
        )
    }

    pub fn breadcrumb_popup_layout(&self) -> Option<BreadcrumbPopupLayout> {
        crate::render::ChooserLayout::compute(self).breadcrumb_popup
    }

    pub fn tick_breadcrumb_popup(&mut self, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        let phase_before = self.breadcrumb_fade.map(|fade| fade.phase);
        let closing_before = self
            .closing_breadcrumb_popup
            .as_ref()
            .map(|closing| closing.fade.phase);
        let dismissed = tick_breadcrumb_popup_fade(
            &mut self.breadcrumb_fade,
            &mut self.closing_breadcrumb_popup,
            now_ms,
        );
        let phase_changed = self.breadcrumb_fade.map(|fade| fade.phase) != phase_before
            || self
                .closing_breadcrumb_popup
                .as_ref()
                .map(|closing| closing.fade.phase)
                != closing_before;
        if dismissed && self.breadcrumb_popup.is_none() {
            self.menu_frost_cache.borrow_mut().take();
        }
        phase_changed || dismissed
    }

    /// Route one key press through the dialog.
    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers) -> KeyOutcome {
        if self.breadcrumb_popup_interactive()
            && let Some(layout) = self.breadcrumb_popup_layout()
        {
            let mut hover = self.hover_breadcrumb_row;
            let outcome = if let Some(menu) = self.breadcrumb_popup.as_mut() {
                route_breadcrumb_popup_key(key, modifiers, menu, &layout, &mut hover)
            } else {
                tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::None
            };
            self.hover_breadcrumb_row = hover;
            match outcome {
                tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::Close => {
                    self.close_breadcrumb_popup();
                    return KeyOutcome::Handled;
                }
                tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::Activate(index) => {
                    let target = self
                        .breadcrumb_popup
                        .as_ref()
                        .and_then(|menu| menu.entries.get(index))
                        .map(|entry| entry.path.clone());
                    self.close_breadcrumb_popup();
                    if let Some(target) = target {
                        self.navigate(&target, true);
                    }
                    return KeyOutcome::Handled;
                }
                tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::None => {
                    if matches!(key, Key::Up | Key::Down) {
                        return KeyOutcome::Handled;
                    }
                }
            }
        }
        if self.modal.is_some() {
            match key {
                Key::Escape => {
                    self.modal_cancel();
                    return KeyOutcome::Handled;
                }
                Key::Enter => {
                    self.modal_ok();
                    return KeyOutcome::Handled;
                }
                _ => return KeyOutcome::Ignored,
            }
        }
        if self.path_editing {
            match key {
                Key::Enter => {
                    let text = self.path_input.text().to_string();
                    if self.commit_typed_path(&text) {
                        self.end_path_edit();
                    }
                    self.caret_pulse.touch(self.now_ms);
                    return KeyOutcome::Handled;
                }
                Key::Escape => {
                    self.end_path_edit();
                    return KeyOutcome::Handled;
                }
                Key::Tab => return KeyOutcome::Handled,
                other => {
                    let mut clipboard = tinshell_ui::SystemTextClipboard;
                    let changed = self.path_input.handle_key_with_clipboard(
                        &other,
                        &modifiers,
                        &mut clipboard,
                    );
                    self.caret_pulse.touch(self.now_ms);
                    return if changed || modifiers.ctrl {
                        KeyOutcome::Handled
                    } else {
                        KeyOutcome::Ignored
                    };
                }
            }
        }
        if key == Key::Escape {
            self.close();
            return KeyOutcome::Handled;
        }
        if modifiers.ctrl && !modifiers.alt && !modifiers.shift {
            match key {
                Key::Character('l') => {
                    self.begin_path_edit();
                    return KeyOutcome::Handled;
                }
                Key::Character('h') => {
                    self.toggle_hidden();
                    return KeyOutcome::Handled;
                }
                Key::Character('r') => {
                    self.reload_now();
                    return KeyOutcome::Handled;
                }
                Key::Character('a') if self.multi_select() && self.focus != Focus::Name => {
                    self.select_all();
                    return KeyOutcome::Handled;
                }
                _ => {}
            }
        }
        if modifiers.alt {
            match key {
                Key::Up => {
                    self.up();
                    return KeyOutcome::Handled;
                }
                Key::Left => {
                    self.back();
                    return KeyOutcome::Handled;
                }
                Key::Right => {
                    self.forward();
                    return KeyOutcome::Handled;
                }
                _ => {}
            }
        }
        if self.focus == Focus::Name && self.is_save() {
            let mut clipboard = tinshell_ui::SystemTextClipboard;
            let changed =
                self.name_input
                    .handle_key_with_clipboard(&key, &modifiers, &mut clipboard);
            if changed {
                self.follow_current_item();
            }
            self.caret_pulse.touch(self.now_ms);
            if key != Key::Enter {
                return KeyOutcome::Handled;
            }
        }
        if key == Key::Backspace && !modifiers.ctrl && !modifiers.alt {
            self.up();
            return KeyOutcome::Handled;
        }
        if key == Key::Enter {
            if self.focus == Focus::Name && self.is_save() {
                self.try_accept();
            } else {
                let rows = self.visible_entries();
                if let Some(path) = &self.cursor {
                    if let Some(index) = rows.iter().position(|entry| &entry.path == path) {
                        self.activate_row(index);
                    } else {
                        let _ = self.try_accept();
                    }
                } else {
                    let _ = self.try_accept();
                }
            }
            return KeyOutcome::Handled;
        }
        let rows = self.visible_entries();
        if rows.is_empty() {
            return KeyOutcome::Ignored;
        }
        let current = self
            .cursor
            .as_ref()
            .and_then(|path| rows.iter().position(|entry| &entry.path == path));
        let last = rows.len() - 1;
        let next = match key {
            Key::Up => current.map(|index| index.saturating_sub(1)).unwrap_or(0),
            Key::Down => current.map(|index| (index + 1).min(last)).unwrap_or(0),
            Key::Home => 0,
            Key::End => last,
            Key::PageUp => current.map(|index| index.saturating_sub(10)).unwrap_or(0),
            Key::PageDown => current.map(|index| (index + 10).min(last)).unwrap_or(last),
            _ => return KeyOutcome::Ignored,
        };
        self.set_cursor_index(&rows, next);
        KeyOutcome::Handled
    }
}

const MODAL_CAUSE_POLL_MS: u64 = 100;

impl Modal {
    /// Main prompt text shown for this modal.
    pub fn message(&self) -> String {
        match self {
            Modal::ConfirmOverwrite { target, .. } => {
                format!("a file named \"{}\" already exists", basename(target))
            }
        }
    }

    /// Secondary detail sentence shown below the prompt.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Modal::ConfirmOverwrite { detail, .. } => Some(detail),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use crate::chooser::{Filter, FilterRule, FilterRuleKind};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tinshell_paths::MapEnv;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-window-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn paths_for(dir: &std::path::Path) -> Paths {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        Paths::resolve(
            &MapEnv::new()
                .with("HOME", home.to_string_lossy())
                .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
                .with("TINSHELL_DEV", "1")
                .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
                .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
                .with(
                    "TINSHELL_GREETER_DIR",
                    dir.join("greeter").to_string_lossy(),
                )
                .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
                .with(
                    "TINSHELL_CRASH_LOG",
                    dir.join("crash.log").to_string_lossy(),
                ),
        )
        .unwrap()
    }

    fn window(mode: ChooserMode, options: ChooserOptions, paths: &Paths) -> ChooserWindow {
        ChooserWindow::new(mode, options, PortalSettings::defaults(), paths)
    }

    #[test]
    fn navigation_history_and_typed_path_commit() {
        let dir = temp_dir("nav");
        let paths = paths_for(&dir);
        let home = paths.home.clone();
        std::fs::create_dir_all(home.join("alpha/beta")).unwrap();
        let home_text = home.to_string_lossy().into_owned();
        let beta = home.join("alpha/beta").to_string_lossy().into_owned();
        let alpha = home.join("alpha").to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(home_text.clone());
        let mut win = window(ChooserMode::OpenFile, options, &paths);
        assert_eq!(win.path, home_text);
        win.navigate(&alpha, true);
        win.navigate(&beta, true);
        assert!(win.can_go_back());
        win.back();
        assert_eq!(win.path, alpha);
        assert!(win.can_go_forward());
        win.forward();
        assert_eq!(win.path, beta);
        win.up();
        assert_eq!(win.path, alpha);
        assert!(win.commit_typed_path("~/alpha"));
        assert_eq!(win.path, alpha);
        assert!(!win.commit_typed_path("~/missing"));
        assert!(win.error.is_some());
        assert!(!win.error.as_ref().unwrap().contains("error"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn open_accept_requires_selection_and_hides_hidden_and_filters() {
        let dir = temp_dir("open");
        let paths = paths_for(&dir);
        let home = paths.home.clone();
        std::fs::write(home.join("photo.png"), b"png").unwrap();
        std::fs::write(home.join("notes.txt"), b"txt").unwrap();
        std::fs::write(home.join(".secret"), b"x").unwrap();
        std::fs::create_dir(home.join("sub")).unwrap();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        let mut win = window(ChooserMode::OpenFile, options, &paths);
        let visible: Vec<String> = win
            .visible_entries()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(visible, vec!["sub", "notes.txt", "photo.png"]);
        win.toggle_hidden();
        assert!(
            win.visible_entries()
                .iter()
                .any(|entry| entry.name == ".secret")
        );

        let mut filter_options = ChooserOptions::default();
        filter_options.current_folder = Some(home.to_string_lossy().into_owned());
        filter_options.filters = vec![Filter {
            name: "PNG".into(),
            rules: vec![FilterRule {
                kind: FilterRuleKind::Glob,
                pattern: "*.png".into(),
            }],
        }];
        let filtered = window(ChooserMode::OpenFile, filter_options, &paths);
        let visible: Vec<String> = filtered
            .visible_entries()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(visible, vec!["sub", "photo.png"]);
        assert_eq!(filtered.active_filter_name(), Some("PNG"));

        // No selection: accepting raises an alert and replies nothing.
        let mut plain = window(
            ChooserMode::OpenFile,
            {
                let mut options = ChooserOptions::default();
                options.current_folder = Some(home.to_string_lossy().into_owned());
                options
            },
            &paths,
        );
        assert!(!plain.try_accept());
        assert!(plain.modal.is_none(), "validation uses footer, not a modal");
        assert_eq!(
            plain.footer_flash.message(plain.now_ms),
            Some("please select a file")
        );
        assert!(plain.status_text().contains("please select a file"));
        assert!(plain.response().is_none());
        plain.clear_footer_flash();
        assert!(!plain.status_text().contains("please select a file"));
        let index = plain
            .visible_entries()
            .iter()
            .position(|entry| entry.name == "photo.png")
            .unwrap();
        plain.select_row(index, false, false);
        plain.try_accept();
        let response = plain.response().unwrap();
        assert_eq!(response.code, 0);
        assert_eq!(response.uris.len(), 1);
        assert!(response.uris[0].ends_with("/photo.png"));
        assert!(response.uris[0].starts_with("file://"));
        // A second accept cannot replace the first response.
        assert!(!plain.respond(1, Vec::new()));
        assert_eq!(plain.response().unwrap().code, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn directory_mode_and_multiple_selection_collect_uris() {
        let dir = temp_dir("dir");
        let paths = paths_for(&dir);
        let home = paths.home.clone();
        std::fs::write(home.join("a.txt"), b"a").unwrap();
        std::fs::write(home.join("b.txt"), b"b").unwrap();
        std::fs::create_dir(home.join("sub")).unwrap();

        let mut dir_options = ChooserOptions::default();
        dir_options.directory = true;
        dir_options.current_folder = Some(home.to_string_lossy().into_owned());
        let mut dir_win = window(ChooserMode::OpenFile, dir_options, &paths);
        assert_eq!(dir_win.visible_entries().len(), 1);
        dir_win.try_accept();
        let response = dir_win.response().unwrap();
        assert_eq!(response.uris.len(), 1);
        assert_eq!(response.uris[0], path_to_uri(&home.to_string_lossy()));

        let mut multi_options = ChooserOptions::default();
        multi_options.multiple = true;
        multi_options.current_folder = Some(home.to_string_lossy().into_owned());
        let mut multi = window(ChooserMode::OpenFile, multi_options, &paths);
        multi.select_all();
        let uris = multi.collect_uris();
        assert_eq!(uris.len(), 3);
        let rows = multi.visible_entries();
        let first = rows.iter().position(|entry| entry.name == "a.txt").unwrap();
        let second = rows.iter().position(|entry| entry.name == "b.txt").unwrap();
        multi.picked.clear();
        multi.select_row(first, true, false);
        multi.select_row(second, false, true);
        assert_eq!(multi.picked.len(), 2);
        assert!(multi.status_text().contains("2 selected"));
        multi.select_row(first, true, false);
        assert_eq!(multi.picked.len(), 1);
        assert!(multi.status_text().contains("b.txt"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_mode_validates_names_and_confirms_overwrite() {
        let dir = temp_dir("save");
        let paths = paths_for(&dir);
        let home = paths.home.clone();
        std::fs::write(home.join("exists.txt"), b"old").unwrap();
        std::fs::create_dir(home.join("folder")).unwrap();
        let home_text = home.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(home_text.clone());
        let mut win = window(ChooserMode::SaveFile, options, &paths);

        win.name_input.clear();
        assert!(!win.try_accept());
        assert!(win.modal.is_none());
        assert_eq!(
            win.footer_flash.message(win.now_ms),
            Some("please enter a file name")
        );
        win.clear_footer_flash();

        win.name_input.set_text("a/b");
        assert!(!win.try_accept());
        assert!(win.modal.is_none());
        assert_eq!(
            win.footer_flash.message(win.now_ms),
            Some("a file name cannot contain a slash")
        );
        win.clear_footer_flash();

        win.name_input.set_text("folder");
        win.try_accept();
        assert_eq!(win.path, join(&home_text, "folder"));
        assert!(win.response().is_none());

        win.name_input.set_text("fresh.txt");
        win.try_accept();
        assert_eq!(win.response().unwrap().code, 0);
        assert!(win.response().unwrap().uris[0].ends_with("/fresh.txt"));

        win.name_input.set_text("exists.txt");
        // A fresh window because the first one already answered.
        let mut second_options = ChooserOptions::default();
        second_options.current_folder = Some(home_text.clone());
        let mut second = window(ChooserMode::SaveFile, second_options, &paths);
        second.name_input.set_text("exists.txt");
        second.try_accept();
        let modal = second.modal.as_ref().unwrap();
        let message = modal.message();
        assert!(message.contains("exists.txt"));
        assert_eq!(modal.detail(), Some("do you want to replace it"));
        second.modal_cancel();
        assert!(second.response().is_none());
        second.try_accept();
        second.modal_ok();
        assert_eq!(second.response().unwrap().code, 0);
        assert!(second.response().unwrap().uris[0].ends_with("/exists.txt"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_files_checks_collisions_once_and_uses_request_names() {
        let dir = temp_dir("savemany");
        let paths = paths_for(&dir);
        let home = paths.home.clone();
        std::fs::write(home.join("one.txt"), b"old").unwrap();
        let home_text = home.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(home_text.clone());
        options.input_files = vec!["one.txt".to_string(), "two.txt".to_string()];
        let mut win = window(ChooserMode::SaveFiles, options, &paths);
        assert!(win.multi_select());
        win.try_accept();
        let modal = win.modal.as_ref().unwrap();
        let message = modal.message();
        assert!(message.contains("one.txt"));
        assert_eq!(modal.detail(), Some("do you want to replace it"));
        win.modal_ok();
        let response = win.response().unwrap();
        assert_eq!(response.code, 0);
        assert_eq!(response.uris.len(), 2);
        assert!(response.uris[0].ends_with("/one.txt"));
        assert!(response.uris[1].ends_with("/two.txt"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn path_and_name_fields_support_word_editing_and_selection() {
        let dir = temp_dir("portal-word-edit");
        let paths = paths_for(&dir);
        let mut options = ChooserOptions::default();
        options.current_folder = Some(paths.home.to_string_lossy().into_owned());
        let mut win = window(ChooserMode::SaveFile, options, &paths);
        win.name_input.set_text("alpha beta");
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        win.handle_key(Key::Backspace, ctrl);
        assert_eq!(win.name_input.text(), "alpha ");
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        win.handle_key(Key::Left, shift);
        assert_eq!(win.name_input.selection(), Some((5, 6)));
        win.begin_path_edit();
        win.path_input.set_text("alpha beta");
        win.handle_key(Key::Backspace, ctrl);
        assert_eq!(win.path_input.text(), "alpha ");
        win.end_path_edit();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn keys_drive_escape_hidden_reload_and_path_edit() {
        let dir = temp_dir("keys");
        let paths = paths_for(&dir);
        let home = paths.home.clone();
        std::fs::write(home.join("a.txt"), b"a").unwrap();
        let home_text = home.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(home_text.clone());
        let mut win = window(ChooserMode::OpenFile, options, &paths);
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert_eq!(
            win.handle_key(Key::Character('h'), ctrl),
            KeyOutcome::Handled
        );
        assert!(win.hidden);
        assert_eq!(
            win.handle_key(Key::Character('l'), ctrl),
            KeyOutcome::Handled
        );
        assert!(win.path_editing);
        win.path_input.set_text("~/missing");
        assert_eq!(
            win.handle_key(Key::Enter, Modifiers::default()),
            KeyOutcome::Handled
        );
        assert!(win.path_editing);
        assert!(win.error.is_some());
        win.path_input.set_text("~");
        assert_eq!(
            win.handle_key(Key::Enter, Modifiers::default()),
            KeyOutcome::Handled
        );
        assert!(!win.path_editing);
        assert_eq!(
            win.handle_key(Key::Escape, Modifiers::default()),
            KeyOutcome::Handled
        );
        assert_eq!(win.response().unwrap().code, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_follows_selection_and_toggle_writes_shared_state() {
        let dir = temp_dir("preview");
        let paths = paths_for(&dir);
        let home = paths.home.clone();
        std::fs::write(home.join("a.txt"), b"a").unwrap();
        let home_text = home.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(home_text.clone());
        let mut win = window(ChooserMode::OpenFile, options, &paths);
        assert!(!win.preview_session.enabled);
        assert!(win.preview_path.is_none());
        let index = win
            .visible_entries()
            .iter()
            .position(|entry| entry.name == "a.txt")
            .unwrap();
        win.select_row(index, false, false);
        win.toggle_preview();
        assert!(win.preview_session.enabled);
        assert!(win.preview_path.as_ref().unwrap().ends_with("/a.txt"));
        let stored = win.preview_store.settings();
        assert!(stored.enabled);
        assert_eq!(win.divider_drag(150.0), 200.0);
        assert_eq!(win.divider_drag(90.0), 200.0);
        assert!(!win.preview_session.enabled);
        assert_eq!(win.preview_store.settings().width, 260);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_width_follows_external_store_writes_and_sibling_drags() {
        let dir = temp_dir("preview-sync");
        let paths = paths_for(&dir);
        let home = paths.home.clone();
        std::fs::write(home.join("a.txt"), b"a").unwrap();
        let home_text = home.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(home_text.clone());
        let mut first = window(ChooserMode::OpenFile, options.clone(), &paths);
        let mut second = window(ChooserMode::OpenFile, options, &paths);
        first.toggle_preview();
        second.toggle_preview();

        let mut external = PreviewStore::new(paths.state_file("media-preview", "state.json"));
        external.set_width(360);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while first.preview_width() != 360.0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(first.preview_width(), 360.0);
        assert_eq!(second.preview_width(), 360.0);
        assert!(first.sync_preview_settings());
        assert_eq!(first.preview_settings.width, 360);

        first.divider_drag(300.0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while second.preview_width() != 300.0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(second.preview_width(), 300.0);
        assert!(second.sync_preview_settings());
        assert_eq!(second.preview_settings.width, 300);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn committed_multi_character_text_reaches_name_and_path_entries() {
        let dir = temp_dir("ime");
        let paths = paths_for(&dir);
        let mut options = ChooserOptions::default();
        options.current_name = Some("draft.txt".to_string());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        assert!(window.focus == Focus::Name);
        let before = window.name_input.text().to_string();
        assert_eq!(
            window.name_input.selection(),
            Some((0, before.chars().count())),
            "a save name starts selected like GtkEntry on focus"
        );
        window.name_input.clear_selection();
        window.name_input.set_cursor(before.chars().count());
        assert!(window.insert_text("é"));
        assert_eq!(window.name_input.text(), format!("{before}é"));
        window.begin_path_edit();
        window.path_input.clear_selection();
        let before_path = window.path_input.text().to_string();
        assert!(window.insert_text("xy"));
        assert!(window.path_input.text().starts_with(&before_path));
        assert!(window.path_input.text().ends_with("xy"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_clicks_keep_long_save_name_caret_under_the_pointer() {
        use crate::pointer::{PortalPointerState, handle_pointer};
        use crate::render::{ChooserLayout, name_entry_caret_x, name_entry_inner_rect};
        use tinshell_app::{InputSource, PointerKind, WindowEvent};
        let dir = temp_dir("click-caret-scroll");
        let paths = paths_for(&dir);
        std::fs::create_dir_all(paths.home.clone()).unwrap();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(paths.home.to_string_lossy().into_owned());
        options.current_name =
            Some("a-very-long-save-as-filename-that-scrolls-past-the-entry-width.png".to_string());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        let mut state = PortalPointerState::default();
        let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind,
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        let layout = ChooserLayout::compute(&window);
        let inner = name_entry_inner_rect(layout.name_entry.unwrap());
        let y = inner.y + inner.height / 2.0;
        let len = window.name_input.char_count();
        let boundaries: Vec<f64> = (0..=len)
            .map(|index| name_entry_caret_x(&window, &layout, index).unwrap())
            .collect();
        let visible: Vec<usize> = (0..=len)
            .filter(|index| {
                let x = boundaries[*index];
                x >= inner.x && x <= inner.right() - 1.0
            })
            .collect();
        assert!(visible.len() > 8, "long save name scrolls to its tail");
        for &target in &visible {
            let boundary = boundaries[target];
            let x = if target == len {
                (boundary - 0.5).max(inner.x + 0.5)
            } else {
                boundary + 0.5
            };
            handle_pointer(
                &mut window,
                &mut state,
                &pointer(PointerKind::Press(0x110), x, y),
            );
            assert_eq!(window.name_input.cursor(), target, "click at {x}");
            assert!(window.name_input.selection().is_none());
            let caret = name_entry_caret_x(
                &window,
                &ChooserLayout::compute(&window),
                window.name_input.cursor(),
            )
            .unwrap();
            assert!(
                (caret - boundary).abs() <= 0.6,
                "click {x} target {target} moved caret from {boundary} to {caret}"
            );
            handle_pointer(
                &mut window,
                &mut state,
                &pointer(PointerKind::Release(0x110), x, y),
            );
        }
        let start = boundaries[visible[2]] + 0.5;
        let end = boundaries[visible[6]] + 0.5;
        handle_pointer(
            &mut window,
            &mut state,
            &pointer(PointerKind::Press(0x110), start, y),
        );
        handle_pointer(
            &mut window,
            &mut state,
            &pointer(PointerKind::Motion, end, y),
        );
        assert_eq!(
            window.name_input.selection(),
            Some((visible[2], visible[6]))
        );
        handle_pointer(
            &mut window,
            &mut state,
            &pointer(PointerKind::Release(0x110), end, y),
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_clicks_place_caret_in_path_edit_and_save_name() {
        use crate::pointer::{PortalPointerState, handle_pointer};
        use crate::render::{
            ChooserLayout, name_entry_caret_x, path_edit_caret_x, path_edit_inner_rect,
        };
        use tinshell_app::{InputSource, PointerKind, WindowEvent};
        let dir = temp_dir("click-caret");
        let paths = paths_for(&dir);
        std::fs::create_dir_all(paths.home.clone()).unwrap();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(paths.home.to_string_lossy().into_owned());
        options.current_name = Some("draft-name.txt".to_string());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        let mut state = PortalPointerState::default();
        let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind,
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        window.begin_path_edit();
        assert!(window.path_editing);
        let layout = ChooserLayout::compute(&window);
        let inner = path_edit_inner_rect(&layout);
        let y = inner.y + inner.height / 2.0;
        for target in [0usize, 4, window.path_input.char_count()] {
            window.path_input.set_cursor(target);
            let x = path_edit_caret_x(&window, &layout, target);
            let x = if target == window.path_input.char_count() {
                (x - 0.5).min(inner.right() - 1.0)
            } else {
                x + 0.5
            };
            handle_pointer(
                &mut window,
                &mut state,
                &pointer(PointerKind::Press(0x110), x, y),
            );
            assert_eq!(window.path_input.cursor(), target);
            handle_pointer(
                &mut window,
                &mut state,
                &pointer(PointerKind::Release(0x110), x, y),
            );
        }
        let layout = ChooserLayout::compute(&window);
        window.path_input.set_cursor(0);
        let start_x = path_edit_caret_x(&window, &layout, 1) + 0.5;
        let end_x = path_edit_caret_x(&window, &layout, 5) + 0.5;
        handle_pointer(
            &mut window,
            &mut state,
            &pointer(PointerKind::Press(0x110), start_x, y),
        );
        handle_pointer(
            &mut window,
            &mut state,
            &pointer(PointerKind::Motion, end_x, y),
        );
        assert_eq!(window.path_input.selection(), Some((1, 5)));
        handle_pointer(
            &mut window,
            &mut state,
            &pointer(PointerKind::Release(0x110), end_x, y),
        );
        window.end_path_edit();
        let layout = ChooserLayout::compute(&window);
        let name_inner = crate::render::name_entry_inner_rect(layout.name_entry.unwrap());
        let name_y = name_inner.y + name_inner.height / 2.0;
        for target in [0usize, 5, window.name_input.char_count()] {
            window.name_input.set_cursor(target);
            let x = name_entry_caret_x(&window, &layout, target).unwrap();
            let x = if target == window.name_input.char_count() {
                (x - 0.5).min(name_inner.right() - 1.0)
            } else {
                x + 0.5
            };
            handle_pointer(
                &mut window,
                &mut state,
                &pointer(PointerKind::Press(0x110), x, name_y),
            );
            assert_eq!(window.name_input.cursor(), target);
            assert_eq!(window.focus, Focus::Name);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
