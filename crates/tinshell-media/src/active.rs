//! Active transport window selection for commands and MPRIS.

/// Tracks the transport window commands and MPRIS point at: the most recent
/// window that started playing, else the last focused transport window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveMedia {
    playing: Option<usize>,
    focused: Option<usize>,
}

impl ActiveMedia {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_playing(&mut self, index: Option<usize>) {
        self.playing = index;
    }

    pub fn set_focused(&mut self, index: Option<usize>) {
        self.focused = index;
    }

    pub fn active_transport(&self) -> Option<usize> {
        self.playing.or(self.focused)
    }

    pub fn clear(&mut self, index: usize) {
        if self.playing == Some(index) {
            self.playing = None;
        }
        if self.focused == Some(index) {
            self.focused = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_window_wins_over_focused_and_close_clears_both() {
        let mut active = ActiveMedia::new();
        assert_eq!(active.active_transport(), None);
        active.set_focused(Some(1));
        assert_eq!(active.active_transport(), Some(1));
        active.set_playing(Some(2));
        assert_eq!(active.active_transport(), Some(2));
        active.clear(2);
        assert_eq!(active.active_transport(), Some(1));
        active.clear(1);
        assert_eq!(active.active_transport(), None);
    }
}
