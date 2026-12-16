//! Playback transport contracts shared by media windows and MPRIS.

use serde::{Deserialize, Serialize};

/// One playlist entry as the transport consumer reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub playing: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Transport state reported by `media status` and MPRIS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaStatus {
    pub time_pos: Option<f64>,
    pub duration: Option<f64>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub pause: bool,
    pub volume: f64,
    pub mute: bool,
    pub speed: f64,
    pub playlist: Vec<PlaylistEntry>,
}

impl Default for MediaStatus {
    fn default() -> Self {
        Self::empty()
    }
}

impl MediaStatus {
    pub fn empty() -> Self {
        Self {
            time_pos: None,
            duration: None,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            pause: true,
            volume: 100.0,
            mute: false,
            speed: 1.0,
            playlist: Vec::new(),
        }
    }
}

/// Transport operations one media window exposes to commands and MPRIS.
///
/// Video output is the consumer's responsibility: a playbin3 video sink
/// produces frames for the window's paint surface, as in tinshell v1's
/// `gtk4paintablesink` path.
pub trait MediaTransport {
    fn open(&mut self, target: &str);
    fn append(&mut self, target: &str);
    fn toggle(&mut self);
    fn play(&mut self);
    fn pause(&mut self);
    fn seek_seconds(&mut self, seconds: f64);
    fn set_volume(&mut self, volume: f64);
    fn volume(&self) -> f64;
    fn toggle_mute(&mut self);
    fn set_speed(&mut self, speed: f64);
    fn next(&mut self);
    fn prev(&mut self);
    fn play_index(&mut self, index: usize);
    fn remove_index(&mut self, index: usize);
    fn clear_playlist(&mut self);
    fn shuffle(&mut self);
    fn playlist(&self) -> Vec<PlaylistEntry>;
    fn status(&self) -> MediaStatus;
    fn shutdown(&mut self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_serializes_with_camel_case_keys() {
        let status = MediaStatus::empty();
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value["timePos"], serde_json::Value::Null);
        assert_eq!(value["duration"], serde_json::Value::Null);
        assert_eq!(value["pause"], true);
        assert_eq!(value["volume"], 100.0);
        assert_eq!(value["speed"], 1.0);
        assert_eq!(value["playlist"], serde_json::json!([]));
    }

    #[test]
    fn playlist_entry_omits_false_flags_and_absent_title() {
        let entry = PlaylistEntry {
            filename: "/tmp/clip.mp4".into(),
            title: None,
            current: false,
            playing: false,
        };
        let value = serde_json::to_value(&entry).unwrap();
        assert_eq!(value["filename"], "/tmp/clip.mp4");
        assert!(value.get("title").is_none());
        assert!(value.get("current").is_none());
    }
}
