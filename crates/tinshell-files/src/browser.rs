//! Browser window state, navigation history, selection, shortcuts and the
//! multi-window registry.

use std::collections::BTreeSet;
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
    DirEntry, FreeSpace, SortKey, SortOrder, SortPolicy, absolute_path, basename, check_dir,
    clean_name, copy_path, delete_path, dirname, free_space, is_filesystem_root, mkdir_path,
    rename_path, rename_path_overwrite, rename_target_conflict, trash_path,
};
use crate::listing::{DirectoryMonitor, ListingHub, ListingMessage, ReloadDebounce};
use crate::preview::{PreviewSession, PreviewSettings, PreviewStore, PreviewView};
use crate::style::FilesStyle;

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

    /// Poll the background preview worker.
    pub fn poll_preview(&mut self) -> bool {
        if self.destroyed {
            return false;
        }
        self.preview.poll_loading()
    }

    /// Next preview loading or animation deadline for this window.
    pub fn preview_deadline_ms(&self) -> Option<u64> {
        if self.destroyed {
            return None;
        }
        let visible = self.focused && self.preview.enabled;
        self.preview.next_deadline_ms_for(visible)
    }

    /// Reveal a hovered header control or root path tooltip after the delay.
    pub fn update_tooltip(&mut self) {
        if let Some(control) = self.hover_control {
            self.path_tooltip = None;
            if self.tooltip == Some(control) {
                return;
            }
            if self
                .tooltip_since
                .is_some_and(|since| since.elapsed() >= Duration::from_millis(350))
            {
                self.tooltip = Some(control);
            }
            return;
        }
        self.tooltip = None;
        let Some(index) = self.hover_segment else {
            self.path_tooltip = None;
            return;
        };
        let is_home = matches!(
            self.path_bar.items().get(index),
            Some(tinshell_ui::card::PathBarItem::Segment(segment)) if segment.target == "/"
        );
        if !is_home {
            self.path_tooltip = None;
            return;
        }
        if self.path_tooltip == Some(index) {
            return;
        }
        if self
            .path_tooltip_since
            .is_some_and(|since| since.elapsed() >= Duration::from_millis(350))
        {
            self.path_tooltip = Some(index);
        }
    }

    /// Cancel every kinetic glide for this window.
    pub fn cancel_flicks(&mut self) {
        self.flicks.cancel_all();
    }

    /// Advance kinetic glides and return true when a scroll offset moved.
    pub fn advance_flicks(&mut self, now_ms: u64) -> bool {
        if self.destroyed || !self.flicks.is_active() {
            return false;
        }
        let layout = crate::render::compute_layout(self);
        let now = now_ms as f64;
        let mut moved = false;
        let path_max = layout.path_scroll.max_offset;
        if self.flicks.path.is_active() {
            let mut offset = self
                .path_scroll
                .unwrap_or(layout.path_scroll.offset)
                .clamp(0.0, path_max);
            let before = offset;
            self.flicks.path.advance(now, |dx, dy| {
                let delta = if dx != 0.0 { dx } else { dy };
                let next = (offset + delta).clamp(0.0, path_max);
                let applied = next - offset;
                offset = next;
                (
                    if dx != 0.0 { applied } else { 0.0 },
                    if dy != 0.0 { applied } else { 0.0 },
                )
            });
            if (offset - before).abs() > f64::EPSILON {
                self.path_scroll = Some(offset);
                self.hover_segment = None;
                self.path_tooltip = None;
                self.close_breadcrumb_menu();
                moved = true;
            }
        }
        if let Some(menu_layout) = layout.breadcrumb_menu.clone()
            && let Some(menu) = self.breadcrumb_menu.as_mut()
        {
            let mut vertical = menu.scroll_offset;
            let mut horizontal = menu.horizontal_scroll_offset;
            let (max_v, max_h) = (menu_layout.max_scroll, menu_layout.max_horizontal_scroll);
            let before = (vertical, horizontal);
            let _ = self.flicks.breadcrumb.advance(now, |dx, dy| {
                let mut applied_x = 0.0;
                let mut applied_y = 0.0;
                if dx != 0.0 && max_h > 0.0 {
                    let next = (horizontal + dx).clamp(0.0, max_h);
                    applied_x = next - horizontal;
                    horizontal = next;
                }
                if dy != 0.0 {
                    let next = (vertical + dy).clamp(0.0, max_v);
                    applied_y = next - vertical;
                    vertical = next;
                }
                (applied_x, applied_y)
            });
            if (vertical - before.0).abs() > f64::EPSILON
                || (horizontal - before.1).abs() > f64::EPSILON
            {
                menu.scroll_offset = vertical;
                menu.horizontal_scroll_offset = horizontal;
                moved = true;
            }
        }
        if self.flicks.listing.is_active() {
            let before = self.scroll.offset;
            let _ = self
                .flicks
                .listing
                .advance_scroll_state(&mut self.scroll, now);
            if (self.scroll.offset - before).abs() > f64::EPSILON {
                self.hover_row = None;
                self.note_listing_scrollbar_activity(now_ms);
                moved = true;
            }
        }
        if self.flicks.details.is_active()
            && let Some(preview_layout) = layout.preview.as_ref()
        {
            let viewport = preview_layout
                .details
                .map(|rect| rect.height)
                .unwrap_or(0.0);
            self.preview
                .details_scroll
                .resize(preview_layout.details_content_height, viewport);
            let before = self.preview.details_scroll.offset;
            let _ = self
                .flicks
                .details
                .advance_scroll_state(&mut self.preview.details_scroll, now);
            if (self.preview.details_scroll.offset - before).abs() > f64::EPSILON {
                moved = true;
            }
        }
        moved
    }

    /// Next kinetic frame or gesture-release deadline for this window.
    pub fn flick_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.flicks.next_deadline_ms(now_ms, 60.0)
    }

    /// Advance the directory monitor, debounce timer and loading ellipsis.
    pub fn tick(&mut self, now_ms: u64, hub: &ListingHub) {
        if self.destroyed {
            return;
        }
        self.advance_flicks(now_ms);
        self.now_ms = now_ms;
        if self.footer_flash.tick(now_ms) {
            self.update_status();
        }
        let dismissed = tinshell_ui::path_navigator::tick_breadcrumb_popup_fade(
            &mut self.breadcrumb_fade,
            &mut self.closing_breadcrumb_menu,
            now_ms,
        );
        if dismissed && self.breadcrumb_menu.is_none() {
            self.menu_frost_cache.borrow_mut().take();
        }
        if let Some(fade) = self.confirm_fade.as_mut() {
            fade.tick(now_ms);
        }
        let mut close_confirmation = false;
        if let Some(closing) = self.closing_confirmation.as_mut() {
            closing.fade.tick(now_ms);
            close_confirmation =
                closing.fade.phase == tinshell_ui::popup_surface::PopupFadePhase::Closed;
        }
        if close_confirmation {
            self.closing_confirmation = None;
            if self.pending_confirmation.is_none() {
                self.confirm_frost_cache.borrow_mut().take();
            }
        }
        self.preview.tick_loading(now_ms);
        let animation_visible = self.focused && self.preview.enabled;
        self.preview.tick_animation(now_ms, animation_visible);
        self.tick_drop_pulse(now_ms);
        self.listing_scrollbar.tick(now_ms as f64);
        self.update_tooltip();
        if self.monitor.changed(now_ms) {
            self.debounce.schedule(now_ms);
        }
        if self.debounce.due(now_ms) {
            self.reload(hub);
        }
    }

    /// Apply live config, state and preview settings to this window.
    pub fn sync_live(
        &mut self,
        policy: SortPolicy,
        show_hidden: bool,
        preview_settings: PreviewSettings,
        trash: TrashConfig,
    ) {
        if self.destroyed {
            return;
        }
        let view_changed = self.policy != policy || self.show_hidden != show_hidden;
        let preview_changed = self.preview_settings != preview_settings;
        self.policy = policy;
        self.show_hidden = show_hidden;
        self.trash = trash;
        self.preview_settings = preview_settings;
        if view_changed {
            self.rerender();
        } else if preview_changed {
            self.sync_preview_layout();
            self.follow_preview();
            self.update_status();
        }
    }

    pub fn set_show_hidden(&mut self, show_hidden: bool) {
        if self.show_hidden == show_hidden {
            return;
        }
        self.show_hidden = show_hidden;
        self.rerender();
    }

    pub(crate) fn sync_preview_layout(&mut self) {
        self.preview
            .sync_layout(self.preview_session, self.preview_settings);
    }

    pub(crate) fn follow_preview(&mut self) {
        if !self.preview.enabled {
            self.preview.clear();
            return;
        }
        let selected = self.selected().cloned();
        self.preview.follow(selected.as_ref());
    }

    /// Re-filter and sort the cached listing, then restore selection.
    pub fn rerender(&mut self) {
        if self.destroyed {
            return;
        }
        let prev_path = self.selected().map(|entry| entry.path.clone());
        let consume_restore = !self.loading;
        let restore_path = if consume_restore {
            self.pending_selection_path.clone()
        } else {
            None
        };
        let restore_row = if consume_restore {
            self.pending_selection_row
        } else {
            None
        };
        let visible = self.policy.visible_columns();
        if !visible.contains(&self.order.key) {
            self.order.key = SortKey::Name;
        }
        self.rows.clear();
        self.rows.extend(
            self.items
                .iter()
                .filter(|entry| self.show_hidden || !entry.hidden)
                .cloned(),
        );
        let order = self.order;
        let policy = self.policy;
        self.rows
            .sort_by(|left, right| policy.compare(left, right, order));
        self.rows_revision = self.rows_revision.wrapping_add(1);
        self.sync_preview_layout();
        let mut next = None;
        if let Some(target) = self.pending_reveal.take() {
            next = self.rows.iter().position(|entry| entry.path == target);
        }
        if next.is_none()
            && let Some(target) = restore_path.as_deref()
        {
            next = self.rows.iter().position(|entry| entry.path == target);
        }
        if next.is_none()
            && let Some(row) = restore_row
            && !self.rows.is_empty()
        {
            next = Some(row.min(self.rows.len() - 1));
        }
        if next.is_none()
            && let Some(prev) = prev_path
        {
            next = self.rows.iter().position(|entry| entry.path == prev);
        }
        if next.is_none() && !self.rows.is_empty() {
            next = Some(0);
        }
        self.selection = next;
        self.picked.clear();
        self.selection_anchor = None;
        if let Some(entry) = next.and_then(|index| self.rows.get(index)) {
            self.picked.insert(entry.path.clone());
            self.selection_anchor = Some(entry.path.clone());
        }
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.hover_row = None;
        self.update_scroll_bounds();
        if consume_restore {
            self.pending_selection_path = None;
            self.pending_selection_row = None;
            if let Some(offset) = self.pending_scroll_offset.take() {
                self.scroll.scroll_to(offset.max(0.0));
            }
        }
        self.follow_preview();
        if consume_restore {
            let item = self.pending_preview_item.take();
            if self.preview.enabled
                && let Some(item) = item
                && let Some(entry) = self.rows.iter().find(|entry| entry.path == item).cloned()
            {
                self.preview.follow(Some(&entry));
            }
        }
        self.update_status();
    }

    fn viewport_height(&self) -> f64 {
        (self.height - HEADER_HEIGHT - STATUS_HEIGHT - COLUMN_HEADER_HEIGHT).max(0.0)
    }

    /// Wake the auto-retractible listing scrollbar after scroll activity.
    pub fn note_listing_scrollbar_activity(&mut self, now_ms: u64) {
        self.listing_scrollbar.note_activity(now_ms as f64);
    }

    /// Update listing scrollbar hover/proximity state at `now_ms`.
    pub fn set_listing_scrollbar_pointer(&mut self, near: bool, hovered: bool, now_ms: u64) {
        self.listing_scrollbar_hovered = near || hovered;
        self.listing_scrollbar
            .set_pointer(near, hovered, now_ms as f64);
    }

    /// Test pointer proximity against the listing slim scrollbar strip.
    pub(crate) fn update_listing_scrollbar_pointer(&mut self, x: f64, y: f64, now_ms: u64) {
        let near = crate::render::compute_layout(self)
            .list
            .is_some_and(|list| {
                let viewport = crate::render::listing_scrollbar_viewport(list);
                let zone = self.listing_scrollbar.hover_rect(viewport);
                x >= zone.x && x < zone.right() && y >= zone.y && y < zone.bottom()
            });
        self.set_listing_scrollbar_pointer(near, near, now_ms);
    }

    pub fn listing_scrollbar_hovered(&self) -> bool {
        self.listing_scrollbar_hovered
    }

    /// Next deadline that advances or hides the shared listing scrollbar.
    pub fn listing_scrollbar_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.listing_scrollbar
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    /// Scroll the listing and show the shared scrollbar for the idle window.
    pub(crate) fn scroll_listing_by(&mut self, dy: f64, now_ms: u64) -> bool {
        let moved = self.scroll.scroll_by(dy);
        if moved {
            self.hover_row = None;
            self.note_listing_scrollbar_activity(now_ms);
        }
        moved
    }

    fn update_scroll_bounds(&mut self) {
        let content = self.rows.len() as f64 * ROW_HEIGHT;
        let viewport = self.viewport_height();
        self.scroll.resize(content, viewport);
    }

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

    fn multi_selection_for(&self, primary: &str) -> bool {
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

    /// Begin inline renaming of the selected entry in the status bar.
    pub fn begin_status_rename(&mut self) -> bool {
        if self.error.is_some() {
            return false;
        }
        let Some(entry) = self.selected().cloned() else {
            return false;
        };
        let mut input = TextInput::with_text(entry.display_name);
        input.select_all();
        self.rename_autofill
            .set_base_dir(Some(std::path::PathBuf::from(&self.path)));
        self.rename_autofill.reset();
        self.status_rename = Some(StatusRename {
            target_path: entry.path,
            input,
        });
        self.caret_pulse.touch(self.now_ms);
        true
    }

    pub fn cancel_status_rename(&mut self) {
        self.status_rename = None;
        self.rename_autofill.reset();
    }

    /// Leave path-edit mode and restore breadcrumbs.
    pub fn blur_path_edit(&mut self) {
        if self.path_bar.is_editing() {
            self.path_bar.end_edit();
        }
        self.path_autofill.reset();
    }

    pub fn reset_path_autofill(&mut self) {
        self.path_autofill.reset();
    }

    pub fn reset_rename_autofill(&mut self) {
        self.rename_autofill.reset();
    }

    /// Cancel inline status rename on blur.
    pub fn blur_status_rename(&mut self) {
        if self.status_rename.is_some() {
            self.cancel_status_rename();
        }
    }

    /// Blur every active text input and restore listing keyboard focus.
    pub fn blur_text_inputs(&mut self) {
        self.blur_path_edit();
        self.blur_status_rename();
        self.clear_confirmation_glow();
    }

    /// Clear confirmation hover and armed key-press glow without closing it.
    pub fn clear_confirmation_glow(&mut self) {
        if let Some(pending) = self.pending_confirmation.as_mut() {
            pending.popup.clear_transient();
        }
    }

    /// Commit the status-bar rename through the existing rename path. Invalid
    /// or conflicting names keep the entry unchanged and surface the error.
    pub fn commit_status_rename(&mut self, hub: &ListingHub) -> bool {
        let Some(rename) = self.status_rename.take() else {
            return false;
        };
        self.rename_autofill.reset();
        if self.selected().map(|entry| entry.path.as_str()) != Some(rename.target_path.as_str()) {
            return false;
        }
        let name = rename.input.text().to_string();
        match self.rename_selected(&name, hub) {
            Ok(()) => true,
            Err(error) => {
                self.set_error(Some(error));
                false
            }
        }
    }

    fn handle_status_rename_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        hub: &ListingHub,
    ) -> BrowserKeyOutcome {
        if modifiers.alt || modifiers.super_key {
            return BrowserKeyOutcome::None;
        }
        if modifiers.ctrl
            && !matches!(
                key,
                Key::Character('a' | 'A' | 'c' | 'C' | 'x' | 'X' | 'v' | 'V')
                    | Key::Backspace
                    | Key::Delete
                    | Key::Left
                    | Key::Right
            )
        {
            return BrowserKeyOutcome::None;
        }
        if key == Key::Tab && !modifiers.ctrl {
            let text = self
                .status_rename
                .as_ref()
                .map(|rename| rename.input.text().to_string())
                .unwrap_or_default();
            if let Some(result) = self.rename_autofill.on_tab(&text, modifiers.shift) {
                if let Some(rename) = self.status_rename.as_mut() {
                    Self::apply_autofill(&mut rename.input, result);
                }
                return BrowserKeyOutcome::Handled;
            }
            return BrowserKeyOutcome::None;
        }
        if key == Key::Right && !modifiers.ctrl && !modifiers.shift {
            let text = self
                .status_rename
                .as_ref()
                .map(|rename| rename.input.text().to_string())
                .unwrap_or_default();
            if let Some(result) = self.rename_autofill.on_accept(&text) {
                if let Some(rename) = self.status_rename.as_mut() {
                    Self::apply_autofill(&mut rename.input, result);
                }
                return BrowserKeyOutcome::Handled;
            }
            self.rename_autofill.reset();
        }
        match key {
            Key::Enter => {
                self.commit_status_rename(hub);
                BrowserKeyOutcome::Handled
            }
            Key::Escape => {
                self.cancel_status_rename();
                BrowserKeyOutcome::Handled
            }
            other => {
                let mut clipboard = tinshell_ui::SystemTextClipboard;
                let mut handled = false;
                if let Some(rename) = self.status_rename.as_mut() {
                    handled =
                        rename
                            .input
                            .handle_key_with_clipboard(&other, &modifiers, &mut clipboard);
                }
                if handled {
                    self.caret_pulse.touch(self.now_ms);
                    let text = self
                        .status_rename
                        .as_ref()
                        .map(|rename| rename.input.text().to_string())
                        .unwrap_or_default();
                    if matches!(
                        other,
                        Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End
                    ) {
                        self.rename_autofill.reset();
                    } else {
                        self.rename_autofill.on_input(&text);
                    }
                }
                BrowserKeyOutcome::Handled
            }
        }
    }

    pub fn empty_text(&self) -> &'static str {
        if self.error.is_some() {
            "cannot read this folder"
        } else {
            "empty folder"
        }
    }

    pub fn update_status(&mut self) {
        self.status.set_text(self.status_text());
    }

    /// Create a directory in the current directory.
    pub fn mkdir(&mut self, name: &str, hub: &ListingHub) -> Result<(), String> {
        let clean = clean_name(name);
        if clean.is_empty() {
            return Err("invalid name".to_string());
        }
        let target = crate::fs::join(&self.path, &clean);
        mkdir_path(&target)?;
        self.reload(hub);
        Ok(())
    }

    /// Rename the selected entry; collisions open a confirmation popup.
    pub fn rename_selected(&mut self, new_name: &str, hub: &ListingHub) -> Result<(), String> {
        let Some(selected) = self.selected().cloned() else {
            return Err("nothing selected".to_string());
        };
        if let Some(target_path) = rename_target_conflict(&selected.path, new_name)? {
            let clean = new_name.trim().to_string();
            let body = format!(
                "\"{}\" already exists, overwrite it with \"{}\"",
                clean, selected.display_name
            );
            self.confirm_fade = Some(PopupFade::opening(self.now_ms));
            self.closing_confirmation = None;
            self.confirm_frost_cache.borrow_mut().take();
            self.pending_confirmation = Some(PendingConfirmation {
                popup: ConfirmPopup::new("file already exists", Some(body)),
                kind: PendingConfirmationKind::RenameOverwrite {
                    source_path: selected.path,
                    new_name: clean,
                    target_path,
                },
            });
            return Ok(());
        }
        rename_path(&selected.path, new_name)?;
        self.reload(hub);
        Ok(())
    }

    /// Open the in-window trash confirmation for every selected entry.
    pub fn request_trash_selected(&mut self, use_trash: bool) -> Result<(), String> {
        let selected: Vec<DirEntry> = self.selected_entries().into_iter().cloned().collect();
        if selected.is_empty() {
            return Err("nothing selected".to_string());
        }
        let label = |entry: &DirEntry| {
            if entry.is_dir {
                format!("{}/", entry.display_name)
            } else {
                entry.display_name.clone()
            }
        };
        let (title, body) = if selected.len() == 1 {
            (
                if use_trash {
                    "move to trash".to_string()
                } else {
                    "delete permanently".to_string()
                },
                label(&selected[0]),
            )
        } else {
            let count = selected.len();
            let title = if use_trash {
                format!("move {count} items to trash")
            } else {
                format!("delete {count} items permanently")
            };
            let mut names: Vec<String> = selected.iter().take(3).map(label).collect();
            if count > names.len() {
                names.push(format!("and {} more", count - names.len()));
            }
            (title, names.join(", "))
        };
        self.confirm_fade = Some(PopupFade::opening(self.now_ms));
        self.closing_confirmation = None;
        self.confirm_frost_cache.borrow_mut().take();
        self.pending_confirmation = Some(PendingConfirmation {
            popup: ConfirmPopup::new(title, Some(body)),
            kind: PendingConfirmationKind::Trash {
                paths: selected.into_iter().map(|entry| entry.path).collect(),
                use_trash,
            },
        });
        Ok(())
    }

    /// Remove the active confirmation so its retained visual copy can fade
    /// out without keeping hit regions or keyboard focus active.
    fn take_pending_confirmation_for_fade(&mut self) -> Option<PendingConfirmationKind> {
        let layout = crate::render::compute_layout(self).confirm_popup;
        let Some(mut pending) = self.pending_confirmation.take() else {
            self.confirm_fade = None;
            return None;
        };
        pending.popup.clear_transient();
        if let Some(layout) = layout {
            self.closing_confirmation = Some(ClosingConfirmation {
                popup: pending.popup,
                layout,
                fade: PopupFade::closing(self.now_ms),
            });
        }
        self.confirm_fade = None;
        Some(pending.kind)
    }

    pub fn cancel_pending_confirmation(&mut self) {
        let _ = self.take_pending_confirmation_for_fade();
    }

    pub fn confirm_pending_confirmation(&mut self, hub: &ListingHub) -> Result<(), String> {
        let Some(kind) = self.take_pending_confirmation_for_fade() else {
            return Ok(());
        };
        self.apply_pending_confirmation(kind, hub)
    }

    fn apply_pending_confirmation(
        &mut self,
        kind: PendingConfirmationKind,
        hub: &ListingHub,
    ) -> Result<(), String> {
        let pending = PendingConfirmation {
            popup: ConfirmPopup::new("", None),
            kind,
        };
        match pending.kind {
            PendingConfirmationKind::Trash { paths, use_trash } => {
                self.remove_entries(&paths, use_trash, hub)
            }
            PendingConfirmationKind::RenameOverwrite {
                source_path,
                new_name,
                target_path,
            } => {
                if crate::fs::rename_target_conflict(&source_path, &new_name)?.is_some() {
                    rename_path_overwrite(&source_path, &new_name)?;
                } else {
                    rename_path(&source_path, &new_name)?;
                }
                let _ = target_path;
                self.reload(hub);
                Ok(())
            }
            PendingConfirmationKind::PasteOverwrite {
                sources,
                dest_dir,
                conflicts,
            } => self.perform_paste(&sources, &dest_dir, &conflicts, hub),
            PendingConfirmationKind::DropOverwrite {
                sources,
                dest_dir,
                conflicts,
                action,
            } => self.perform_drop(&sources, &dest_dir, &conflicts, action, hub),
        }
    }

    /// Copy the selected entries to the app clipboard.
    pub fn copy_selected(&mut self) -> Result<Vec<String>, String> {
        let paths: Vec<String> = self
            .selected_entries()
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect();
        if paths.is_empty() {
            return Err("nothing selected".to_string());
        }
        self.error = None;
        if self.footer_flash.kind() == Some(tinshell_ui::FooterMessageKind::Error) {
            self.footer_flash.clear();
        }
        self.update_status();
        Ok(paths)
    }

    /// Paste copied paths into this window's directory. Existing top-level
    /// names open the shared confirmation instead of overwriting silently.
    pub fn paste_from_clipboard(
        &mut self,
        sources: &[String],
        hub: &ListingHub,
    ) -> Result<(), String> {
        if sources.is_empty() {
            return Err("nothing to paste".to_string());
        }
        let mut conflicts = Vec::new();
        let mut names = Vec::new();
        for source in sources {
            if std::fs::symlink_metadata(source).is_err() {
                return Err(format!(
                    "cannot paste: {} no longer exists",
                    basename(source)
                ));
            }
            let name = basename(source);
            let target = crate::fs::join(&self.path, &name);
            if target == *source {
                return Err(format!("cannot copy \"{name}\" onto itself"));
            }
            let prefix = if source.ends_with('/') {
                source.clone()
            } else {
                format!("{source}/")
            };
            if target.starts_with(&prefix) {
                return Err(format!("cannot copy \"{name}\" into itself"));
            }
            if std::fs::symlink_metadata(&target).is_ok() {
                conflicts.push(target);
                names.push(name);
            }
        }
        if conflicts.is_empty() {
            return self.perform_paste(sources, &self.path.clone(), &[], hub);
        }
        let body = if names.len() == 1 {
            format!("\"{}\" already exists, overwrite it", names[0])
        } else {
            format!(
                "{} items already exist ({}), overwrite them",
                names.len(),
                names.join(", ")
            )
        };
        self.confirm_fade = Some(PopupFade::opening(self.now_ms));
        self.closing_confirmation = None;
        self.confirm_frost_cache.borrow_mut().take();
        self.pending_confirmation = Some(PendingConfirmation {
            popup: ConfirmPopup::new("file already exists", Some(body)),
            kind: PendingConfirmationKind::PasteOverwrite {
                sources: sources.to_vec(),
                dest_dir: self.path.clone(),
                conflicts,
            },
        });
        Ok(())
    }

    fn perform_paste(
        &mut self,
        sources: &[String],
        dest_dir: &str,
        conflicts: &[String],
        hub: &ListingHub,
    ) -> Result<(), String> {
        let mut first_target = None;
        for source in sources {
            let target = crate::fs::join(dest_dir, &basename(source));
            let overwrite = conflicts.iter().any(|conflict| conflict == &target);
            copy_path(source, &target, overwrite)?;
            first_target.get_or_insert(target);
        }
        self.pending_reveal = first_target;
        self.set_error(None);
        self.reload(hub);
        Ok(())
    }

    /// Drop source paths into `dest_dir`, refusing self/descendant moves and
    /// guarding name collisions with the shared confirmation popup.
    pub fn drop_paths(
        &mut self,
        sources: &[String],
        dest_dir: &str,
        action: DropAction,
        hub: &ListingHub,
    ) -> Result<(), String> {
        if sources.is_empty() {
            return Err("nothing to drop".to_string());
        }
        if !std::path::Path::new(dest_dir).is_dir() {
            return Err(format!("not a directory: {dest_dir}"));
        }
        let mut conflicts = Vec::new();
        let mut names = Vec::new();
        for source in sources {
            if std::fs::symlink_metadata(source).is_err() {
                return Err(format!(
                    "cannot drop: {} no longer exists",
                    basename(source)
                ));
            }
            let name = basename(source);
            let target = crate::fs::join(dest_dir, &name);
            if target == *source {
                return Err(format!("cannot drop \"{name}\" onto itself"));
            }
            let prefix = if source.ends_with('/') {
                source.clone()
            } else {
                format!("{source}/")
            };
            if target.starts_with(&prefix) {
                return Err(format!("cannot drop \"{name}\" into itself"));
            }
            if std::fs::symlink_metadata(&target).is_ok() {
                conflicts.push(target);
                names.push(name);
            }
        }
        if conflicts.is_empty() {
            return self.perform_drop(sources, dest_dir, &[], action, hub);
        }
        let body = if names.len() == 1 {
            format!("\"{}\" already exists, overwrite it", names[0])
        } else {
            format!(
                "{} items already exist ({}), overwrite them",
                names.len(),
                names.join(", ")
            )
        };
        self.confirm_fade = Some(PopupFade::opening(self.now_ms));
        self.closing_confirmation = None;
        self.confirm_frost_cache.borrow_mut().take();
        self.pending_confirmation = Some(PendingConfirmation {
            popup: ConfirmPopup::new("file already exists", Some(body)),
            kind: PendingConfirmationKind::DropOverwrite {
                sources: sources.to_vec(),
                dest_dir: dest_dir.to_string(),
                conflicts,
                action,
            },
        });
        Ok(())
    }

    fn perform_drop(
        &mut self,
        sources: &[String],
        dest_dir: &str,
        conflicts: &[String],
        action: DropAction,
        hub: &ListingHub,
    ) -> Result<(), String> {
        let mut first_target = None;
        for source in sources {
            let target = crate::fs::join(dest_dir, &basename(source));
            let overwrite = conflicts.iter().any(|conflict| conflict == &target);
            match action {
                DropAction::Move => crate::fs::move_path(source, &target, overwrite)?,
                DropAction::Copy => copy_path(source, &target, overwrite)?,
            }
            first_target.get_or_insert(target);
        }
        self.pending_reveal = first_target;
        self.drag_ghost = None;
        self.set_error(None);
        self.reload(hub);
        Ok(())
    }

    /// Move or delete one path and reload on success.
    pub fn remove_entry(
        &mut self,
        path: &str,
        use_trash: bool,
        hub: &ListingHub,
    ) -> Result<(), String> {
        self.remove_entries(&[path.to_string()], use_trash, hub)
    }

    /// Move or delete every path that still exists, reloading once afterwards.
    pub fn remove_entries(
        &mut self,
        paths: &[String],
        use_trash: bool,
        hub: &ListingHub,
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Err("nothing selected".to_string());
        }
        let mut removed = 0usize;
        let mut errors = Vec::new();
        for path in paths {
            if std::fs::symlink_metadata(path).is_err() {
                continue;
            }
            let result = if use_trash {
                trash_path(path, &self.data_home)
            } else {
                delete_path(path)
            };
            match result {
                Ok(()) => removed += 1,
                Err(error) => errors.push(error),
            }
        }
        if removed > 0 || errors.is_empty() {
            self.reload(hub);
        }
        if errors.is_empty() {
            self.set_error(None);
            return Ok(());
        }
        let error = if errors.len() == 1 {
            errors.remove(0)
        } else {
            format!("{} items failed: {}", errors.len(), errors.join("; "))
        };
        self.set_error(Some(error.clone()));
        Err(error)
    }

    /// Navigate to a target's parent and select it after the listing lands.
    pub fn reveal(&mut self, target: &str, hub: &ListingHub) -> Result<(), String> {
        let absolute = absolute_path(target, &self.home);
        let parent = dirname(&absolute);
        self.pending_reveal = Some(absolute);
        if self.path == parent {
            self.reload(hub);
        } else {
            self.navigate(&parent, hub);
        }
        Ok(())
    }

    /// Build the prompt request for trashing the selected entry.
    pub fn trash_prompt(&self) -> Option<PromptRequest> {
        let selected = self.selected()?;
        Some(PromptRequest::ConfirmTrash {
            window_id: self.id,
            path: selected.path.clone(),
            display_name: selected.display_name.clone(),
            is_dir: selected.is_dir,
            use_trash: self.trash.use_trash,
        })
    }

    /// Build the prompt request for the new-folder dialog.
    pub fn new_folder_prompt(&self) -> PromptRequest {
        PromptRequest::NewFolder {
            window_id: self.id,
            dir: self.path.clone(),
        }
    }

    /// Control click: run internal controls and report app-level ones.
    pub fn click_control(
        &mut self,
        control: BrowserControl,
        hub: &ListingHub,
        preview_store: &mut PreviewStore,
    ) -> ControlOutcome {
        match control {
            BrowserControl::Back => {
                self.back(hub);
                ControlOutcome::Handled
            }
            BrowserControl::Forward => {
                self.forward(hub);
                ControlOutcome::Handled
            }
            BrowserControl::Up => {
                self.up(hub);
                ControlOutcome::Handled
            }
            BrowserControl::Reload => {
                self.reload(hub);
                ControlOutcome::Handled
            }
            BrowserControl::Preview => {
                self.toggle_preview(preview_store);
                ControlOutcome::Handled
            }
            BrowserControl::Hidden => ControlOutcome::ToggleHidden,
            BrowserControl::NewFolder => ControlOutcome::NewFolderPrompt,
            BrowserControl::NewWindow => ControlOutcome::NewWindow(self.path.clone()),
        }
    }

    /// Window-level key handling: path edit keys, list keys and shortcuts.
    /// Window-level key release handling for the armed confirmation action.
    pub fn handle_key_release(&mut self, key: Key, hub: &ListingHub) -> BrowserKeyOutcome {
        if self.pending_confirmation.is_some() {
            if key == Key::Enter {
                let action = self
                    .pending_confirmation
                    .as_mut()
                    .and_then(|pending| pending.popup.take_pressed());
                match action {
                    Some(ConfirmAction::Confirm) => {
                        if let Err(error) = self.confirm_pending_confirmation(hub) {
                            self.set_error(Some(error));
                        }
                    }
                    Some(ConfirmAction::Cancel) => self.cancel_pending_confirmation(),
                    None => {}
                }
            }
            return BrowserKeyOutcome::Handled;
        }
        BrowserKeyOutcome::None
    }

    pub fn handle_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        hub: &ListingHub,
    ) -> BrowserKeyOutcome {
        self.cancel_flicks();
        if self.pending_confirmation.is_some() {
            match key {
                Key::Escape => {
                    self.cancel_pending_confirmation();
                }
                Key::Tab | Key::Left | Key::Right => {
                    if let Some(pending) = self.pending_confirmation.as_mut() {
                        pending.popup.set_pressed(None);
                        pending.popup.toggle_focus();
                    }
                }
                Key::Enter => {
                    if let Some(pending) = self.pending_confirmation.as_mut() {
                        let action = pending.popup.focus;
                        pending.popup.set_pressed(Some(action));
                    }
                }
                _ => {
                    if let Some(pending) = self.pending_confirmation.as_mut() {
                        pending.popup.set_pressed(None);
                    }
                }
            }
            let _ = modifiers;
            return BrowserKeyOutcome::Handled;
        }
        if self.status_rename.is_some() {
            return self.handle_status_rename_key(key, modifiers, hub);
        }
        if self.path_bar.is_editing() {
            return self.handle_path_edit_key(key, modifiers, hub);
        }
        if self.breadcrumb_menu.is_some()
            && let Some(layout) = crate::render::compute_layout(self).breadcrumb_menu
        {
            let mut hover = self.hover_breadcrumb_menu_row;
            let outcome = if let Some(menu) = self.breadcrumb_menu.as_mut() {
                tinshell_ui::path_navigator::route_breadcrumb_popup_key(
                    key, modifiers, menu, &layout, &mut hover,
                )
            } else {
                tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::None
            };
            self.hover_breadcrumb_menu_row = hover;
            match outcome {
                tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::Close => {
                    self.close_breadcrumb_menu();
                    return BrowserKeyOutcome::Handled;
                }
                tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::Activate(index) => {
                    let target = self
                        .breadcrumb_menu
                        .as_ref()
                        .and_then(|menu| menu.entries.get(index))
                        .map(|entry| entry.path.clone());
                    if let Some(target) = target {
                        self.navigate_segment(&target, hub);
                        return BrowserKeyOutcome::Handled;
                    }
                }
                tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::None => {
                    if matches!(key, Key::Up | Key::Down) {
                        return BrowserKeyOutcome::Handled;
                    }
                }
            }
        }
        if modifiers.ctrl && modifiers.shift && matches!(key, Key::Character('N')) {
            return BrowserKeyOutcome::NewWindow(self.path.clone());
        }
        if modifiers.ctrl && !modifiers.shift && key == Key::Character('n') {
            return BrowserKeyOutcome::NewFolderPrompt;
        }
        if modifiers.ctrl && modifiers.shift && key == Key::Character('n') {
            return BrowserKeyOutcome::NewWindow(self.path.clone());
        }
        if modifiers.ctrl && key == Key::Character('h') {
            return BrowserKeyOutcome::ToggleHidden;
        }
        if modifiers.ctrl && key == Key::Character('r') {
            self.reload(hub);
            return BrowserKeyOutcome::Handled;
        }
        if modifiers.ctrl && !modifiers.alt && !modifiers.shift && key == Key::Character('c') {
            return BrowserKeyOutcome::CopySelected;
        }
        if modifiers.ctrl && !modifiers.alt && !modifiers.shift && key == Key::Character('v') {
            return BrowserKeyOutcome::PasteClipboard;
        }
        if modifiers.ctrl && !modifiers.alt && key == Key::Character('a') {
            self.select_all();
            return BrowserKeyOutcome::Handled;
        }
        if modifiers.ctrl && key == Key::Character('l') {
            self.status_rename = None;
            self.rename_autofill.reset();
            self.path_autofill
                .set_home(std::path::PathBuf::from(&self.home));
            self.path_autofill.reset();
            self.path_bar.begin_edit();
            self.caret_pulse.touch(self.now_ms);
            return BrowserKeyOutcome::Handled;
        }
        if modifiers.alt && key == Key::Left {
            self.back(hub);
            return BrowserKeyOutcome::Handled;
        }
        if modifiers.alt && key == Key::Right {
            self.forward(hub);
            return BrowserKeyOutcome::Handled;
        }
        if modifiers.alt && key == Key::Up {
            self.up(hub);
            return BrowserKeyOutcome::Handled;
        }
        if !modifiers.ctrl && !modifiers.alt && key == Key::Backspace {
            self.up(hub);
            return BrowserKeyOutcome::Handled;
        }
        if !modifiers.ctrl && !modifiers.alt && key == Key::Delete {
            return BrowserKeyOutcome::TrashSelected;
        }
        if modifiers.shift && !modifiers.ctrl && !modifiers.alt && !modifiers.super_key {
            let handled = match key {
                Key::Down => self.step_selection_extend(1),
                Key::Up => self.step_selection_extend(-1),
                Key::Home => {
                    self.extend_selection_to(0);
                    true
                }
                Key::End if !self.rows.is_empty() => {
                    self.extend_selection_to(self.rows.len() - 1);
                    true
                }
                Key::PageDown => {
                    let step = (self.viewport_height() / ROW_HEIGHT).floor().max(1.0) as isize;
                    self.step_selection_extend(step)
                }
                Key::PageUp => {
                    let step = (self.viewport_height() / ROW_HEIGHT).floor().max(1.0) as isize;
                    self.step_selection_extend(-step)
                }
                _ => false,
            };
            if handled {
                return BrowserKeyOutcome::Handled;
            }
        }
        if modifiers.ctrl || modifiers.alt || modifiers.super_key {
            return BrowserKeyOutcome::None;
        }
        match key {
            Key::Down => {
                self.step_selection(1);
                BrowserKeyOutcome::Handled
            }
            Key::Up => {
                self.step_selection(-1);
                BrowserKeyOutcome::Handled
            }
            Key::Home => {
                self.select(Some(0));
                BrowserKeyOutcome::Handled
            }
            Key::End => {
                if let Some(last) = self.rows.len().checked_sub(1) {
                    self.select(Some(last));
                }
                BrowserKeyOutcome::Handled
            }
            Key::PageDown => {
                let step = (self.viewport_height() / ROW_HEIGHT).floor().max(1.0) as isize;
                self.step_selection(step);
                BrowserKeyOutcome::Handled
            }
            Key::PageUp => {
                let step = (self.viewport_height() / ROW_HEIGHT).floor().max(1.0) as isize;
                self.step_selection(-step);
                BrowserKeyOutcome::Handled
            }
            Key::Enter => match self.open_selected(hub) {
                Some(action) => BrowserKeyOutcome::Open(action),
                None => BrowserKeyOutcome::Handled,
            },
            Key::Escape => BrowserKeyOutcome::None,
            _ => BrowserKeyOutcome::None,
        }
    }

    fn apply_autofill(input: &mut TextInput, result: AutofillResult) {
        let len = result.text.chars().count();
        let committed = result.committed_len.min(len);
        input.set_text(result.text);
        if committed < len {
            input.set_selection(committed, len);
        } else {
            input.clear_selection();
            input.set_cursor(len);
        }
    }

    fn handle_path_edit_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        hub: &ListingHub,
    ) -> BrowserKeyOutcome {
        if modifiers.alt || modifiers.super_key {
            return BrowserKeyOutcome::None;
        }
        if modifiers.ctrl
            && !matches!(
                key,
                Key::Character('a' | 'A' | 'c' | 'C' | 'x' | 'X' | 'v' | 'V')
                    | Key::Backspace
                    | Key::Delete
                    | Key::Left
                    | Key::Right
            )
        {
            return BrowserKeyOutcome::None;
        }
        if key == Key::Tab && !modifiers.ctrl {
            let text = self.path_bar.input().text().to_string();
            if let Some(result) = self.path_autofill.on_tab(&text, modifiers.shift) {
                Self::apply_autofill(self.path_bar.input_mut(), result);
                return BrowserKeyOutcome::Handled;
            }
            return BrowserKeyOutcome::None;
        }
        if key == Key::Right && !modifiers.ctrl && !modifiers.shift {
            let text = self.path_bar.input().text().to_string();
            if let Some(result) = self.path_autofill.on_accept(&text) {
                Self::apply_autofill(self.path_bar.input_mut(), result);
                return BrowserKeyOutcome::Handled;
            }
            self.path_autofill.reset();
        }
        match key {
            Key::Enter => {
                let text = self.path_bar.input().text().to_string();
                if self.commit_typed_path(&text, hub) {
                    self.path_bar.end_edit();
                    self.path_autofill.reset();
                }
                BrowserKeyOutcome::Handled
            }
            Key::Escape => {
                self.path_bar.end_edit();
                self.path_autofill.reset();
                BrowserKeyOutcome::Handled
            }
            other => {
                let mut clipboard = tinshell_ui::SystemTextClipboard;
                let handled = self.path_bar.input_mut().handle_key_with_clipboard(
                    &other,
                    &modifiers,
                    &mut clipboard,
                );
                if handled {
                    self.caret_pulse.touch(self.now_ms);
                    let text = self.path_bar.input().text().to_string();
                    if matches!(
                        other,
                        Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End
                    ) {
                        self.path_autofill.reset();
                    } else {
                        self.path_autofill.on_input(&text);
                    }
                }
                BrowserKeyOutcome::Handled
            }
        }
    }

    /// Handle a click on the path bar tail, entering edit mode.
    pub fn click_path_tail(&mut self) {
        self.hover_segment = None;
        self.status_rename = None;
        self.rename_autofill.reset();
        self.path_autofill
            .set_home(std::path::PathBuf::from(&self.home));
        self.path_autofill.reset();
        self.path_bar.begin_edit();
        self.caret_pulse.touch(self.now_ms);
    }

    /// Navigate from a path bar segment target.
    pub fn navigate_segment(&mut self, target: &str, hub: &ListingHub) {
        self.navigate(target, hub);
    }

    /// The previewed entry when the preview's open action fires, checked
    /// against the path the pane holds.
    pub fn preview_open_target(&self, path: &str) -> Option<DirEntry> {
        self.preview.open_target(path)
    }

    /// Run the preview's open action for `path`, navigating directly or
    /// returning a launch action.
    pub fn preview_open_action(&mut self, path: &str, hub: &ListingHub) -> Option<RowAction> {
        let entry = self.preview_open_target(path)?;
        let action = row_action(&entry);
        if let RowAction::Navigate(target) = &action {
            self.navigate(target, hub);
            return None;
        }
        Some(action)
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
mod tests {
    use super::*;
    use crate::fs::{EntryKind, SortPolicy};
    use tinshell_ui::input::Key;

    fn options() -> BrowserOptions {
        BrowserOptions {
            width: 620.0,
            height: 390.0,
            style: FilesStyle::default(),
            home: "/tmp/tester".into(),
            data_home: "/tmp/tester/.local/share".into(),
            preview_settings: PreviewSettings::default(),
            policy: SortPolicy {
                dirs_first: true,
                show_size: true,
                show_modified: true,
            },
            show_hidden: false,
            trash: TrashConfig {
                use_trash: true,
                confirm: true,
            },
            reload_debounce_ms: 300,
        }
    }

    fn entry(name: &str, is_dir: bool) -> DirEntry {
        DirEntry {
            name: name.into(),
            display_name: name.into(),
            path: format!("/tmp/demo/{name}"),
            kind: if is_dir {
                EntryKind::Directory
            } else {
                EntryKind::File
            },
            is_dir,
            is_symlink: false,
            is_executable: false,
            hidden: name.starts_with('.'),
            size: 1,
            modified_ms: 10,
        }
    }

    #[test]
    fn up_is_unavailable_at_filesystem_root() {
        let hub = ListingHub::new();
        for root in ["/", "//", ""] {
            let mut window = BrowserWindow::new(1, root, options());
            assert!(!window.can_go_up(), "{root:?} is root");
            window.up(&hub);
            assert_eq!(window.path, root);
        }
        let mut window = BrowserWindow::new(1, "/", options());
        window.set_path("/tmp/demo", &hub);
        assert!(window.can_go_up());
        window.up(&hub);
        assert_eq!(window.path, "/tmp");
    }

    #[test]
    fn keyboard_selection_collects_multiple_entries_for_copy() {
        let hub = ListingHub::new();
        let mut window = BrowserWindow::new(1, "/tmp/demo", options());
        window.items = vec![
            entry("alpha", true),
            entry("beta.txt", false),
            entry("gamma.txt", false),
        ];
        window.rerender();
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert_eq!(
            window.handle_key(Key::Character('a'), ctrl, &hub),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(window.selected_entries().len(), 3);
        assert_eq!(window.status_name_label().as_deref(), Some("3 selected"));
        window.select(Some(0));
        assert_eq!(window.selected_entries().len(), 1);
        assert_eq!(
            window.handle_key(Key::Down, shift, &hub),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(window.selected_entries().len(), 2);
        assert!(window.is_row_selected(0));
        assert!(window.is_row_selected(1));
        assert!(!window.is_row_selected(2));
        assert_eq!(
            window.handle_key(Key::Character('c'), ctrl, &hub),
            BrowserKeyOutcome::CopySelected
        );
        let copied = window.copy_selected().unwrap();
        assert_eq!(copied.len(), 2);
        assert_eq!(
            window.handle_key(Key::Character('v'), ctrl, &hub),
            BrowserKeyOutcome::PasteClipboard
        );
    }

    #[test]
    fn paste_conflict_waits_for_confirmation_before_overwriting() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-paste-confirm-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let source_dir = dir.join("source");
        let dest_dir = dir.join("dest");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::create_dir_all(&dest_dir).unwrap();
        let source = source_dir.join("draft.txt");
        std::fs::write(&source, b"new").unwrap();
        std::fs::write(dest_dir.join("draft.txt"), b"old").unwrap();
        let hub = ListingHub::new();
        let mut window = BrowserWindow::new(1, dest_dir.to_string_lossy(), options());
        window
            .paste_from_clipboard(&[source.to_string_lossy().into_owned()], &hub)
            .unwrap();
        assert!(window.pending_confirmation.is_some());
        assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"old");
        window.cancel_pending_confirmation();
        assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"old");
        window
            .paste_from_clipboard(&[source.to_string_lossy().into_owned()], &hub)
            .unwrap();
        window.confirm_pending_confirmation(&hub).unwrap();
        assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"new");
        assert_eq!(
            window.pending_reveal.as_deref(),
            Some(dest_dir.join("draft.txt").to_string_lossy().as_ref())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breadcrumb_menu_close_fades_out_then_dismisses_and_releases_input() {
        use tinshell_draw::Point;
        use tinshell_ui::WidgetId;
        use tinshell_ui::popup_surface::{POPUP_FADE_MS, PopupFadePhase};

        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-breadcrumb-fade-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("root");
        let beta = root.join("beta");
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        std::fs::create_dir_all(&beta).unwrap();
        let hub = ListingHub::new();
        let mut window = BrowserWindow::new(1, beta.to_string_lossy(), options());
        window.tick(1_000, &hub);
        let arrow_index = window.path_bar.items().len() - 2;
        window.open_breadcrumb_menu(arrow_index);
        window.tick(1_000 + POPUP_FADE_MS, &hub);
        assert_eq!(window.breadcrumb_fade.unwrap().phase, PopupFadePhase::Open);
        let layout = crate::render::compute_layout(&window);
        let menu = layout.breadcrumb_menu.as_ref().unwrap();
        let row = menu.rows[0];
        let point = Point::new(row.rect.x + 4.0, row.rect.y + row.rect.height / 2.0);
        assert_eq!(
            layout.hit_map(&window).hit(point),
            Some(WidgetId(
                crate::render::BREADCRUMB_ROW_HIT_BASE + row.index as u64
            ))
        );

        let close_at = 1_000 + POPUP_FADE_MS;
        window.close_breadcrumb_menu();
        assert!(window.breadcrumb_menu.is_none());
        assert!(!window.breadcrumb_menu_interactive());
        let closing = window.closing_breadcrumb_menu.as_ref().unwrap();
        assert_eq!(closing.fade.phase, PopupFadePhase::Closing);
        assert_eq!(closing.fade.opacity(close_at), 1.0);
        assert_eq!(
            window.popup_deadline_ms(close_at),
            Some(close_at + POPUP_FADE_MS)
        );
        let closed_layout = crate::render::compute_layout(&window);
        assert!(closed_layout.breadcrumb_menu.is_none());
        let hit = closed_layout.hit_map(&window).hit(point);
        assert_ne!(hit, Some(WidgetId(crate::render::BREADCRUMB_MENU_HIT_ID)));
        assert_ne!(
            hit,
            Some(WidgetId(
                crate::render::BREADCRUMB_ROW_HIT_BASE + row.index as u64
            ))
        );

        let start_render = crate::render::render_browser_png(&window, 1.0).unwrap();
        let mid = close_at + POPUP_FADE_MS / 2;
        let opacity = window
            .closing_breadcrumb_menu
            .as_ref()
            .unwrap()
            .fade
            .opacity(mid);
        assert!(opacity > 0.0 && opacity < 1.0, "mid fade opacity {opacity}");
        window.tick(mid, &hub);
        assert!(window.closing_breadcrumb_menu.is_some());
        let mid_render = crate::render::render_browser_png(&window, 1.0).unwrap();
        assert_ne!(
            start_render, mid_render,
            "closing menu fades rendered pixels"
        );
        assert_eq!(
            window.popup_deadline_ms(mid),
            Some(close_at + POPUP_FADE_MS)
        );
        let end = close_at + POPUP_FADE_MS;
        assert_eq!(
            window
                .closing_breadcrumb_menu
                .as_ref()
                .unwrap()
                .fade
                .opacity(end),
            0.0
        );
        window.tick(end, &hub);
        assert!(window.closing_breadcrumb_menu.is_none());
        assert_eq!(window.popup_deadline_ms(end), None);
        let end_render = crate::render::render_browser_png(&window, 1.0).unwrap();
        assert_ne!(mid_render, end_render, "dismissed menu leaves the frame");
        assert!(!window.path_bar.is_editing());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn confirmation_popup_cancel_and_confirm_fade_out_then_dismiss() {
        use tinshell_draw::Point;
        use tinshell_ui::WidgetId;
        use tinshell_ui::popup_surface::{POPUP_FADE_MS, PopupFadePhase};

        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-confirm-fade-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let source_dir = dir.join("source");
        let dest_dir = dir.join("dest");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::create_dir_all(&dest_dir).unwrap();
        let source = source_dir.join("draft.txt");
        std::fs::write(&source, b"new").unwrap();
        std::fs::write(dest_dir.join("draft.txt"), b"old").unwrap();
        let hub = ListingHub::new();
        let mut window = BrowserWindow::new(1, dest_dir.to_string_lossy(), options());
        window.tick(1_000, &hub);
        window
            .paste_from_clipboard(&[source.to_string_lossy().into_owned()], &hub)
            .unwrap();
        window.tick(1_000 + POPUP_FADE_MS, &hub);
        let layout = crate::render::compute_layout(&window);
        let popup = layout.confirm_popup.as_ref().unwrap();
        let point = Point::new(
            popup.confirm.x + popup.confirm.width / 2.0,
            popup.confirm.y + popup.confirm.height / 2.0,
        );
        assert_eq!(layout.hit_map(&window).hit(point), Some(WidgetId(601)));

        let close_at = 1_000 + POPUP_FADE_MS;
        window.cancel_pending_confirmation();
        assert!(window.pending_confirmation.is_none());
        assert!(!window.confirmation_interactive());
        let closing = window.closing_confirmation.as_ref().unwrap();
        assert_eq!(closing.fade.phase, PopupFadePhase::Closing);
        assert_eq!(closing.fade.opacity(close_at), 1.0);
        assert_eq!(
            window.popup_deadline_ms(close_at),
            Some(close_at + POPUP_FADE_MS)
        );
        let closed_layout = crate::render::compute_layout(&window);
        assert!(closed_layout.confirm_popup.is_none());
        let hit = closed_layout.hit_map(&window).hit(point);
        assert!(!matches!(hit, Some(WidgetId(600..=602))));
        let start_render = crate::render::render_browser_png(&window, 1.0).unwrap();
        let mid = close_at + POPUP_FADE_MS / 2;
        let opacity = window
            .closing_confirmation
            .as_ref()
            .unwrap()
            .fade
            .opacity(mid);
        assert!(opacity > 0.0 && opacity < 1.0, "mid fade opacity {opacity}");
        window.tick(mid, &hub);
        assert!(window.closing_confirmation.is_some());
        let mid_render = crate::render::render_browser_png(&window, 1.0).unwrap();
        assert_ne!(
            start_render, mid_render,
            "closing confirmation fades rendered pixels"
        );
        let end = close_at + POPUP_FADE_MS;
        assert_eq!(
            window
                .closing_confirmation
                .as_ref()
                .unwrap()
                .fade
                .opacity(end),
            0.0
        );
        window.tick(end, &hub);
        assert!(window.closing_confirmation.is_none());
        assert_eq!(window.popup_deadline_ms(end), None);
        let end_render = crate::render::render_browser_png(&window, 1.0).unwrap();
        assert_ne!(
            mid_render, end_render,
            "dismissed confirmation leaves the frame"
        );
        assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"old");

        window
            .paste_from_clipboard(&[source.to_string_lossy().into_owned()], &hub)
            .unwrap();
        window.confirm_pending_confirmation(&hub).unwrap();
        assert!(window.pending_confirmation.is_none());
        assert_eq!(
            window.closing_confirmation.as_ref().unwrap().fade.phase,
            PopupFadePhase::Closing
        );
        window.tick(end + POPUP_FADE_MS, &hub);
        assert!(window.closing_confirmation.is_none());
        assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn teardown_releases_rows_preview_and_frame_state() {
        let mut window = BrowserWindow::new(1, "/tmp/demo", options());
        window.items = vec![entry("alpha", true), entry("note.txt", false)];
        window.rerender();
        window.select(Some(1));
        window.policy.show_size = false;
        assert_eq!(window.rows.len(), 2);
        window.teardown();
        assert!(window.destroyed);
        assert!(window.rows.is_empty());
        assert!(window.items.is_empty());
        assert!(window.preview.current.is_none());
        assert!(matches!(
            window.preview.content,
            crate::preview::PreviewContent::Empty
        ));
        assert!(window.frame.is_destroyed());
        assert_eq!(window.monitor.path(), None);
        window.teardown();
    }

    #[test]
    fn key_map_covers_shortcuts_path_edit_and_selection() {
        let hub = ListingHub::new();
        let mut window = BrowserWindow::new(1, "/tmp/demo", options());
        window.items = vec![entry("alpha", true), entry("note.txt", false)];
        window.rerender();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(
            window.handle_key(Key::Character('h'), ctrl, &hub),
            BrowserKeyOutcome::ToggleHidden
        );
        assert_eq!(
            window.handle_key(Key::Character('n'), ctrl, &hub),
            BrowserKeyOutcome::NewFolderPrompt
        );
        assert_eq!(
            window.handle_key(Key::Character('N'), ctrl_shift, &hub),
            BrowserKeyOutcome::NewWindow("/tmp/demo".to_string())
        );
        assert_eq!(
            window.handle_key(Key::Down, Modifiers::default(), &hub),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(window.selected().unwrap().name, "note.txt");
        assert_eq!(
            window.handle_key(Key::Up, Modifiers::default(), &hub),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(window.selected().unwrap().name, "alpha");
        assert!(window.step_selection(-1));
        assert_eq!(window.selected().unwrap().name, "alpha");
        assert_eq!(
            window.handle_key(Key::Character('l'), ctrl, &hub),
            BrowserKeyOutcome::Handled
        );
        assert!(window.path_bar.is_editing());
        assert_eq!(
            window.handle_key(Key::Character('x'), Modifiers::default(), &hub),
            BrowserKeyOutcome::Handled
        );
        assert!(window.path_bar.input().text().ends_with('x'));
        assert_eq!(
            window.handle_key(Key::Escape, Modifiers::default(), &hub),
            BrowserKeyOutcome::Handled
        );
        assert!(!window.path_bar.is_editing());
        window.set_error(Some("boom".into()));
        assert_eq!(window.status_text(), "error: boom");
        window.set_error(None);
        assert!(window.status_text().contains("2 items"));
    }

    #[test]
    fn large_multi_selection_status_label_uses_selection_count() {
        let hub = ListingHub::new();
        let mut window = BrowserWindow::new(1, "/tmp/demo", options());
        window.items = (0..2500)
            .map(|index| entry(&format!("file-{index:04}.txt"), false))
            .collect();
        window.rerender();
        window.select_all();
        assert_eq!(window.selected_count(), 2500);
        assert_eq!(window.status_name_label().as_deref(), Some("2500 selected"));
        assert_eq!(window.selected_entries().len(), 2500);
        window.select(Some(17));
        assert_eq!(window.selected_count(), 1);
        assert_eq!(window.status_name_label().as_deref(), Some("file-0017.txt"));
        let _ = hub;
    }
}
