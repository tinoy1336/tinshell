//! Note editor model: buffer, title, history, auto-save, save-as and teardown.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_ui::scroll::{FlickScroll, ScrollSource, Scrollbar, ScrollbarSpec};
use tinshell_ui::{Key, Modifiers, TextBuffer, TextEditMenu, TextEditMenuState};

use crate::config;
use crate::history::{
    HistoryOrigin, HistoryOwner, HistoryStep, NoteHistory, record as record_step,
    redo as redo_step, undo as undo_step,
};
use crate::history_store;
use crate::images::{self, ClipboardImage};
use crate::session::{SessionTracker, run_bounded};
use crate::state::NotesState;
use crate::store;

/// Window between two primary clicks that selects the word under the pointer.
const DOUBLE_CLICK_MS: u64 = 400;
/// Pointer travel allowed between the two clicks of a double click.
const DOUBLE_CLICK_SLOP: f64 = 4.0;
/// Frame cadence for pointer drag-selection auto-scroll.
const DRAG_SCROLL_FRAME_MS: u64 = 16;
/// Slowest drag-selection auto-scroll step in logical pixels per frame.
const DRAG_SCROLL_MIN_STEP: f64 = 2.0;
/// Fastest drag-selection auto-scroll step in logical pixels per frame.
const DRAG_SCROLL_MAX_STEP: f64 = 24.0;

/// Save-as prompt payload passed to the promptd input dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SaveAsPrompt {
    pub mode: String,
    pub title: String,
    pub body: String,
    pub placeholder: String,
}

impl SaveAsPrompt {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}

/// Prompt and notification boundary for save-as.
pub trait NotePrompter {
    fn ask_input(&mut self, prompt: &SaveAsPrompt) -> Option<String>;
    fn notify_saved(&mut self, target: &str);

    /// Start one input prompt and deliver its answer later on the channel.
    fn ask_input_async(&mut self, prompt: &SaveAsPrompt) -> Receiver<Option<String>> {
        let (sender, receiver) = mpsc::channel();
        let answer = self.ask_input(prompt);
        let _ = sender.send(answer);
        receiver
    }
}

/// External link boundary for clickable Markdown links.
pub trait NoteLinkOpener {
    fn open(&mut self, target: &str) -> Result<(), String>;
}

/// Default link opener that launches `xdg-open` through the detached spawn path.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemNoteLinkOpener;

impl NoteLinkOpener for SystemNoteLinkOpener {
    fn open(&mut self, target: &str) -> Result<(), String> {
        let Some(safe) = crate::markdown::safe_link_target(target) else {
            return Ok(());
        };
        tinshell_app::spawn_detached(&["xdg-open".to_string(), safe])
    }
}

/// Default prompter that routes through `tinshell-route` and `notify-send`.
pub struct RoutePrompter {
    home: PathBuf,
    route_timeout: Duration,
}

impl RoutePrompter {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            route_timeout: Duration::from_secs(600),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.route_timeout = timeout;
        self
    }
}

impl Default for RoutePrompter {
    fn default() -> Self {
        Self::new(
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
        )
    }
}

impl RoutePrompter {
    fn program(&self) -> String {
        let installed = self.home.join(".local/bin/tinshell-route");
        if installed.exists() {
            installed.to_string_lossy().into_owned()
        } else {
            "tinshell-route".to_string()
        }
    }
}

fn run_prompt(program: &str, prompt: &SaveAsPrompt, timeout: Duration) -> Option<String> {
    let encoded = base64_encode(prompt.to_json().as_bytes());
    let output = run_bounded(program, &["promptd", "input", &encoded], timeout).ok()?;
    if output.status != Some(0) {
        return None;
    }
    let out = String::from_utf8_lossy(&output.stdout).to_string();
    let trimmed = out.trim();
    if trimmed.is_empty() || trimmed.starts_with("error:") {
        return None;
    }
    Some(trimmed.to_string())
}

impl NotePrompter for RoutePrompter {
    fn ask_input(&mut self, prompt: &SaveAsPrompt) -> Option<String> {
        run_prompt(&self.program(), prompt, self.route_timeout)
    }

    fn notify_saved(&mut self, target: &str) {
        let target = target.to_string();
        let _ = thread::Builder::new()
            .name("tinshell-notes-notify".to_string())
            .spawn(move || {
                let _ = run_bounded(
                    "notify-send",
                    &["-a", "notes", "-i", "text-x-generic", "note saved", &target],
                    Duration::from_secs(2),
                );
            });
    }

    fn ask_input_async(&mut self, prompt: &SaveAsPrompt) -> Receiver<Option<String>> {
        let (sender, receiver) = mpsc::channel();
        let program = self.program();
        let prompt = prompt.clone();
        let timeout = self.route_timeout;
        let _ = thread::Builder::new()
            .name("tinshell-notes-save-as".to_string())
            .spawn(move || {
                let answer = run_prompt(&program, &prompt, timeout);
                let _ = sender.send(answer);
            });
        receiver
    }
}

/// A prompter that always cancels; used when no prompt channel is attached.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullPrompter;

impl NotePrompter for NullPrompter {
    fn ask_input(&mut self, _prompt: &SaveAsPrompt) -> Option<String> {
        None
    }

    fn notify_saved(&mut self, _target: &str) {}
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Construction options for one note window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorOptions {
    pub grab_focus: bool,
    pub restoring: bool,
}

impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            grab_focus: true,
            restoring: false,
        }
    }
}

/// What a Ctrl chord asked the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKeyAction {
    Ignored,
    Handled,
    SaveAs,
    Reopen,
}

/// Outcome of running the save-as prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveAsOutcome {
    Skipped,
    Cancelled,
    Failed,
    Saved(String),
}

/// `notes history` row for one open note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryInfo {
    pub path: String,
    pub steps: usize,
    pub at: usize,
    pub folded: usize,
    pub read_only: bool,
}

/// One live note editor.
pub struct NoteEditor {
    paths: Paths,
    instance: String,
    path: String,
    base_name: String,
    title: String,
    buffer: TextBuffer,
    history: NoteHistory,
    history_writable: bool,
    last_text: String,
    last_text_valid: bool,
    last_caret: usize,
    applying: bool,
    torn: bool,
    saving: bool,
    restoring: bool,
    reveal_started_ms: Option<u64>,
    focused: bool,
    save_deadline: Option<u64>,
    debounce_ms: u64,
    named_path: Option<String>,
    scroll_offset: f64,
    flick: FlickScroll,
    scrollbar: Scrollbar,
    scrollbar_hovered: bool,
    saving_token: Option<u64>,
    drag_anchor: Option<usize>,
    drag_pointer: Option<(f64, f64)>,
    drag_scroll_deadline: Option<u64>,
    last_click: Option<(u64, f64, f64)>,
    blink_origin_ms: u64,
    context_menu: Option<TextEditMenuState>,
    text_revision: u64,
    history_base_deferred: bool,
    layout_cache: RefCell<crate::render::NoteLayoutCache>,
    image_animations: RefCell<images::ImageAnimations>,
    pending_layout_edit: Cell<Option<(u64, crate::render::NoteEdit)>>,
    prepared_layout: Option<crate::render::PreparedLayout>,
    loading: bool,
    loading_frame: u8,
}

/// Prepared note content, history, image assets and layout model produced off
/// the UI thread before the editor becomes interactable.
pub(crate) struct PreparedNote {
    pub contents: String,
    pub history: history_store::LoadedHistory,
    pub layout: Option<crate::render::PreparedLayout>,
}

/// Read/load and prepare one note off the UI thread. `initial` bypasses the
/// file read for a new blank note while still creating its storage file.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_note(
    paths: &Paths,
    store: &ConfigStore,
    instance: &str,
    path: &str,
    initial: Option<String>,
    now_ms: u64,
    style: &crate::style::NotesStyle,
    width: f64,
    height: f64,
) -> PreparedNote {
    let contents = initial.unwrap_or_else(|| store::read_note(Path::new(path)));
    let _ = store::ensure_dir(&store::storage_dir(paths, store));
    let _ = store::write_note_if_changed(Path::new(path), &contents);
    let history = history_store::load_for_note(paths, instance, path, &contents, now_ms);
    images::prepare_note_assets(Path::new(path), &contents);
    let layout = crate::render::prepare_layout(Path::new(path), &contents, style, width, height);
    PreparedNote {
        contents,
        history,
        layout,
    }
}

impl NoteEditor {
    /// Create one editor synchronously, loading history and reconciling disk.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        paths: &Paths,
        store: &ConfigStore,
        state: &NotesState,
        instance: &str,
        path: &str,
        name: &str,
        contents: impl Into<String>,
        options: EditorOptions,
        now_ms: u64,
    ) -> Self {
        let style = crate::style::NotesStyle::from_store(store);
        let prepared = prepare_note(
            paths,
            store,
            instance,
            path,
            Some(contents.into()),
            now_ms,
            &style,
            0.0,
            0.0,
        );
        Self::from_prepared(
            paths, store, state, instance, path, name, prepared, options, now_ms,
        )
    }

    /// Create the uninteractive placeholder shown while preparation runs.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_loading(
        paths: &Paths,
        store: &ConfigStore,
        state: &NotesState,
        instance: &str,
        path: &str,
        name: &str,
        options: EditorOptions,
        now_ms: u64,
    ) -> Self {
        let base_name = name.strip_suffix(".md").unwrap_or(name).to_string();
        let owner = history_store::current_owner(instance);
        let history = crate::history::empty_history(path, "", 0, owner, now_ms);
        Self {
            paths: paths.clone(),
            instance: instance.to_string(),
            path: path.to_string(),
            base_name: base_name.clone(),
            title: base_name,
            buffer: TextBuffer::new(),
            history,
            history_writable: true,
            last_text: String::new(),
            last_text_valid: false,
            last_caret: 0,
            applying: false,
            torn: false,
            saving: false,
            restoring: options.restoring,
            reveal_started_ms: None,
            focused: false,
            save_deadline: None,
            debounce_ms: config::save_debounce_ms(store),
            named_path: SessionTracker::named_target_for(state, path),
            scroll_offset: 0.0,
            flick: FlickScroll::new(),
            scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
            scrollbar_hovered: false,
            saving_token: None,
            drag_anchor: None,
            drag_pointer: None,
            drag_scroll_deadline: None,
            last_click: None,
            blink_origin_ms: now_ms,
            context_menu: None,
            text_revision: 0,
            history_base_deferred: false,
            layout_cache: RefCell::new(crate::render::NoteLayoutCache::default()),
            image_animations: RefCell::new(images::ImageAnimations::default()),
            pending_layout_edit: Cell::new(None),
            prepared_layout: None,
            loading: true,
            loading_frame: 0,
        }
    }

    /// Apply prepared content/history/layout and enable interaction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_prepared(
        paths: &Paths,
        store: &ConfigStore,
        state: &NotesState,
        instance: &str,
        path: &str,
        name: &str,
        prepared: PreparedNote,
        options: EditorOptions,
        now_ms: u64,
    ) -> Self {
        let PreparedNote {
            contents,
            history: loaded,
            layout,
        } = prepared;
        let base_name = name.strip_suffix(".md").unwrap_or(name).to_string();
        let loaded_info = loaded.history;
        let history_writable = !loaded.read_only;
        let saved = state.notes().into_iter().find(|entry| entry.path == path);
        let text_large = crate::history::exceeds_text_cap(&contents);
        let history_base_deferred =
            text_large && loaded_info.base.is_empty() && !contents.is_empty();
        let mut buffer = TextBuffer::with_text(contents.clone());
        buffer.set_cursor(saved.as_ref().and_then(|entry| entry.cursor).unwrap_or(0));
        if let Some((start, end)) = saved.as_ref().and_then(|entry| entry.selection) {
            buffer.select_range(start, end);
        }
        let initial_scroll = saved
            .as_ref()
            .and_then(|entry| entry.scroll_offset)
            .unwrap_or(0.0_f64)
            .max(0.0);
        let initial_caret = buffer.cursor();
        let named_path = SessionTracker::named_target_for(state, path);
        let title = base_name.clone();
        let last_text = if text_large {
            String::new()
        } else {
            buffer.text().to_string()
        };
        let layout_cache = crate::render::NoteLayoutCache::default();
        let mut prepared_layout = layout;
        let pending_layout = if options.restoring {
            prepared_layout.take()
        } else {
            None
        };
        let editor = Self {
            paths: paths.clone(),
            instance: instance.to_string(),
            path: path.to_string(),
            base_name,
            title,
            buffer,
            history: loaded_info,
            history_writable,
            last_text,
            last_text_valid: !text_large,
            last_caret: initial_caret,
            applying: false,
            torn: false,
            saving: false,
            restoring: options.restoring,
            reveal_started_ms: None,
            focused: false,
            save_deadline: None,
            debounce_ms: config::save_debounce_ms(store),
            named_path,
            scroll_offset: initial_scroll,
            flick: FlickScroll::new(),
            scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
            scrollbar_hovered: false,
            saving_token: None,
            drag_anchor: None,
            drag_pointer: None,
            drag_scroll_deadline: None,
            last_click: None,
            blink_origin_ms: now_ms,
            context_menu: None,
            text_revision: 0,
            history_base_deferred,
            layout_cache: RefCell::new(layout_cache),
            image_animations: RefCell::new(images::ImageAnimations::default()),
            pending_layout_edit: Cell::new(None),
            prepared_layout: pending_layout,
            loading: false,
            loading_frame: 0,
        };
        if !editor.restoring
            && let Some(layout) = prepared_layout
        {
            editor.layout_cache.borrow_mut().install_prepared(
                layout,
                editor.text_revision,
                Path::new(&editor.path),
                contents.len(),
            );
        }
        editor
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn loading_frame(&self) -> u8 {
        self.loading_frame
    }

    pub fn advance_loading_frame(&mut self) -> bool {
        if !self.loading {
            return false;
        }
        self.loading_frame = (self.loading_frame + 1) % tinshell_ui::loading::FRAME_COUNT;
        true
    }

    pub(crate) fn text_revision(&self) -> u64 {
        self.text_revision
    }

    /// Cached note layout geometry for the current buffer and window size.
    pub fn note_geometry(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        now_ms: u64,
    ) -> crate::render::NoteRenderGeometry {
        crate::render::editor_note_geometry(self, style, width, height, now_ms)
    }

    pub(crate) fn layout_cache(&self) -> &RefCell<crate::render::NoteLayoutCache> {
        &self.layout_cache
    }

    fn bump_text_revision(&mut self) {
        self.text_revision = self.text_revision.wrapping_add(1);
    }

    pub(crate) fn take_layout_edit(&self) -> Option<crate::render::NoteEdit> {
        match self.pending_layout_edit.take() {
            Some((revision, edit)) if revision == self.text_revision => Some(edit),
            _ => None,
        }
    }

    fn record_layout_edit(&mut self, edit: Option<crate::render::NoteEdit>) {
        if self.pending_layout_edit.take().is_some() {
            // More than one edit landed before the layout cache synced.
            self.pending_layout_edit.set(None);
            return;
        }
        if let Some(edit) = edit {
            self.pending_layout_edit
                .set(Some((self.text_revision, edit)));
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn base_name(&self) -> &str {
        &self.base_name
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn buffer(&self) -> &TextBuffer {
        &self.buffer
    }

    pub fn buffer_mut(&mut self) -> &mut TextBuffer {
        self.bump_text_revision();
        self.pending_layout_edit.set(None);
        &mut self.buffer
    }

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

    pub fn context_menu(&self) -> Option<&TextEditMenuState> {
        self.context_menu.as_ref()
    }

    pub fn context_menu_mut(&mut self) -> Option<&mut TextEditMenuState> {
        self.context_menu.as_mut()
    }

    pub fn close_context_menu(&mut self) {
        self.context_menu = None;
    }

    /// Build the context menu geometry for the current window size.
    pub fn context_menu_layout(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> Option<TextEditMenu> {
        self.context_menu.as_ref().map(|state| {
            TextEditMenu::layout(
                state,
                tinshell_draw::Rect::new(0.0, 0.0, width, height),
                style.text_edit_menu_theme(),
            )
        })
    }

    /// Open the edit context menu at a pointer point.
    pub fn open_context_menu(&mut self, width: f64, height: f64, x: f64, y: f64, can_paste: bool) {
        if self.torn {
            return;
        }
        let has_selection = self.buffer.selection().is_some();
        let has_text = !self.buffer.text().is_empty();
        let capabilities =
            tinshell_ui::TextEditCapabilities::from_text(has_selection, has_text, true, can_paste);
        let _ = (width, height);
        self.context_menu = Some(TextEditMenuState::new(
            tinshell_draw::Point::new(x, y),
            capabilities,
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

    fn delete_image_range(&mut self, start: usize, end: usize, now_ms: u64) -> bool {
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

    fn insert_image_block(&mut self, markdown: &str, now_ms: u64) -> bool {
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

    pub fn save_deadline(&self) -> Option<u64> {
        self.save_deadline
    }

    pub fn named_path(&self) -> Option<&str> {
        self.named_path.as_deref()
    }

    pub fn scroll_offset(&self) -> f64 {
        self.scroll_offset
    }

    /// Persisted view snapshot: caret, selection endpoints and scroll offset.
    pub fn view_state(&self) -> (usize, Option<(usize, usize)>, f64) {
        (
            self.buffer.cursor(),
            self.buffer.selection(),
            self.scroll_offset,
        )
    }

    pub fn set_scroll_offset(&mut self, offset: f64) {
        self.scroll_offset = offset.max(0.0);
    }

    pub fn scroll_by(&mut self, delta: f64, content_height: f64, viewport_height: f64) {
        let max = (content_height - viewport_height).max(0.0);
        let current = self.scroll_offset.clamp(0.0, max);
        self.scroll_offset = (current + delta).clamp(0.0, max);
    }

    /// Record one axis input and apply its immediate delta. Wheel input cancels
    /// any glide and stays stepwise; touchpad input samples velocity.
    #[allow(clippy::too_many_arguments)]
    pub fn flick_input(
        &mut self,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
        content_height: f64,
        viewport_height: f64,
        now_ms: u64,
    ) -> bool {
        self.flick.input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            self.scroll_by_at(dy, content_height, viewport_height, now_ms)
        } else {
            false
        }
    }

    /// Cancel an active kinetic glide.
    pub fn cancel_flick(&mut self) {
        self.flick.cancel();
    }

    /// Advance one kinetic frame and apply its clamped delta.
    pub fn advance_flick(
        &mut self,
        now_ms: u64,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> bool {
        if !self.flick.is_active() || self.torn {
            return false;
        }
        let (content_height, viewport_height) =
            crate::render::editor_scroll_extent(self, style, width, height);
        let max = (content_height - viewport_height).max(0.0);
        let mut offset = self.scroll_offset.clamp(0.0, max);
        let before = offset;
        let _ = self.flick.advance(now_ms as f64, |_dx, dy| {
            let next = (offset + dy).clamp(0.0, max);
            let applied = next - offset;
            offset = next;
            (0.0, applied)
        });
        if (offset - before).abs() <= f64::EPSILON {
            return false;
        }
        self.scroll_offset = offset;
        self.mark_scroll_activity(now_ms);
        true
    }

    /// Next kinetic frame or gesture-release deadline.
    pub fn flick_deadline(&self, now_ms: u64) -> Option<u64> {
        self.flick
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    /// Scroll and show the overlay scrollbar for the GTK hide window.
    pub fn scroll_by_at(
        &mut self,
        delta: f64,
        content_height: f64,
        viewport_height: f64,
        now_ms: u64,
    ) -> bool {
        let max = (content_height - viewport_height).max(0.0);
        let before = self.scroll_offset.clamp(0.0, max);
        self.scroll_by(delta, content_height, viewport_height);
        let changed = (self.scroll_offset - before).abs() > f64::EPSILON;
        if changed {
            self.mark_scroll_activity(now_ms);
        }
        changed
    }

    /// Keep the shared thin scrollbar strip visible until the hide delay elapses.
    pub fn mark_scroll_activity(&mut self, now_ms: u64) {
        self.scrollbar.note_activity(now_ms as f64);
    }

    pub fn set_scrollbar_hovered(&mut self, hovered: bool) {
        self.set_scrollbar_pointer(hovered, 0);
    }

    /// Update shared scrollbar hover/proximity state at `now_ms`.
    pub fn set_scrollbar_pointer(&mut self, hovered: bool, now_ms: u64) {
        let was_hovered = self.scrollbar_hovered;
        self.scrollbar_hovered = hovered;
        self.scrollbar.set_pointer(hovered, hovered, now_ms as f64);
        if was_hovered && !hovered {
            self.scrollbar.note_activity(now_ms as f64);
        }
    }

    /// Test and update hover/proximity against the shared notes scrollbar strip.
    pub fn scrollbar_pointer_at(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> bool {
        let viewport = crate::render::notes_scrollbar_viewport(style, width, height);
        let zone = self.scrollbar.hover_rect(viewport);
        let hovered = x >= zone.x && x < zone.right() && y >= zone.y && y < zone.bottom();
        self.set_scrollbar_pointer(hovered, now_ms);
        hovered
    }

    pub fn scrollbar_hovered(&self) -> bool {
        self.scrollbar_hovered
    }

    pub(crate) fn scrollbar(&self) -> &Scrollbar {
        &self.scrollbar
    }

    /// True while the shared thin scrollbar strip has visible opacity.
    pub fn scroll_indicator_visible(&self, _now_ms: u64) -> bool {
        self.scrollbar_hovered || self.scrollbar.opacity() > 0.001
    }

    /// Next deadline that advances or hides the shared scrollbar.
    pub fn scroll_indicator_deadline(&self, now_ms: u64) -> Option<u64> {
        self.scrollbar
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    pub fn focus_text(&mut self) {
        self.focused = true;
    }

    /// Focus the text view and restart the cursor blink timer.
    pub fn focus_text_at(&mut self, now_ms: u64) {
        self.focused = true;
        self.reset_blink(now_ms);
    }

    pub fn blur_text(&mut self) {
        self.focused = false;
        self.last_click = None;
        self.end_drag_select();
    }

    /// Scroll the least amount that keeps the caret inside the viewport.
    pub fn reveal_caret(&mut self, style: &crate::style::NotesStyle, width: f64, height: f64) {
        if self.torn || !self.focused {
            return;
        }
        self.scroll_offset =
            crate::render::editor_reveal_caret(self, style, width, height, self.scroll_offset);
    }

    /// Reveal a restored note, starting the pad fade-in.
    pub fn reveal(&mut self, now_ms: u64) {
        if self.restoring {
            self.restoring = false;
            self.reveal_started_ms = Some(now_ms);
            if let Some(layout) = self.prepared_layout.take() {
                self.layout_cache.borrow_mut().install_prepared(
                    layout,
                    self.text_revision,
                    Path::new(&self.path),
                    self.buffer.text().len(),
                );
            }
        }
    }

    /// Text opacity for the restore fade: 0 while gated, 1 when settled.
    pub fn pad_opacity(&self, now_ms: u64) -> f64 {
        if self.restoring {
            return 0.0;
        }
        let Some(started) = self.reveal_started_ms else {
            return 1.0;
        };
        let elapsed = now_ms.saturating_sub(started) as f64;
        if elapsed >= crate::style::NOTE_REVEAL_FADE_MS {
            return 1.0;
        }
        let t = (elapsed / crate::style::NOTE_REVEAL_FADE_MS).clamp(0.0, 1.0);
        css_ease_out(t)
    }

    /// Next frame deadline while the restore fade is still advancing.
    pub fn reveal_deadline(&self, now_ms: u64) -> Option<u64> {
        if self.restoring {
            return None;
        }
        let started = self.reveal_started_ms?;
        let end = started.saturating_add(crate::style::NOTE_REVEAL_FADE_MS.ceil() as u64);
        if now_ms >= end {
            return None;
        }
        const REVEAL_FRAME_MS: u64 = 16;
        Some(now_ms.saturating_add(REVEAL_FRAME_MS).min(end))
    }

    fn update_title(&mut self) {
        let first_line = crate::markdown::display_title(self.buffer.text());
        let base = if first_line.is_empty() {
            self.base_name.clone()
        } else {
            first_line
        };
        self.title = slice_utf16(&base, 48);
    }

    fn arm_save_timer(&mut self, now_ms: u64) {
        if self.save_deadline.is_none() {
            self.save_deadline = Some(now_ms.saturating_add(self.debounce_ms));
        }
    }

    fn on_user_edit_with_edit(&mut self, now_ms: u64, edit: Option<crate::render::NoteEdit>) {
        self.bump_text_revision();
        self.record_layout_edit(edit);
        self.update_title();
        let caret = self.buffer.cursor();
        if crate::history::exceeds_text_cap(self.buffer.text()) {
            self.history
                .reanchor_edit_in_place(self.buffer.text(), caret);
            self.history_base_deferred = false;
            self.last_text.clear();
            self.last_text_valid = false;
        } else {
            let next = self.buffer.text().to_string();
            if self.last_text_valid {
                let prev = self.last_text.clone();
                self.history = record_step(
                    &self.history,
                    &prev,
                    &next,
                    self.last_caret,
                    caret,
                    now_ms,
                    HistoryOrigin::User,
                );
            } else {
                self.history.reanchor_edit_in_place(&next, caret);
            }
            self.last_text = next;
            self.last_text_valid = true;
        }
        self.last_caret = caret;
    }

    /// Insert committed text from an input method or multi-character key event.
    pub fn type_text(&mut self, text: &str, now_ms: u64) -> bool {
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

    /// Link destination under a window-local pointer point.
    pub fn link_at(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
    ) -> Option<String> {
        if self.torn {
            return None;
        }
        match crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)?
        {
            crate::render::NoteHit::Link { destination, .. } => Some(destination),
            _ => None,
        }
    }

    /// Toggle one task-list marker with an undoable one-character raw edit.
    pub fn toggle_checkbox_at(&mut self, toggle_char: usize, now_ms: u64) -> bool {
        if self.torn {
            return false;
        }
        let chars: Vec<char> = self.buffer.text().chars().collect();
        let Some(current) = chars.get(toggle_char).copied() else {
            return false;
        };
        let replacement = match current {
            ' ' => "x",
            'x' | 'X' => " ",
            _ => return false,
        };
        let cursor = self.buffer.cursor();
        if self
            .buffer
            .splice(toggle_char, toggle_char + 1, replacement)
            .is_none()
        {
            return false;
        }
        let clamped = cursor.min(self.buffer.char_count());
        self.buffer.set_cursor(clamped);
        self.on_user_edit_with_edit(
            now_ms,
            Some(crate::render::NoteEdit {
                start_char: toggle_char,
                removed_chars: 1,
                inserted_chars: 1,
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        true
    }

    /// Place the caret at a window-local pointer point. Clicking an image block
    /// selects its markdown token.
    pub fn click_caret(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
    ) -> bool {
        if self.torn {
            return false;
        }
        self.scroll_offset =
            crate::render::editor_clamp_scroll(self, style, width, height, self.scroll_offset);
        let Some(hit) =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)
        else {
            return false;
        };
        let index = match hit {
            crate::render::NoteHit::Caret(index)
            | crate::render::NoteHit::Link { caret: index, .. }
            | crate::render::NoteHit::Checkbox { caret: index, .. } => index,
            crate::render::NoteHit::Image { start, end } => {
                self.buffer.select_range(start, end);
                self.last_caret = self.buffer.cursor();
                self.focus_text();
                return true;
            }
        };
        self.buffer.set_cursor(index);
        self.buffer.clear_selection();
        self.last_caret = index;
        self.focus_text();
        true
    }

    /// Place the caret and open a pointer selection anchor. A second primary
    /// click on the same point selects the word under the pointer.
    pub fn begin_drag_select(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> bool {
        if self.torn {
            return false;
        }
        self.scroll_offset =
            crate::render::editor_clamp_scroll(self, style, width, height, self.scroll_offset);
        let Some(hit) =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)
        else {
            return false;
        };
        let double_click = self.last_click.is_some_and(|(at, last_x, last_y)| {
            now_ms >= at
                && now_ms - at <= DOUBLE_CLICK_MS
                && (x - last_x).abs() <= DOUBLE_CLICK_SLOP
                && (y - last_y).abs() <= DOUBLE_CLICK_SLOP
        });
        if let crate::render::NoteHit::Checkbox { toggle_char, .. } = hit {
            let toggled = self.toggle_checkbox_at(toggle_char, now_ms);
            self.last_click = None;
            self.drag_anchor = None;
            self.cancel_drag_scroll();
            self.focus_text();
            return toggled;
        }
        if double_click {
            self.last_click = None;
            self.drag_anchor = None;
            self.cancel_drag_scroll();
            match hit {
                crate::render::NoteHit::Caret(index)
                | crate::render::NoteHit::Link { caret: index, .. }
                | crate::render::NoteHit::Checkbox { caret: index, .. } => {
                    if let Some((start, end)) =
                        tinshell_ui::word_range_at(self.buffer.text(), index)
                    {
                        self.buffer.select_range(start, end);
                        self.last_caret = self.buffer.cursor();
                    } else {
                        self.buffer.set_cursor(index);
                        self.buffer.clear_selection();
                        self.last_caret = index;
                    }
                }
                crate::render::NoteHit::Image { start, end } => {
                    self.buffer.select_range(start, end);
                    self.last_caret = self.buffer.cursor();
                }
            }
            self.focus_text();
            return true;
        }
        self.last_click = Some((now_ms, x, y));
        self.drag_pointer = Some((x, y));
        self.drag_scroll_deadline = self.drag_scroll_due(style, width, height, now_ms);
        match hit {
            crate::render::NoteHit::Caret(index)
            | crate::render::NoteHit::Link { caret: index, .. }
            | crate::render::NoteHit::Checkbox { caret: index, .. } => {
                self.buffer.set_cursor(index);
                self.buffer.clear_selection();
                self.drag_anchor = Some(index);
                self.last_caret = index;
            }
            crate::render::NoteHit::Image { start, end } => {
                self.buffer.select_range(start, end);
                self.drag_anchor = Some(start);
                self.last_caret = self.buffer.cursor();
            }
        }
        self.focus_text();
        true
    }

    /// Extend the pointer selection from its anchor to the current point.
    pub fn drag_select_to(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> bool {
        if self.torn || self.drag_anchor.is_none() {
            return false;
        }
        self.last_click = None;
        self.drag_pointer = Some((x, y));
        self.scroll_drag_step(style, width, height, now_ms);
        let extended = self.extend_drag_selection(style, width, height, x, y);
        self.drag_scroll_deadline = self.drag_scroll_due(style, width, height, now_ms);
        extended
    }

    fn extend_drag_selection(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
    ) -> bool {
        let Some(anchor) = self.drag_anchor else {
            return false;
        };
        let Some(hit) =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)
        else {
            return false;
        };
        let index = match hit {
            crate::render::NoteHit::Caret(index)
            | crate::render::NoteHit::Link { caret: index, .. }
            | crate::render::NoteHit::Checkbox { caret: index, .. } => index,
            crate::render::NoteHit::Image { start, end } => {
                if anchor <= start {
                    end
                } else {
                    start
                }
            }
        };
        self.buffer.set_cursor(anchor);
        self.buffer.clear_selection();
        if index > anchor {
            for _ in anchor..index {
                if !self.buffer.move_right(true) {
                    break;
                }
            }
        } else {
            for _ in index..anchor {
                if !self.buffer.move_left(true) {
                    break;
                }
            }
        }
        self.last_caret = self.buffer.cursor();
        true
    }

    fn drag_scroll_delta(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> Option<f64> {
        let (_, y) = self.drag_pointer?;
        let viewport = crate::render::notes_viewport(style, width, height);
        let overflow = if y < viewport.y {
            viewport.y - y
        } else if y >= viewport.bottom() {
            y - viewport.bottom()
        } else {
            return None;
        };
        let step = (overflow * 0.5).clamp(DRAG_SCROLL_MIN_STEP, DRAG_SCROLL_MAX_STEP);
        Some(if y < viewport.y { -step } else { step })
    }

    fn scroll_drag_step(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        now_ms: u64,
    ) -> bool {
        let Some(delta) = self.drag_scroll_delta(style, width, height) else {
            return false;
        };
        let (content_height, viewport_height) =
            crate::render::editor_scroll_extent(self, style, width, height);
        self.scroll_by_at(delta, content_height, viewport_height, now_ms)
    }

    fn drag_scroll_due(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        now_ms: u64,
    ) -> Option<u64> {
        let delta = self.drag_scroll_delta(style, width, height)?;
        let (content_height, viewport_height) =
            crate::render::editor_scroll_extent(self, style, width, height);
        let max = (content_height - viewport_height).max(0.0);
        let scroll = self.scroll_offset.clamp(0.0, max);
        let can_scroll = if delta < 0.0 {
            scroll > 0.0
        } else {
            scroll < max
        };
        can_scroll.then_some(now_ms.saturating_add(DRAG_SCROLL_FRAME_MS))
    }

    /// Next frame deadline while drag selection scrolls past an editor edge.
    pub fn drag_scroll_deadline(&self) -> Option<u64> {
        self.drag_scroll_deadline
    }

    /// Stop pending drag auto-scroll while keeping the selection anchor.
    pub fn cancel_drag_scroll(&mut self) {
        self.drag_pointer = None;
        self.drag_scroll_deadline = None;
    }

    /// Advance one drag-selection auto-scroll frame and extend the selection.
    pub fn advance_drag_scroll(
        &mut self,
        now_ms: u64,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> bool {
        if self.torn {
            return false;
        }
        let Some(deadline) = self.drag_scroll_deadline else {
            return false;
        };
        if now_ms < deadline {
            return false;
        }
        self.drag_scroll_deadline = None;
        if self.drag_anchor.is_none() {
            self.drag_pointer = None;
            return false;
        }
        let changed = self.scroll_drag_step(style, width, height, now_ms);
        if changed && let Some((x, y)) = self.drag_pointer {
            self.extend_drag_selection(style, width, height, x, y);
        }
        self.drag_scroll_deadline = self.drag_scroll_due(style, width, height, now_ms);
        changed
    }

    pub fn end_drag_select(&mut self) -> bool {
        let was_dragging = self.drag_anchor.take().is_some();
        self.cancel_drag_scroll();
        was_dragging
    }

    pub fn is_dragging_text(&self) -> bool {
        self.drag_anchor.is_some()
    }

    /// Start a drag-out candidate when the pointer presses inside the current
    /// non-empty selection; returns the selected text for `text/plain`.
    pub fn begin_selection_drag(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> Option<String> {
        if self.torn {
            return None;
        }
        let (start, end) = self.buffer.selection()?;
        if end <= start {
            return None;
        }
        self.scroll_offset =
            crate::render::editor_clamp_scroll(self, style, width, height, self.scroll_offset);
        let hit =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)?;
        let inside = match hit {
            crate::render::NoteHit::Caret(index) => index >= start && index <= end,
            crate::render::NoteHit::Image {
                start: hit_start,
                end: hit_end,
            } => hit_start >= start && hit_end <= end,
            crate::render::NoteHit::Link { .. } | crate::render::NoteHit::Checkbox { .. } => {
                return None;
            }
        };
        if !inside {
            return None;
        }
        self.last_click = None;
        self.drag_anchor = None;
        self.cancel_drag_scroll();
        self.focus_text();
        self.reset_blink(now_ms);
        Some(self.buffer.selected_text().unwrap_or_default())
    }

    /// Place the caret at a drop point when it hits the editor; otherwise keep
    /// the existing caret.
    pub fn place_drop_caret(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
    ) -> bool {
        if self.torn {
            return false;
        }
        self.scroll_offset =
            crate::render::editor_clamp_scroll(self, style, width, height, self.scroll_offset);
        let Some(hit) =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)
        else {
            return false;
        };
        let index = match hit {
            crate::render::NoteHit::Caret(index)
            | crate::render::NoteHit::Link { caret: index, .. }
            | crate::render::NoteHit::Checkbox { caret: index, .. } => index,
            crate::render::NoteHit::Image { end, .. } => end,
        };
        self.buffer.set_cursor(index);
        self.buffer.clear_selection();
        self.last_caret = index;
        self.focus_text();
        true
    }

    /// Handle one key press with the current wrapped view for vertical navigation.
    pub fn handle_key_in_view(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        now_ms: u64,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> NoteKeyAction {
        if self.torn || self.loading {
            return NoteKeyAction::Ignored;
        }
        let vertical = matches!(key, Key::Up | Key::Down)
            && !modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key;
        if vertical {
            self.reset_blink(now_ms);
            let target =
                crate::render::editor_visual_caret_move(self, style, width, height, key == Key::Up);
            let Some(target) = target else {
                return NoteKeyAction::Ignored;
            };
            if self.buffer.move_cursor_to(target, modifiers.shift) {
                self.last_caret = self.buffer.cursor();
                NoteKeyAction::Handled
            } else {
                NoteKeyAction::Ignored
            }
        } else {
            self.handle_key(key, modifiers, now_ms)
        }
    }

    /// Handle one key press, applying note chords and buffer editing.
    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers, now_ms: u64) -> NoteKeyAction {
        if self.torn || self.loading {
            return NoteKeyAction::Ignored;
        }
        if modifiers.ctrl
            && let Key::Character(ch) = key
        {
            match ch {
                's' | 'S' => {
                    if modifiers.shift {
                        return NoteKeyAction::SaveAs;
                    }
                    self.save_named();
                    return NoteKeyAction::Handled;
                }
                't' | 'T' if modifiers.shift => return NoteKeyAction::Reopen,
                'z' | 'Z' => {
                    if modifiers.shift {
                        self.redo(now_ms);
                    } else {
                        self.undo(now_ms);
                    }
                    return NoteKeyAction::Handled;
                }
                'y' | 'Y' => {
                    self.redo(now_ms);
                    return NoteKeyAction::Handled;
                }
                _ => {}
            }
        }
        self.reset_blink(now_ms);
        if !modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key
            && matches!(key, Key::Backspace | Key::Delete | Key::Left | Key::Right)
        {
            let note_path = PathBuf::from(&self.path);
            if self.handle_image_key(&note_path, key, modifiers.shift, now_ms) {
                return NoteKeyAction::Handled;
            }
        }
        let plain = !modifiers.ctrl && !modifiers.alt && !modifiers.super_key;
        let edits_text = (matches!(key, Key::Enter | Key::Backspace | Key::Delete)
            || matches!(&key, Key::Character(ch) if !ch.is_control()))
            && plain
            || (modifiers.ctrl
                && !modifiers.alt
                && !modifiers.super_key
                && matches!(key, Key::Backspace | Key::Delete));
        let before_selection = self.buffer.selection();
        let before_cursor = self.buffer.cursor();
        let changed = self.buffer.handle_key(&key, &modifiers);
        if !changed {
            return NoteKeyAction::Ignored;
        }
        if edits_text {
            let edit = match key {
                Key::Character(_) | Key::Enter if plain => Some(crate::render::NoteEdit {
                    start_char: before_selection
                        .map(|(start, _)| start)
                        .unwrap_or(before_cursor),
                    removed_chars: before_selection
                        .map(|(start, end)| end.saturating_sub(start))
                        .unwrap_or(0),
                    inserted_chars: 1,
                }),
                Key::Backspace | Key::Delete => {
                    if let Some((start, end)) = before_selection {
                        Some(crate::render::NoteEdit {
                            start_char: start,
                            removed_chars: end.saturating_sub(start),
                            inserted_chars: 0,
                        })
                    } else if modifiers.ctrl {
                        if matches!(key, Key::Backspace) {
                            let after = self.buffer.cursor();
                            Some(crate::render::NoteEdit {
                                start_char: after,
                                removed_chars: before_cursor.saturating_sub(after),
                                inserted_chars: 0,
                            })
                        } else {
                            None
                        }
                    } else if matches!(key, Key::Backspace) {
                        Some(crate::render::NoteEdit {
                            start_char: before_cursor.saturating_sub(1),
                            removed_chars: usize::from(before_cursor > 0),
                            inserted_chars: 0,
                        })
                    } else {
                        Some(crate::render::NoteEdit {
                            start_char: before_cursor,
                            removed_chars: 1,
                            inserted_chars: 0,
                        })
                    }
                }
                _ => None,
            };
            self.on_user_edit_with_edit(now_ms, edit);
            self.arm_save_timer(now_ms);
        }
        NoteKeyAction::Handled
    }

    fn handle_image_key(&mut self, note_path: &Path, key: Key, shift: bool, now_ms: u64) -> bool {
        if matches!(key, Key::Backspace | Key::Delete)
            && let Some((start, end)) = self.buffer.selection()
            && images::image_for_selection(note_path, self.buffer.text(), (start, end)).is_some()
        {
            return self.delete_image_range(start, end, now_ms);
        }
        if !crate::render::editor_may_have_images(self) {
            return false;
        }
        let cursor = self.buffer.cursor();
        let Some((start, end)) =
            images::image_range_at_cursor(note_path, self.buffer.text(), cursor)
        else {
            return false;
        };
        match key {
            Key::Right if cursor == start => {
                let changed = self.buffer.move_cursor_to(end, shift);
                if changed {
                    self.last_caret = self.buffer.cursor();
                }
                changed
            }
            Key::Left if cursor == end => {
                let changed = self.buffer.move_cursor_to(start, shift);
                if changed {
                    self.last_caret = self.buffer.cursor();
                }
                changed
            }
            Key::Backspace if cursor == end && self.buffer.selection().is_none() => {
                self.delete_image_range(start, end, now_ms)
            }
            Key::Delete if cursor == start && self.buffer.selection().is_none() => {
                self.delete_image_range(start, end, now_ms)
            }
            _ => false,
        }
    }

    fn apply_replay(&mut self, text: &str, cursor: usize, now_ms: u64) {
        self.applying = true;
        let mut buffer = TextBuffer::with_text(text);
        let clamped = cursor.min(buffer.char_count());
        buffer.set_cursor(clamped);
        self.buffer = buffer;
        self.bump_text_revision();
        self.pending_layout_edit.set(None);
        self.history_base_deferred = crate::history::exceeds_text_cap(text)
            && self.history.base.is_empty()
            && !text.is_empty();
        self.update_title();
        if crate::history::exceeds_text_cap(text) {
            self.last_text.clear();
            self.last_text_valid = false;
        } else {
            self.last_text = text.to_string();
            self.last_text_valid = true;
        }
        self.last_caret = clamped;
        self.applying = false;
        self.arm_save_timer(now_ms);
    }

    /// Undo one edit from the chain; false when nothing was reverted.
    pub fn undo(&mut self, now_ms: u64) -> bool {
        if self.torn {
            return false;
        }
        let Some(replay) = undo_step(&self.history, self.buffer.text()) else {
            return false;
        };
        self.history = replay.history;
        self.apply_replay(&replay.text, replay.cursor, now_ms);
        true
    }

    /// Redo one edit from the chain; false when nothing was replayed.
    pub fn redo(&mut self, now_ms: u64) -> bool {
        if self.torn {
            return false;
        }
        let Some(replay) = redo_step(&self.history, self.buffer.text()) else {
            return false;
        };
        self.history = replay.history;
        self.apply_replay(&replay.text, replay.cursor, now_ms);
        true
    }

    /// Persist the history chain with this process as owner.
    pub fn persist_history_now(&mut self, state: &mut NotesState, now_ms: u64) {
        let _ = state;
        if !self.history_writable {
            return;
        }
        if self.history_base_deferred {
            self.history.set_base(self.buffer.text());
            self.history_base_deferred = false;
        }
        self.history.cursor = self.buffer.cursor();
        self.history.owner = history_store::current_owner(&self.instance);
        self.history.updated = (store::now_ms().max(0) / 1000) as u64;
        let _ = now_ms;
        let _ = history_store::save_for_note(&self.paths, &self.history);
    }

    /// Persist the chain unless the window has been torn down.
    pub fn persist_history(&mut self, state: &mut NotesState, now_ms: u64) {
        if self.torn {
            return;
        }
        self.persist_history_now(state, now_ms);
    }

    fn settle_history(&mut self, state: &mut NotesState, now_ms: u64) {
        if self.torn {
            return;
        }
        self.persist_history(state, now_ms);
        self.history = history_store::reconcile(
            &self.history,
            &self.path,
            &store::read_note(Path::new(&self.path)),
        );
    }

    /// Next frame deadline for visible GIF image blocks while this note can
    /// animate; paused while restoring, unfocused or hidden.
    pub fn image_animation_deadline(&self, now_ms: u64) -> Option<u64> {
        if self.torn
            || self.loading
            || self.restoring
            || !self.focused
            || self.pad_opacity(now_ms) <= 0.001
        {
            return None;
        }
        let mut animations = self.image_animations.borrow_mut();
        animations.refresh(
            Path::new(&self.path),
            self.buffer.text(),
            self.text_revision,
            now_ms,
        );
        animations.deadline(now_ms)
    }

    /// Next frame deadline for animated image blocks visible in the current
    /// window; offscreen GIFs do not arm redraw deadlines.
    pub fn image_animation_deadline_in_view(
        &self,
        now_ms: u64,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> Option<u64> {
        if self.torn
            || self.loading
            || self.restoring
            || !self.focused
            || self.pad_opacity(now_ms) <= 0.001
        {
            return None;
        }
        let mut animations = self.image_animations.borrow_mut();
        animations.refresh(
            Path::new(&self.path),
            self.buffer.text(),
            self.text_revision,
            now_ms,
        );
        match crate::render::editor_visible_animated_paths(self, style, width, height) {
            Some(paths) => animations.deadline_for(&paths),
            None => animations.deadline(now_ms),
        }
    }

    fn advance_image_animations(&mut self, now_ms: u64) {
        let active =
            !self.torn && !self.restoring && self.focused && self.pad_opacity(now_ms) > 0.001;
        let mut animations = self.image_animations.borrow_mut();
        if active {
            animations.refresh(
                Path::new(&self.path),
                self.buffer.text(),
                self.text_revision,
                now_ms,
            );
        }
        animations.advance(now_ms, active);
    }

    pub(crate) fn paint_animated_image(
        &self,
        canvas: &tinshell_draw::Canvas,
        path: &Path,
        dest: tinshell_draw::Rect,
    ) -> bool {
        self.image_animations
            .borrow_mut()
            .paint_frame(canvas, path, dest)
    }

    #[cfg(test)]
    pub(crate) fn animation_cached_surface_count(&self) -> usize {
        self.image_animations.borrow().cached_surface_count()
    }

    /// Advance the shared scrollbar, GIF animations and the throttled auto-save timer.
    pub fn tick(&mut self, now_ms: u64, state: &mut NotesState, store: &ConfigStore) -> bool {
        if self.torn || self.loading {
            return false;
        }
        self.scrollbar.tick(now_ms as f64);
        self.advance_image_animations(now_ms);
        let Some(deadline) = self.save_deadline else {
            return false;
        };
        if deadline > now_ms {
            return false;
        }
        self.save_deadline = None;
        let contents = self.buffer.text().to_string();
        let ok = store::write_note_async(&self.paths, store, Path::new(&self.path), &contents);
        if ok {
            self.persist_history_now(state, now_ms);
        }
        ok
    }

    /// Flush pending edits and history on focus loss.
    pub fn focus_lost(&mut self, now_ms: u64, state: &mut NotesState, store: &ConfigStore) {
        self.focused = false;
        self.end_drag_select();
        if self.torn {
            return;
        }
        if self.save_deadline.take().is_some() {
            let contents = self.buffer.text().to_string();
            let ok = store::write_note_async(&self.paths, store, Path::new(&self.path), &contents);
            if ok {
                self.settle_history(state, now_ms);
            }
        } else {
            self.settle_history(state, now_ms);
        }
    }

    fn flush_now(&mut self, state: &mut NotesState, now_ms: u64) {
        self.save_deadline = None;
        let contents = self.buffer.text().to_string();
        let _ = store::write_note_sync(Path::new(&self.path), &contents);
        self.persist_history_now(state, now_ms);
    }

    /// Flush unless the window has been torn down.
    pub fn flush(&mut self, state: &mut NotesState, now_ms: u64) {
        if self.torn || self.loading {
            return;
        }
        self.flush_now(state, now_ms);
    }

    /// Flush and latch teardown; later operations write nothing.
    pub fn teardown(&mut self, state: &mut NotesState, now_ms: u64) {
        if self.torn {
            return;
        }
        self.torn = true;
        if self.loading {
            return;
        }
        self.flush_now(state, now_ms);
    }

    /// Ctrl+S: write the named save target, if one exists.
    pub fn save_named(&mut self) -> bool {
        if self.torn {
            return false;
        }
        let Some(named) = self.named_path.clone() else {
            return false;
        };
        let contents = self.buffer.text().to_string();
        let exported =
            match images::prepare_export(Path::new(&self.path), Path::new(&named), &contents) {
                Ok(contents) => contents,
                Err(error) => {
                    eprintln!("tinshell-notes: export failed: {error}");
                    return false;
                }
            };
        store::write_note_sync(Path::new(&named), &exported)
    }

    /// Prompt payload for save-as.
    pub fn save_as_prompt(&self, store: &ConfigStore) -> SaveAsPrompt {
        let first = crate::markdown::display_title(self.buffer.text());
        let default_path = store::save_as_default_path(&self.paths, store, &first, &self.base_name);
        SaveAsPrompt {
            mode: "text".to_string(),
            title: "save note as file".to_string(),
            body: "Write this note to a markdown file.".to_string(),
            placeholder: default_path.to_string_lossy().into_owned(),
        }
    }

    /// Claim the save-as slot for one in-flight prompt.
    pub fn begin_save_as(&mut self) -> Option<u64> {
        if self.saving || self.torn {
            return None;
        }
        static SAVE_AS_SEQ: AtomicU64 = AtomicU64::new(0);
        self.saving = true;
        let token = SAVE_AS_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        self.saving_token = Some(token);
        Some(token)
    }

    /// Apply one prompt answer to this editor's save-as slot.
    pub fn apply_save_as(
        &mut self,
        state: &mut NotesState,
        store: &ConfigStore,
        token: u64,
        answer: Option<String>,
    ) -> SaveAsOutcome {
        if self.saving_token != Some(token) {
            return SaveAsOutcome::Skipped;
        }
        self.saving = false;
        self.saving_token = None;
        (|| {
            let answer = answer?;
            let out = answer.trim();
            if out.is_empty() || out.starts_with("error:") {
                return Some(SaveAsOutcome::Cancelled);
            }
            if self.torn {
                return Some(SaveAsOutcome::Cancelled);
            }
            let target = store::expand_tilde(out, &self.paths.home);
            if let Some(parent) = Path::new(&target)
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                let _ = store::ensure_dir(parent);
            }
            let contents = self.buffer.text().to_string();
            let exported = match images::prepare_export(
                Path::new(&self.path),
                Path::new(&target),
                &contents,
            ) {
                Ok(contents) => contents,
                Err(error) => {
                    eprintln!("tinshell-notes: export failed: {error}");
                    return Some(SaveAsOutcome::Failed);
                }
            };
            if !store::write_note_async(&self.paths, store, Path::new(&target), &exported) {
                return Some(SaveAsOutcome::Failed);
            }
            self.named_path = Some(target.clone());
            let _ = SessionTracker::set_named_target(state, &self.path, &target);
            Some(SaveAsOutcome::Saved(target))
        })()
        .unwrap_or(SaveAsOutcome::Cancelled)
    }

    /// Run the save-as prompt, write the target, remember it and notify.
    pub fn save_as_with(
        &mut self,
        state: &mut NotesState,
        store: &ConfigStore,
        prompter: &mut dyn NotePrompter,
        _now_ms: u64,
    ) -> SaveAsOutcome {
        let Some(token) = self.begin_save_as() else {
            return SaveAsOutcome::Skipped;
        };
        let prompt = self.save_as_prompt(store);
        let answer = prompter.ask_input(&prompt);
        let outcome = self.apply_save_as(state, store, token, answer);
        if let SaveAsOutcome::Saved(target) = &outcome {
            prompter.notify_saved(target);
        }
        outcome
    }

    /// Edit history summary for the `notes history` command.
    pub fn history_info(&self) -> HistoryInfo {
        HistoryInfo {
            path: self.path.clone(),
            steps: self.history.steps.len(),
            at: self.history.at,
            folded: self.history.folded,
            read_only: !self.history_writable,
        }
    }

    /// True while a save-as prompt is running.
    pub fn is_saving(&self) -> bool {
        self.saving
    }

    /// Configured auto-save delay used by this editor.
    pub fn debounce_ms(&self) -> u64 {
        self.debounce_ms
    }

    /// Current history chain, for tests and debug views.
    pub fn history_steps(&self) -> &[HistoryStep] {
        &self.history.steps
    }

    /// Current owner stamped on the chain.
    pub fn history_owner(&self) -> &HistoryOwner {
        &self.history.owner
    }
}

/// First line of the note text, trimmed.
pub fn first_line(text: &str) -> String {
    let line = match text.find('\n') {
        Some(index) => &text[..index],
        None => text,
    };
    line.trim().to_string()
}

fn slice_utf16(text: &str, max_units: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().take(max_units).collect();
    String::from_utf16_lossy(&units)
}

fn css_ease_out(t: f64) -> f64 {
    // CSS ease-out is cubic-bezier(0, 0, 0.58, 1).
    let x: f64 = t.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let mut low: f64 = 0.0;
    let mut high: f64 = 1.0;
    for _ in 0..24 {
        let mid = (low + high) / 2.0;
        let x_at = 3.0 * (1.0 - mid).powi(2) * mid * 0.0
            + 3.0 * (1.0 - mid) * mid * mid * 0.58
            + mid.powi(3);
        if x_at < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    let u = (low + high) / 2.0;
    3.0 * (1.0 - u).powi(2) * u * 0.0 + 3.0 * (1.0 - u) * u * u * 1.0 + u.powi(3)
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod tests;
