//! Browser window state, navigation history, selection, shortcuts and the
//! multi-window registry.

use std::collections::BTreeSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::Hash;
use std::time::{Duration, Instant};

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_ui::card::{CardFrame, CardFrameSpec, CardHeaderState, CardStatusBar, PathBarState};
use tinshell_ui::confirm_popup::{ConfirmAction, ConfirmPopup, ConfirmPopupLayout};
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::path_autofill::{AutofillResult, PathAutofill};
use tinshell_ui::popup_surface::{PopupFade, PopupSurfaceCache};
use tinshell_ui::scroll::{FlickScroll, Scrollbar};
use tinshell_ui::text_input::TextInput;

use crate::actions::{PromptRequest, RowAction, row_action};
use crate::fs::{
    DirEntry, FreeSpace, SortPolicy, absolute_path, basename, check_dir, clean_name, copy_path,
    delete_path, dirname, free_space, is_filesystem_root, mkdir_path, rename_path,
    rename_path_overwrite, rename_target_conflict, trash_path,
};
use crate::listing::{DirectoryMonitor, ListingHub, ListingMessage, ReloadDebounce};
use crate::preview::{
    PreviewContent, PreviewMode, PreviewSession, PreviewSettings, PreviewStore, PreviewView,
};
use crate::style::FilesStyle;
use tinshell_ui::file_browser::{SortKey, SortOrder};

mod keys;
mod ops;
mod scroll;
mod selection;

/// Listing row height in logical pixels.
pub const ROW_HEIGHT: f64 = 46.0;
/// Column header height in logical pixels.
pub const COLUMN_HEADER_HEIGHT: f64 = 30.0;
/// Header height including its bottom hairline.
pub const HEADER_HEIGHT: f64 = tinshell_ui::chrome::HEADER_HEIGHT;
/// Status bar height.
pub const STATUS_HEIGHT: f64 = tinshell_ui::chrome::STATUS_HEIGHT;
/// Separator between status bar parts.
pub(crate) const STATUS_SEPARATOR: &str = tinshell_ui::chrome::STATUS_SEPARATOR;

/// Trash settings read from config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrashConfig {
    pub use_trash: bool,
    pub confirm: bool,
}

impl TrashConfig {
    pub fn from_store(store: &ConfigStore) -> Self {
        Self {
            use_trash: store
                .get("trash.useTrash")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            confirm: store
                .get("trash.confirm")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }
    }
}

fn sort_key_code(key: SortKey) -> u8 {
    match key {
        SortKey::Name => 0,
        SortKey::Size => 1,
        SortKey::Modified => 2,
    }
}

pub(crate) fn hash_hover_column(window: &BrowserWindow, hasher: &mut DefaultHasher) {
    window.hover_column.map(sort_key_code).hash(hasher);
}

pub(crate) fn hash_status_rename(window: &BrowserWindow, hasher: &mut DefaultHasher) {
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
}

pub(crate) fn hash_listing_sort_state(window: &BrowserWindow, hasher: &mut DefaultHasher) {
    window
        .swipe_glow
        .map(|direction| match direction {
            SwipeDirection::Back => 0u8,
            SwipeDirection::Forward => 1,
        })
        .hash(hasher);
    window.show_hidden.hash(hasher);
    window.order.ascending.hash(hasher);
    sort_key_code(window.order.key).hash(hasher);
    window.policy.dirs_first.hash(hasher);
    window.policy.show_size.hash(hasher);
    window.policy.show_modified.hash(hasher);
    window.scroll.offset.to_bits().hash(hasher);
}

pub(crate) fn hash_preview_identity(window: &BrowserWindow, hasher: &mut DefaultHasher) {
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
        PreviewContent::Empty => 0u8.hash(hasher),
        PreviewContent::Loading { frame } => {
            1u8.hash(hasher);
            frame.hash(hasher);
        }
        PreviewContent::Still { .. } => 2u8.hash(hasher),
        PreviewContent::Animated { player, .. } => {
            4u8.hash(hasher);
            player.identity().hash(hasher);
            player.current_index().hash(hasher);
        }
        PreviewContent::Placeholder { .. } => 3u8.hash(hasher),
    }
}

/// Settings sampled when a browser window is created.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserOptions {
    pub width: f64,
    pub height: f64,
    pub style: FilesStyle,
    pub home: String,
    pub data_home: String,
    pub preview_settings: PreviewSettings,
    pub policy: SortPolicy,
    pub show_hidden: bool,
    pub trash: TrashConfig,
    pub reload_debounce_ms: u64,
}

/// Direction of an active touchpad horizontal history swipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwipeDirection {
    Back,
    Forward,
}

/// Header and path bar controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserControl {
    Back,
    Forward,
    Up,
    NewFolder,
    NewWindow,
    Hidden,
    Preview,
    Reload,
}

impl BrowserControl {
    pub const ALL: [BrowserControl; 8] = [
        BrowserControl::Back,
        BrowserControl::Forward,
        BrowserControl::Up,
        BrowserControl::NewFolder,
        BrowserControl::NewWindow,
        BrowserControl::Hidden,
        BrowserControl::Preview,
        BrowserControl::Reload,
    ];

    pub fn id(self) -> u64 {
        match self {
            BrowserControl::Back => 1,
            BrowserControl::Forward => 2,
            BrowserControl::Up => 3,
            BrowserControl::NewFolder => 4,
            BrowserControl::NewWindow => 5,
            BrowserControl::Hidden => 6,
            BrowserControl::Preview => 7,
            BrowserControl::Reload => 8,
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            BrowserControl::Back => "\u{f004d}",
            BrowserControl::Forward => "\u{f0054}",
            BrowserControl::Up => "\u{f005d}",
            BrowserControl::NewFolder => "\u{f0257}",
            BrowserControl::NewWindow => "\u{f0334}",
            BrowserControl::Hidden => "\u{f178a}",
            BrowserControl::Preview => "\u{f0208}",
            BrowserControl::Reload => "\u{f0453}",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            BrowserControl::Back => "back",
            BrowserControl::Forward => "forward",
            BrowserControl::Up => "up",
            BrowserControl::NewFolder => "new folder",
            BrowserControl::NewWindow => "new window",
            BrowserControl::Hidden => "hidden files",
            BrowserControl::Preview => "preview",
            BrowserControl::Reload => "reload",
        }
    }
}

/// What a key press asked the app to do beyond the window's own state.
#[derive(Debug, Clone, PartialEq)]
pub enum BrowserKeyOutcome {
    None,
    Handled,
    ToggleHidden,
    NewFolderPrompt,
    NewWindow(String),
    TrashSelected,
    CopySelected,
    PasteClipboard,
    Open(RowAction),
}

/// What a header control click asked the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlOutcome {
    Handled,
    ToggleHidden,
    NewFolderPrompt,
    NewWindow(String),
}

/// Explicit widths for the resizable listing columns, shared with Portal.
pub use tinshell_ui::file_browser::ColumnWidths;

/// Inline rename editor shown in the status bar for the selected entry.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusRename {
    pub target_path: String,
    pub input: TextInput,
}

/// Open sibling-directory popup for one breadcrumb separator arrow.
pub use tinshell_ui::path_navigator::BreadcrumbPopupMenu as BreadcrumbMenu;
/// One sibling directory in a breadcrumb level popup.
pub use tinshell_ui::path_navigator::BreadcrumbSiblingEntry as BreadcrumbEntry;

/// Action behind one in-window confirmation popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingConfirmationKind {
    Trash {
        paths: Vec<String>,
        use_trash: bool,
    },
    RenameOverwrite {
        source_path: String,
        new_name: String,
        target_path: String,
    },
    PasteOverwrite {
        sources: Vec<String>,
        dest_dir: String,
        conflicts: Vec<String>,
    },
    DropOverwrite {
        sources: Vec<String>,
        dest_dir: String,
        conflicts: Vec<String>,
        action: DropAction,
    },
}

/// How a drop transfers its source entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropAction {
    Move,
    Copy,
}

/// In-window drag ghost painted while a Files drag is active.
#[derive(Debug, Clone, PartialEq)]
pub struct DragGhostVisual {
    pub x: f64,
    pub y: f64,
    pub emoji: &'static str,
    pub count: usize,
}

/// True for directories and symlinks that resolve to directories.
pub fn is_directory_entry(entry: &DirEntry) -> bool {
    entry.is_dir
        || (entry.is_symlink && std::fs::metadata(&entry.path).is_ok_and(|meta| meta.is_dir()))
}

/// Pending content-sized confirmation popup and its deferred action.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingConfirmation {
    pub popup: ConfirmPopup,
    pub kind: PendingConfirmationKind,
}

/// Kinetic scroll state for each scrollable browser surface.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FilesFlicks {
    pub path: FlickScroll,
    pub breadcrumb: FlickScroll,
    pub listing: FlickScroll,
    pub details: FlickScroll,
}

impl FilesFlicks {
    pub fn cancel_all(&mut self) {
        self.path.cancel();
        self.breadcrumb.cancel();
        self.listing.cancel();
        self.details.cancel();
    }

    pub fn is_active(&self) -> bool {
        self.path.is_active()
            || self.breadcrumb.is_active()
            || self.listing.is_active()
            || self.details.is_active()
    }

    pub fn next_deadline_ms(&self, now_ms: u64, framerate: f64) -> Option<u64> {
        [
            self.path.next_deadline_ms(now_ms as f64, framerate),
            self.breadcrumb.next_deadline_ms(now_ms as f64, framerate),
            self.listing.next_deadline_ms(now_ms as f64, framerate),
            self.details.next_deadline_ms(now_ms as f64, framerate),
        ]
        .into_iter()
        .flatten()
        .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
        .min()
    }
}

/// Breadcrumb popup retained while its close fade finishes.
pub use tinshell_ui::path_navigator::ClosingBreadcrumbPopup as ClosingBreadcrumbMenu;

/// Confirmation popup retained while its close fade finishes.
pub struct ClosingConfirmation {
    pub popup: ConfirmPopup,
    pub layout: ConfirmPopupLayout,
    pub fade: PopupFade,
}

/// Frame cadence and period for the pulsing drag-and-drop target glow.
pub const DROP_PULSE_FRAME_MS: u64 = 16;
pub const DROP_PULSE_PERIOD_MS: u64 = 1280;

/// Valid drag-and-drop target currently under the pointer in one window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DropHoverTarget {
    Row(usize),
    BreadcrumbSegment(usize),
    BreadcrumbPopupRow(usize),
    ListingBackground,
}

/// One browser window.
pub struct BrowserWindow {
    pub id: u64,
    pub key: String,
    pub title: String,
    pub frame: CardFrame,
    pub width: f64,
    pub height: f64,
    pub style: FilesStyle,
    pub home: String,
    pub data_home: String,
    pub path: String,
    pub items: Vec<DirEntry>,
    pub rows: Vec<DirEntry>,
    pub error: Option<String>,
    pub footer_flash: tinshell_ui::FooterFlash,
    pub caret_pulse: tinshell_ui::TextCaretPulse,
    pub generation: u64,
    pub loading: bool,
    pub destroyed: bool,
    pub focused: bool,
    pub order: SortOrder,
    pub policy: SortPolicy,
    pub show_hidden: bool,
    pub trash: TrashConfig,
    pub selection: Option<usize>,
    pub picked: BTreeSet<String>,
    pub selection_anchor: Option<String>,
    pub hover_row: Option<usize>,
    pub hover_segment: Option<usize>,
    pub hover_column: Option<SortKey>,
    pub breadcrumb_menu: Option<BreadcrumbMenu>,
    pub breadcrumb_fade: Option<PopupFade>,
    pub closing_breadcrumb_menu: Option<ClosingBreadcrumbMenu>,
    pub confirm_fade: Option<PopupFade>,
    pub closing_confirmation: Option<ClosingConfirmation>,
    pub now_ms: u64,
    pub hover_breadcrumb_menu_row: Option<usize>,
    pub hover_status_name: bool,
    pub column_widths: ColumnWidths,
    pub status_rename: Option<StatusRename>,
    pub pending_confirmation: Option<PendingConfirmation>,
    pub drag_ghost: Option<DragGhostVisual>,
    pub drop_target: Option<DropHoverTarget>,
    pub drop_accepts_uri_list: bool,
    pub(crate) drop_pulse_elapsed_ms: u64,
    pub(crate) drop_pulse_last_tick_ms: Option<u64>,
    pub(crate) drop_pulse_deadline_ms: Option<u64>,
    pub free_space: Option<FreeSpace>,
    pub back_stack: Vec<String>,
    pub forward_stack: Vec<String>,
    pub pending_reveal: Option<String>,
    pub pending_selection_path: Option<String>,
    pub pending_selection_row: Option<usize>,
    pub pending_scroll_offset: Option<f64>,
    pub pending_preview_item: Option<String>,
    pub path_bar: PathBarState,
    pub path_scroll: Option<f64>,
    pub(crate) path_autofill: PathAutofill,
    pub(crate) rename_autofill: PathAutofill,
    pub scroll: tinshell_ui::ScrollState,
    pub flicks: FilesFlicks,
    pub listing_scrollbar: Scrollbar,
    listing_scrollbar_hovered: bool,
    pub preview: PreviewView,
    pub preview_session: PreviewSession,
    pub preview_settings: PreviewSettings,
    pub header_state: CardHeaderState,
    pub hover_control: Option<BrowserControl>,
    pub pressed_control: Option<BrowserControl>,
    pub swipe_glow: Option<SwipeDirection>,
    pub tooltip: Option<BrowserControl>,
    pub tooltip_since: Option<Instant>,
    pub path_tooltip: Option<usize>,
    pub path_tooltip_since: Option<Instant>,
    pub(crate) menu_frost_cache: std::cell::RefCell<Option<PopupSurfaceCache>>,
    pub(crate) confirm_frost_cache: std::cell::RefCell<Option<PopupSurfaceCache>>,
    pub(crate) render_cache: std::cell::RefCell<crate::render::BrowserRenderCache>,
    pub(crate) rows_revision: u64,
    pub(crate) selection_revision: u64,
    pub status: CardStatusBar,
    pub monitor: DirectoryMonitor,
    pub debounce: ReloadDebounce,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

impl BrowserWindow {
    /// Build one window for `path`; the caller starts the listing with
    /// [`BrowserWindow::start_listing`].
    pub fn new(id: u64, path: impl Into<String>, options: BrowserOptions) -> Self {
        let path = path.into();
        let frame = CardFrame::new(
            CardFrameSpec::new("files", "files", options.width, options.height)
                .min_size(520.0, 360.0),
        );
        let mut frame = frame;
        frame.set_title(path.clone());
        let mut path_bar = PathBarState::new();
        path_bar.set_path(path.clone());
        let preview_session = PreviewSession::seeded(options.preview_settings);
        let mut preview = PreviewView::new();
        preview.sync_layout(preview_session, options.preview_settings);
        let monitor = DirectoryMonitor::new(&path);
        let path_autofill = PathAutofill::new(std::path::PathBuf::from(&options.home));
        let rename_autofill = PathAutofill::for_directory(
            std::path::PathBuf::from(&options.home),
            std::path::PathBuf::from(&path),
        );
        let key = format!("files-{id}");
        let mut window = Self {
            id,
            key: key.clone(),
            title: key,
            frame,
            width: options.width,
            height: options.height,
            style: options.style,
            home: options.home,
            data_home: options.data_home,
            path,
            items: Vec::new(),
            rows: Vec::new(),
            error: None,
            footer_flash: tinshell_ui::FooterFlash::default(),
            caret_pulse: tinshell_ui::TextCaretPulse::default(),
            generation: 0,
            loading: false,
            destroyed: false,
            focused: true,
            order: SortOrder::default(),
            policy: options.policy,
            show_hidden: options.show_hidden,
            trash: options.trash,
            selection: None,
            picked: BTreeSet::new(),
            selection_anchor: None,
            hover_row: None,
            hover_segment: None,
            hover_column: None,
            breadcrumb_menu: None,
            breadcrumb_fade: None,
            closing_breadcrumb_menu: None,
            confirm_fade: None,
            closing_confirmation: None,
            now_ms: 0,
            hover_breadcrumb_menu_row: None,
            hover_status_name: false,
            column_widths: ColumnWidths::default(),
            status_rename: None,
            pending_confirmation: None,
            drag_ghost: None,
            drop_target: None,
            drop_accepts_uri_list: false,
            drop_pulse_elapsed_ms: 0,
            drop_pulse_last_tick_ms: None,
            drop_pulse_deadline_ms: None,
            free_space: None,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            pending_reveal: None,
            pending_selection_path: None,
            pending_selection_row: None,
            pending_scroll_offset: None,
            pending_preview_item: None,
            path_bar,
            path_scroll: None,
            path_autofill,
            rename_autofill,
            scroll: tinshell_ui::ScrollState::default(),
            flicks: FilesFlicks::default(),
            listing_scrollbar: Scrollbar::new(crate::render::listing_scrollbar_spec()),
            listing_scrollbar_hovered: false,
            preview,
            preview_session,
            preview_settings: options.preview_settings,
            header_state: CardHeaderState::default(),
            hover_control: None,
            pressed_control: None,
            swipe_glow: None,
            tooltip: None,
            tooltip_since: None,
            path_tooltip: None,
            path_tooltip_since: None,
            menu_frost_cache: std::cell::RefCell::new(None),
            confirm_frost_cache: std::cell::RefCell::new(None),
            render_cache: std::cell::RefCell::new(crate::render::BrowserRenderCache::default()),
            rows_revision: 0,
            selection_revision: 0,
            status: CardStatusBar::new(),
            monitor,
            debounce: ReloadDebounce::new(options.reload_debounce_ms),
            cancel: None,
        };
        window.update_status();
        window
    }

    /// Query free space and start the first listing for the current path.
    pub fn start_listing(&mut self, hub: &ListingHub) {
        self.free_space = free_space(&self.path);
        self.monitor = DirectoryMonitor::new(&self.path);
        self.reload(hub);
    }

    pub fn is_full(&self) -> bool {
        self.preview.is_full()
    }

    fn cancel_listing(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn start_worker(&mut self, hub: &ListingHub) {
        self.loading = true;
        match hub.start(self.id, self.generation, &self.path) {
            Ok(cancel) => self.cancel = Some(cancel),
            Err(message) => {
                self.loading = false;
                self.set_error(Some(message));
            }
        }
    }

    /// Re-enumerate the current directory.
    pub fn reload(&mut self, hub: &ListingHub) {
        if self.destroyed {
            return;
        }
        self.generation += 1;
        self.cancel_listing();
        self.debounce.cancel();
        self.start_worker(hub);
    }

    /// Open the sibling-directory popup for one breadcrumb separator arrow.
    pub fn open_breadcrumb_menu(&mut self, arrow_index: usize) {
        let Some(menu) =
            tinshell_ui::path_navigator::open_breadcrumb_popup(&self.path_bar.items(), arrow_index)
        else {
            return;
        };
        self.hover_breadcrumb_menu_row = None;
        self.closing_breadcrumb_menu = None;
        self.menu_frost_cache.borrow_mut().take();
        self.breadcrumb_fade = Some(PopupFade::opening(self.now_ms));
        self.breadcrumb_menu = Some(menu);
    }

    pub fn close_breadcrumb_menu(&mut self) {
        let layout = crate::render::compute_layout(self).breadcrumb_menu;
        let Some(menu) = self.breadcrumb_menu.take() else {
            self.breadcrumb_fade = None;
            self.hover_breadcrumb_menu_row = None;
            return;
        };
        if let Some(layout) = layout {
            self.closing_breadcrumb_menu = Some(
                tinshell_ui::path_navigator::closing_breadcrumb_popup(menu, layout, self.now_ms),
            );
        }
        self.breadcrumb_fade = None;
        self.hover_breadcrumb_menu_row = None;
    }

    pub fn breadcrumb_menu_interactive(&self) -> bool {
        tinshell_ui::path_navigator::breadcrumb_popup_interactive(
            self.breadcrumb_menu.as_ref(),
            self.breadcrumb_fade.as_ref(),
        )
    }

    pub fn confirmation_interactive(&self) -> bool {
        self.pending_confirmation.is_some()
            && self.confirm_fade.as_ref().is_none_or(|fade| {
                !matches!(
                    fade.phase,
                    tinshell_ui::popup_surface::PopupFadePhase::Closing
                        | tinshell_ui::popup_surface::PopupFadePhase::Closed
                )
            })
    }

    /// True when one of the inline text fields owns the caret.
    pub fn caret_focused(&self) -> bool {
        self.path_bar.is_editing() || self.status_rename.is_some()
    }

    pub fn popup_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        [
            tinshell_ui::path_navigator::breadcrumb_popup_deadline_ms(
                self.breadcrumb_fade.as_ref(),
                self.closing_breadcrumb_menu.as_ref(),
                now_ms,
            ),
            self.confirm_fade
                .and_then(|fade| fade.next_deadline_ms(now_ms)),
            self.closing_confirmation
                .as_ref()
                .and_then(|closing| closing.fade.next_deadline_ms(now_ms)),
            self.footer_flash.next_deadline_ms(now_ms),
            self.caret_focused()
                .then(|| self.caret_pulse.next_deadline_ms(now_ms))
                .flatten(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Show a resolved path without touching history.
    pub fn set_path(&mut self, path: &str, hub: &ListingHub) {
        if self.destroyed {
            return;
        }
        self.close_breadcrumb_menu();
        self.cancel_listing();
        self.generation += 1;
        self.debounce.cancel();
        self.path = path.to_string();
        self.drag_ghost = None;
        self.clear_drop_hover();
        let _ = self.take_pending_confirmation_for_fade();
        self.path_autofill.reset();
        self.rename_autofill
            .set_base_dir(Some(std::path::PathBuf::from(path)));
        self.listing_scrollbar = Scrollbar::new(crate::render::listing_scrollbar_spec());
        self.listing_scrollbar_hovered = false;
        self.monitor = DirectoryMonitor::new(path);
        self.free_space = free_space(path);
        self.frame.set_title(path);
        self.path_bar.set_path(path);
        self.path_scroll = None;
        self.start_worker(hub);
    }

    /// Navigate to a path, recording history.
    pub fn navigate(&mut self, path: &str, hub: &ListingHub) {
        if path == self.path {
            return;
        }
        if !self.path.is_empty() {
            self.back_stack.push(self.path.clone());
        }
        self.forward_stack.clear();
        self.set_path(path, hub);
    }

    pub fn back(&mut self, hub: &ListingHub) {
        let Some(target) = self.back_stack.pop() else {
            return;
        };
        self.forward_stack.push(self.path.clone());
        self.set_path(&target, hub);
    }

    pub fn forward(&mut self, hub: &ListingHub) {
        let Some(target) = self.forward_stack.pop() else {
            return;
        };
        self.back_stack.push(self.path.clone());
        self.set_path(&target, hub);
    }

    pub fn up(&mut self, hub: &ListingHub) {
        if !self.can_go_up() {
            return;
        }
        let parent = dirname(&self.path);
        self.navigate(&parent, hub);
    }

    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward_stack.is_empty()
    }

    pub fn can_go_up(&self) -> bool {
        !is_filesystem_root(&self.path) && dirname(&self.path) != self.path
    }

    /// Navigate from a typed path after resolving and checking it.
    pub fn commit_typed_path(&mut self, text: &str, hub: &ListingHub) -> bool {
        let target = absolute_path(text, &self.home);
        if let Err(error) = check_dir(&target) {
            let message = if error.is_empty() {
                "cannot open directory".to_string()
            } else {
                error
            };
            self.set_error(Some(message));
            return false;
        }
        self.navigate(&target, hub);
        true
    }

    /// Apply a finished background listing. Stale generations are discarded.
    pub fn apply_listing(&mut self, message: ListingMessage) {
        if self.destroyed || message.window_id != self.id || message.generation != self.generation {
            return;
        }
        self.loading = false;
        match message.result {
            Ok(items) => {
                self.items = items;
                self.error = None;
                if self.footer_flash.kind() == Some(tinshell_ui::FooterMessageKind::Error) {
                    self.footer_flash.clear();
                }
            }
            Err(crate::fs::ListError::Cancelled) => return,
            Err(crate::fs::ListError::Failed(message)) => {
                self.items.clear();
                self.error = Some(message.clone());
                self.footer_flash.set_error(message);
            }
        }
        self.rerender();
    }

    /// Set the valid drag-and-drop hover target and restart the pulse only when
    /// the target changes. Returns true when the target changed.
    pub fn set_drop_hover(&mut self, target: Option<DropHoverTarget>, now_ms: u64) -> bool {
        if target == self.drop_target {
            if target.is_some() && self.drop_pulse_deadline_ms.is_none() {
                self.drop_pulse_last_tick_ms = Some(now_ms);
                self.drop_pulse_deadline_ms = Some(now_ms.saturating_add(DROP_PULSE_FRAME_MS));
                return true;
            }
            return false;
        }
        self.drop_target = target;
        self.drop_pulse_elapsed_ms = 0;
        if target.is_some() {
            self.drop_pulse_last_tick_ms = Some(now_ms);
            self.drop_pulse_deadline_ms = Some(now_ms.saturating_add(DROP_PULSE_FRAME_MS));
        } else {
            self.drop_pulse_last_tick_ms = None;
            self.drop_pulse_deadline_ms = None;
        }
        true
    }

    /// Clear the drop hover target, payload acceptance and pulse timer.
    pub fn clear_drop_hover(&mut self) {
        self.drop_target = None;
        self.drop_accepts_uri_list = false;
        self.drop_pulse_elapsed_ms = 0;
        self.drop_pulse_last_tick_ms = None;
        self.drop_pulse_deadline_ms = None;
    }

    /// Next drop-target pulse frame deadline while a valid target is hovered.
    pub fn drop_pulse_deadline_ms(&self) -> Option<u64> {
        if self.destroyed || self.drop_target.is_none() {
            return None;
        }
        self.drop_pulse_deadline_ms
    }

    /// Current pulse phase in `0.0..1.0`.
    pub fn drop_pulse_phase(&self) -> f64 {
        self.drop_pulse_elapsed_ms as f64 / DROP_PULSE_PERIOD_MS as f64
    }

    /// Current white glow opacity for a hovered drop target.
    pub fn drop_pulse_alpha(&self) -> f64 {
        let wave = 0.5 + 0.5 * (std::f64::consts::TAU * self.drop_pulse_phase()).cos();
        0.45 + 0.55 * wave
    }

    fn tick_drop_pulse(&mut self, now_ms: u64) {
        if self.drop_target.is_none() || self.destroyed {
            self.drop_pulse_elapsed_ms = 0;
            self.drop_pulse_last_tick_ms = None;
            self.drop_pulse_deadline_ms = None;
            return;
        }
        let last = self.drop_pulse_last_tick_ms.unwrap_or(now_ms);
        let elapsed = now_ms.saturating_sub(last);
        self.drop_pulse_last_tick_ms = Some(now_ms);
        self.drop_pulse_elapsed_ms = (self.drop_pulse_elapsed_ms + elapsed) % DROP_PULSE_PERIOD_MS;
        self.drop_pulse_deadline_ms = Some(now_ms.saturating_add(DROP_PULSE_FRAME_MS));
    }

    /// Release playback/decoded state and mark the window destroyed.
    pub fn teardown(&mut self) {
        if self.destroyed {
            return;
        }
        self.destroyed = true;
        self.cancel_listing();
        self.monitor.cancel();
        self.debounce.cancel();
        self.menu_frost_cache.borrow_mut().take();
        self.confirm_frost_cache.borrow_mut().take();
        self.pending_confirmation = None;
        self.drag_ghost = None;
        self.clear_drop_hover();
        self.breadcrumb_menu = None;
        self.breadcrumb_fade = None;
        self.closing_breadcrumb_menu = None;
        self.confirm_fade = None;
        self.closing_confirmation = None;
        *self.render_cache.borrow_mut() = crate::render::BrowserRenderCache::default();
        self.rows_revision = self.rows_revision.wrapping_add(1);
        self.preview.clear();
        self.items.clear();
        self.rows.clear();
        self.picked.clear();
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.selection_anchor = None;
        self.rows.shrink_to_fit();
        self.items.shrink_to_fit();
        self.frame.close();
        self.frame.destroy();
    }
}

/// Open browser windows, oldest first.
pub struct BrowserRegistry {
    windows: Vec<BrowserWindow>,
    active: Option<u64>,
    next_id: u64,
}

impl Default for BrowserRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserRegistry {
    pub fn new() -> Self {
        Self {
            windows: Vec::new(),
            active: None,
            next_id: 1,
        }
    }

    pub fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn reserve_id(&mut self, id: u64) {
        if id >= self.next_id {
            self.next_id = id + 1;
        }
    }

    pub fn push(&mut self, window: BrowserWindow) {
        let id = window.id;
        self.windows.push(window);
        self.active = Some(id);
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    pub fn active_id(&self) -> Option<u64> {
        self.active
    }

    pub fn focus(&mut self, id: u64) {
        if self.windows.iter().any(|window| window.id == id) {
            self.active = Some(id);
        }
    }

    pub fn active(&self) -> Option<&BrowserWindow> {
        self.active
            .and_then(|id| self.windows.iter().find(|window| window.id == id))
            .or_else(|| self.windows.last())
    }

    pub fn active_mut(&mut self) -> Option<&mut BrowserWindow> {
        let id = self
            .active
            .filter(|id| self.windows.iter().any(|window| window.id == *id))
            .or_else(|| self.windows.last().map(|window| window.id));
        id.and_then(|id| self.windows.iter_mut().find(|window| window.id == id))
    }

    pub fn get(&self, id: u64) -> Option<&BrowserWindow> {
        self.windows.iter().find(|window| window.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut BrowserWindow> {
        self.windows.iter_mut().find(|window| window.id == id)
    }

    pub fn windows(&self) -> &[BrowserWindow] {
        &self.windows
    }

    pub fn windows_mut(&mut self) -> &mut [BrowserWindow] {
        &mut self.windows
    }

    /// Remove one window after teardown, moving focus to the newest survivor.
    pub fn remove(&mut self, id: u64) -> Option<BrowserWindow> {
        let index = self.windows.iter().position(|window| window.id == id)?;
        let window = self.windows.remove(index);
        if self.active == Some(id) {
            self.active = self.windows.last().map(|window| window.id);
        }
        Some(window)
    }

    /// Close the active window through its teardown path.
    pub fn close_active(&mut self) -> bool {
        let Some(id) = self.active().map(|window| window.id) else {
            return false;
        };
        if let Some(mut window) = self.remove(id) {
            window.teardown();
        }
        true
    }

    /// Close every window.
    pub fn close_all(&mut self) {
        let ids: Vec<u64> = self.windows.iter().map(|window| window.id).collect();
        for id in ids {
            if let Some(mut window) = self.remove(id) {
                window.teardown();
            }
        }
        self.active = None;
    }

    pub fn set_error_for(&mut self, id: u64, message: impl Into<String>) {
        if let Some(window) = self.get_mut(id) {
            window.set_error(Some(message.into()));
        }
    }

    pub fn apply_listing(&mut self, message: ListingMessage) {
        if let Some(window) = self.get_mut(message.window_id) {
            window.apply_listing(message);
        }
    }
}

#[cfg(test)]
mod tests;
