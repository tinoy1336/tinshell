//! MPRIS polling, transport commands and window stepping.

use super::*;

impl MediaApp {
    pub(super) fn poll_mpris(&mut self) {
        let calls = match self.mpris.as_mut() {
            Some(server) => server.poll_calls(),
            None => return,
        };
        for call in calls {
            let status = self.active_status().unwrap_or_else(MediaStatus::empty);
            let reply = match self.mpris.as_mut() {
                Some(server) => server.reply_to(&call, &status),
                None => return,
            };
            let Some(reply) = reply else {
                continue;
            };
            let seeked_target = if let Some(seeked) = reply.seeked_us {
                let position = status.time_pos.unwrap_or(0.0) * 1_000_000.0;
                Some(match reply.command {
                    Some(MprisCommand::SetPosition(position)) => position,
                    Some(MprisCommand::SeekOffset(_)) => (position + seeked as f64).round() as i64,
                    _ => seeked,
                })
            } else {
                None
            };
            if let Some(command) = reply.command {
                self.apply_mpris_command(command);
            }
            if let Some(target) = seeked_target
                && let Some(server) = self.mpris.as_mut()
            {
                server.emit_seeked(target.max(0));
            }
        }
    }

    pub fn apply_mpris_command(&mut self, command: MprisCommand) {
        if self.active_window_loading() {
            return;
        }
        match command {
            MprisCommand::Play => self.transport_play(),
            MprisCommand::Pause => self.transport_pause(),
            MprisCommand::Toggle => self.transport_toggle(),
            MprisCommand::Next => self.transport_next(),
            MprisCommand::Previous => self.transport_prev(),
            MprisCommand::SeekOffset(offset) => {
                let Some(index) = self.active_transport_index() else {
                    return;
                };
                let status = self.windows[index].pipeline.status();
                let target = status.time_pos.unwrap_or(0.0) + offset as f64 / 1_000_000.0;
                self.windows[index].pipeline.seek_seconds(target);
                self.pump();
            }
            MprisCommand::SetPosition(position) => {
                if let Some(index) = self.active_transport_index() {
                    self.windows[index]
                        .pipeline
                        .seek_seconds(position as f64 / 1_000_000.0);
                    self.pump();
                }
            }
            MprisCommand::OpenUri(uri) => {
                if let Some(index) = self.active_transport_index() {
                    let id = self.windows[index].id;
                    let _ = self.begin_media_load(id, uri, false);
                } else {
                    let _ = self.open_path_deferred(Some(&uri));
                }
            }
            MprisCommand::SetSpeed(rate) => {
                if let Some(index) = self.active_transport_index() {
                    self.windows[index].pipeline.set_speed(rate);
                    self.pump();
                }
            }
            MprisCommand::SetVolume(volume) => {
                if let Some(index) = self.active_transport_index() {
                    self.windows[index].pipeline.set_volume(volume);
                    self.pump();
                }
            }
            MprisCommand::Raise | MprisCommand::Quit => {}
        }
        self.mark_state_changed();
    }

    pub fn transport_toggle(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.toggle();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn transport_play(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.play();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn transport_pause(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.pause();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn transport_next(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.next();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn transport_prev(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.prev();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn active_pipeline_mut(&mut self) -> Option<&mut Pipeline> {
        if self.active_window_loading() {
            return None;
        }
        let index = self.active_transport_index()?;
        Some(&mut self.windows[index].pipeline)
    }

    pub fn active_viewer_id(&self) -> Option<usize> {
        self.active_viewer_index()
            .map(|index| self.windows[index].id)
    }

    pub fn active_viewer_has_ring(&self) -> bool {
        self.active_viewer_index()
            .is_some_and(|index| self.windows[index].state.has_ring())
    }

    pub fn step_active_viewer(&mut self, delta: isize) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_viewer_index() {
            let id = self.windows[index].id;
            self.windows[index].state.step(delta);
            self.refresh_preload_schedule(id);
            self.refresh_active();
            self.mark_state_changed();
        }
    }
}
