//! MPRIS identity and status mapping for the media transport.

use crate::types::MediaStatus;

/// Object path exported by the MPRIS server.
pub const MPRIS_OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
/// Root MPRIS interface.
pub const MPRIS_ROOT_INTERFACE: &str = "org.mpris.MediaPlayer2";
/// Player MPRIS interface.
pub const MPRIS_PLAYER_INTERFACE: &str = "org.mpris.MediaPlayer2.Player";

/// MPRIS playback status string for one transport status.
pub fn playback_status(status: &MediaStatus) -> &'static str {
    if status.title.is_empty() && status.playlist.is_empty() {
        "Stopped"
    } else if status.pause {
        "Paused"
    } else {
        "Playing"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PlaylistEntry;

    #[test]
    fn playback_status_maps_from_transport_state() {
        let mut status = MediaStatus::empty();
        assert_eq!(playback_status(&status), "Stopped");
        status.title = "track".into();
        status.pause = true;
        assert_eq!(playback_status(&status), "Paused");
        status.pause = false;
        assert_eq!(playback_status(&status), "Playing");
        status.title.clear();
        status.playlist.push(PlaylistEntry {
            filename: "/tmp/a.mp3".into(),
            title: None,
            current: true,
            playing: true,
        });
        assert_eq!(playback_status(&status), "Playing");
        assert_eq!(MPRIS_OBJECT_PATH, "/org/mpris/MediaPlayer2");
        assert_eq!(MPRIS_ROOT_INTERFACE, "org.mpris.MediaPlayer2");
        assert_eq!(MPRIS_PLAYER_INTERFACE, "org.mpris.MediaPlayer2.Player");
    }
}
