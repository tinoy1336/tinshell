//! Note editor model: buffer, title, history, auto-save, save-as and teardown.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;
use tinshell_ui::DOUBLE_CLICK_MS;

use serde::Serialize;
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_ui::scroll::{FlickScroll, ScrollSource, Scrollbar, ScrollbarSpec};
use tinshell_ui::{Key, Modifiers, TextBuffer};

use crate::context_menu::NoteContextMenu;

use crate::config;
use crate::history::{
    HistoryOrigin, HistoryOwner, HistoryStep, NoteHistory, record as record_step,
    record_standalone as record_standalone_step, redo as redo_step, undo as undo_step,
};
use crate::history_store;
use crate::images::{self, ClipboardImage};
use crate::session::{SessionTracker, run_bounded};
use crate::state::NotesState;
use crate::store;

mod animation;
mod edit;
mod history;
mod input;
mod persist;
mod scroll;
mod typing;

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
    let encoded = tinshell_app::base64::encode(prompt.to_json().as_bytes());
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
    context_menu: Option<NoteContextMenu>,
    context_menu_frost: RefCell<Option<tinshell_ui::PopupSurfaceCache>>,
    text_revision: u64,
    history_base_deferred: bool,
    isolate_next_step: bool,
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

/// Owned inputs for off-thread note preparation.
pub(crate) struct PrepareNoteInput {
    pub paths: Paths,
    pub store: ConfigStore,
    pub instance: String,
    pub path: String,
    pub initial: Option<String>,
    pub now_ms: u64,
    pub style: crate::style::NotesStyle,
    pub width: f64,
    pub height: f64,
}

/// Read/load and prepare one note off the UI thread. `initial` bypasses the
/// file read for a new blank note while still creating its storage file.
pub(crate) fn prepare_note(input: PrepareNoteInput) -> PreparedNote {
    let PrepareNoteInput {
        paths,
        store,
        instance,
        path,
        initial,
        now_ms,
        style,
        width,
        height,
    } = input;
    let contents = initial.unwrap_or_else(|| store::read_note(Path::new(&path)));
    let _ = store::ensure_dir(&store::storage_dir(&paths, &store));
    let _ = store::write_note_if_changed(Path::new(&path), &contents);
    let history = history_store::load_for_note(&paths, &instance, &path, &contents, now_ms);
    images::prepare_note_assets(Path::new(&path), &contents);
    let layout = crate::render::prepare_layout(Path::new(&path), &contents, &style, width, height);
    PreparedNote {
        contents,
        history,
        layout,
    }
}

/// One flick axis sample delivered to a note editor.
pub struct FlickSample {
    pub dx: f64,
    pub dy: f64,
    pub source: ScrollSource,
    pub stop: bool,
    pub timestamp_ms: u64,
}

/// Borrowed editor construction context.
#[derive(Clone, Copy)]
pub struct EditorEnv<'a> {
    pub paths: &'a Paths,
    pub store: &'a ConfigStore,
    pub state: &'a NotesState,
    pub instance: &'a str,
}

impl NoteEditor {
    /// Create one editor synchronously, loading history and reconciling disk.
    pub fn create(
        env: EditorEnv<'_>,
        path: &str,
        name: &str,
        contents: impl Into<String>,
        options: EditorOptions,
        now_ms: u64,
    ) -> Self {
        let style = crate::style::NotesStyle::from_store(env.store);
        let prepared = prepare_note(PrepareNoteInput {
            paths: env.paths.clone(),
            store: env.store.clone(),
            instance: env.instance.to_string(),
            path: path.to_string(),
            initial: Some(contents.into()),
            now_ms,
            style,
            width: 0.0,
            height: 0.0,
        });
        Self::from_prepared(env, path, name, prepared, options, now_ms)
    }

    /// Create the uninteractive placeholder shown while preparation runs.
    pub fn begin_loading(
        env: EditorEnv<'_>,
        path: &str,
        name: &str,
        options: EditorOptions,
        now_ms: u64,
    ) -> Self {
        let EditorEnv {
            paths,
            store,
            state,
            instance,
        } = env;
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
            context_menu_frost: RefCell::new(None),
            text_revision: 0,
            history_base_deferred: false,
            isolate_next_step: false,
            layout_cache: RefCell::new(crate::render::NoteLayoutCache::default()),
            image_animations: RefCell::new(images::ImageAnimations::default()),
            pending_layout_edit: Cell::new(None),
            prepared_layout: None,
            loading: true,
            loading_frame: 0,
        }
    }

    /// Apply prepared content/history/layout and enable interaction.
    pub(crate) fn from_prepared(
        env: EditorEnv<'_>,
        path: &str,
        name: &str,
        prepared: PreparedNote,
        options: EditorOptions,
        now_ms: u64,
    ) -> Self {
        let EditorEnv {
            paths,
            store,
            state,
            instance,
        } = env;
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
            context_menu_frost: RefCell::new(None),
            text_revision: 0,
            history_base_deferred,
            isolate_next_step: false,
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
