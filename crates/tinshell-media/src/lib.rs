//! Media app: viewer and transport windows, playback pipeline model, animated
//! images, preview preference, MPRIS identity and command routes.

pub mod active;
pub mod animated;
pub mod app;
pub mod cache;
pub mod classify;
pub mod commands;
pub mod config;
pub mod cover_art;
pub mod gstreamer;
pub mod media_load;
pub mod mpris;
pub mod picker;
pub mod pipeline;
pub mod render;
pub mod state;
pub mod types;
pub mod window;
pub mod zoom;

#[cfg(test)]
mod test_support;

pub use active::ActiveMedia;
pub use app::{BackendFactory, MediaApp, MediaWindow};
pub use cache::StillCache;
pub use classify::{MediaKind, is_still_image, media_kind};
pub use config::{defaults, open, prune_removed_keys, schema};
pub use cover_art::{CoverArt, CoverArtSource, folder_cover_path, load_cover_art};
pub use gstreamer::{
    AudioSinkConfig, DEFAULT_PLAY_FLAGS, DEFAULT_VIDEO_CAPS, GStreamerBackend, GStreamerOptions,
    PlayFlags, VideoSinkConfig, default_backend,
};
pub use pipeline::{
    BackendEvent, Frame, GST_DECODER_RANK, MediaEvent, Pipeline, PipelineConfig, PlaybackBackend,
    SimulatedBackend, StreamTags, UnavailableBackend, file_uri, format_time, to_uri_with_home,
};
pub use render::{
    MediaHover, MediaLayout, MediaRenderInput, WINDOW_RADIUS, compute_media_layout,
    draw_media_window, media_hit_map, render_media_png,
};
pub use state::{
    MediaState, MediaWindowPayload, MediaZoomPayload, media_window_session_key, ring_target_exists,
    target_is_restorable,
};
pub use tinshell_services::media_preview::{PreviewMode, PreviewSettings, PreviewStore};
pub use types::{MediaStatus, MediaTransport, PlaylistEntry};
pub use window::{
    ControlsState, KeyOutcome, MediaWindowMode, MediaWindowSpec, MediaWindowState, RingLoad,
    Target, resolve_target, ring_for, window_title,
};
pub use zoom::{
    PanOffset, PictureSpace, PinchAnchor, ZOOM_MAX, ZOOM_MIN, ZOOM_STEP, Zoom, ZoomAction,
    ZoomLabel, fit_scale, pan_limits, parse_zoom_action, picture_rect, pinch_transform,
    stepped_zoom, zoom_label, zoom_pan_for_anchor, zoomed_extent,
};
