//! Media app: viewer and transport windows, playback pipeline contracts,
//! playlists, MPRIS identity, zoom arithmetic and command routes.

pub mod active;
pub mod animated;
pub mod app;
pub mod classify;
pub mod commands;
pub mod config;
pub mod mpris;
pub mod pipeline;
pub mod style;
pub mod types;
pub mod window;
pub mod zoom;

pub use active::ActiveMedia;
pub use app::MediaApp;
pub use classify::{MediaKind, is_still_image, media_kind};
pub use config::{defaults, open, schema};
pub use pipeline::{GST_DECODER_RANK, PipelineConfig};
pub use style::MediaStyle;
pub use types::{MediaStatus, PlaylistEntry};
pub use window::{MediaWindowMode, MediaWindowSpec, window_title};
pub use zoom::{
    ZOOM_MAX, ZOOM_MIN, ZOOM_STEP, Zoom, ZoomLabel, fit_scale, stepped_zoom, zoom_label,
};
