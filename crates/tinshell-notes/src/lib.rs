//! Notes app: note windows, session state, edit history, rendering and commands.

pub mod app;
pub(crate) mod clipboard;
pub mod commands;
pub mod config;
pub mod context_menu;
pub mod editor;
pub mod history;
pub mod history_store;
pub(crate) mod images;
pub mod markdown;
pub mod notes;
pub mod render;
pub mod session;
pub mod state;
pub mod store;
pub mod style;
pub mod window;

pub use app::{CloseMode, NotesApp, OpenWindow};
pub use config::{defaults, open, schema};
pub use context_menu::{NoteContextMenu, NoteContextMenuLayout};
pub use editor::{
    EditorOptions, HistoryInfo, NoteEditor, NoteKeyAction, NoteLinkOpener, NotePrompter,
    NullPrompter, RoutePrompter, SaveAsOutcome, SaveAsPrompt, SystemNoteLinkOpener,
};
pub use history::{
    HistoryOrigin, HistoryOwner, HistoryReplay, HistoryStatus, HistoryStep, MAX_LOG_BYTES,
    MAX_STEP_CHARS, MAX_STEPS, MAX_TEXT_CHARS, NoteHistory,
};
pub use notes::{COLD_START_GRACE_MS, ColdStart, NoteRegistry};
pub use render::{
    NoteRenderGeometry, NoteRenderInput, note_geometry, render_editor_png, render_editor_surface,
    render_note, render_note_png, render_note_surface,
};
pub use session::{
    HyprClient, HyprlandBridge, MapPlacement, SessionTick, SessionTracker, SystemHyprland,
    map_rule_code,
};
pub use state::{ClosedNote, NoteGeometry, NotesState, OpenNoteEntry, STATE_APP};
pub use style::NotesStyle;
pub use window::NoteWindowSpec;
