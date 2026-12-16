//! GStreamer playback pipeline constraints.
//!
//! One fresh `playbin3` pipeline is built per media load. Reusing one through
//! `set_uri` leaves stale duration and position values after an end-of-stream
//! auto-advance. `GstPlay.Play` is not used because its video renderer is a
//! GObject interface that cannot be implemented here; the `video-sink` property
//! takes `gtk4paintablesink` directly.
//!
//! Decoder feature ranks keep video decode on the integrated GPU: NVIDIA's
//! `nvcodec` decoders otherwise outrank VA-API and run on the discrete GPU.
//! GStreamer initializes on the first play request, never at process start.

/// Feature-rank override applied before `Gst.init`.
pub const GST_DECODER_RANK: &str = "nvh264dec:0,nvh265dec:0,nvvp8dec:0,nvvp9dec:0,nvav1dec:0,nvjpegdec:0,nvmpeg2videodec:0,nvmpeg4videodec:0,nvmpegvideodec:0";
/// Element factory for the player pipeline.
pub const PIPELINE_FACTORY: &str = "playbin3";
/// Element factory for the video sink.
pub const VIDEO_SINK_FACTORY: &str = "gtk4paintablesink";
/// Minimum accepted position poll period.
pub const MIN_POLL_MS: f64 = 250.0;
/// Default position poll period.
pub const DEFAULT_POLL_MS: f64 = 1000.0;

/// Pipeline poll configuration with the minimum clamp applied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PipelineConfig {
    pub poll_interval_ms: f64,
}

impl PipelineConfig {
    pub fn new(poll_interval_ms: f64) -> Self {
        let poll = if poll_interval_ms.is_finite() {
            poll_interval_ms.max(MIN_POLL_MS)
        } else {
            DEFAULT_POLL_MS
        };
        Self {
            poll_interval_ms: poll,
        }
    }
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self::new(DEFAULT_POLL_MS)
    }
}

impl PipelineConfig {
    pub fn from_store(store: &tinshell_config::ConfigStore) -> Self {
        let poll = store
            .get("timing.pollIntervalMs")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(DEFAULT_POLL_MS);
        Self::new(poll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_period_clamps_to_the_minimum_and_reads_config() {
        let store = tinshell_config::ConfigStore::new(
            "/nonexistent/media.json",
            crate::config::schema(),
            crate::config::defaults(),
        );
        assert_eq!(PipelineConfig::from_store(&store).poll_interval_ms, 1000.0);
        assert_eq!(PipelineConfig::new(100.0).poll_interval_ms, 250.0);
        assert_eq!(
            PipelineConfig::new(f64::NAN).poll_interval_ms,
            DEFAULT_POLL_MS
        );
        assert!(GST_DECODER_RANK.contains("nvh264dec:0"));
        assert_eq!(PIPELINE_FACTORY, "playbin3");
        assert_eq!(VIDEO_SINK_FACTORY, "gtk4paintablesink");
    }
}
