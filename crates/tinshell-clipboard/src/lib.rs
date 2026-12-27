//! Clipboard app: history capture, store, thumbnails, picker, preview and
//! command surface.

pub mod app;
pub mod capture;
pub mod commands;
pub mod config;
pub mod gif;
pub mod md5;
pub mod picker;
pub mod preview;
pub mod store;
pub mod style;
pub mod thumbs;
pub mod time;

#[cfg(test)]
mod test_support;

pub use app::ClipboardApp;
pub use capture::{
    CaptureBackend, CaptureClock, CaptureMachine, CaptureOutcome, CaptureSettings, LiveBackend,
    ProbeKind, RestoreOutcome, probe_order,
};
pub use config::{defaults, open, schema};
pub use picker::{PickerRenderState, PickerState, RowControl, compute_rows, render_picker_png};
pub use preview::{
    PreviewHost, annotate_entry, annotate_router_argv, annotate_tokens, preview_entry,
    preview_tokens,
};
pub use store::{ClipboardEntry, ClipboardEntryMeta, ClipboardStore, EntryMime, ImageExt};
pub use style::ClipboardStyle;
pub use thumbs::ThumbnailStore;
