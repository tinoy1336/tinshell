//! Notes app: note windows, session state, edit history and command routes.

pub mod app;
pub mod commands;
pub mod config;
pub mod history;
pub mod history_store;
pub mod notes;
pub mod session;
pub mod state;
pub mod style;
pub mod window;

pub use app::NotesApp;
pub use config::{defaults, open, schema};
pub use notes::NoteRegistry;
pub use session::SessionTracker;
pub use state::{ClosedNote, NoteGeometry, NotesState, OpenNoteEntry, STATE_APP};
pub use style::NotesStyle;
pub use window::NoteWindowSpec;
