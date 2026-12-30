use super::*;
use crate::config::APPLET_OVERFLOW;

impl DockRow {
    /// Re-anchor the move-mode disc to the current placement after the output
    /// size or orientation changes, dropping any stale drag and snap offsets.
    pub(super) fn reset_move_for_screen(&mut self) {
        self.move_dragging = false;
        self.move_snap_pos = None;
        self.fly_from = None;
        self.fly_to = None;
        self.move_drag_last_x = 0.0;
        self.move_drag_last_y = 0.0;
        let geometry = self.geometry.clone();
        let centre = self.overflow_disc_centre_for(&geometry);
        let (x, y) = self.free_margins_for_disc_centre(centre.0, centre.1);
        self.move_x = x;
        self.move_y = y;
    }
    pub fn enter_move_mode(&mut self, now_ms: f64) {
        if self.move_mode {
            return;
        }
        if self.overflow_transition.is_some() || self.interaction_blocked {
            self.settle_transition_end();
        }
        self.move_mode = true;
        self.move_dragging = false;
        self.move_snap_pos = None;
        self.collapse_deadline_ms = None;
        self.revealed = false;
        self.revealing = false;
        self.pending_visible.clear();
        self.pending_hide.clear();
        self.deferred_movement = false;
        self.deferred_hidden_base.clear();
        self.entry_anims.clear();
        self.revealed_entries.clear();
        self.caret_anim = None;
        self.overflow_rot = self.caret_angles.0;
        let _ = now_ms;
        for entry in &mut self.entries {
            if entry.name != APPLET_OVERFLOW {
                entry.hidden = true;
                entry.suppressed = true;
            } else {
                entry.hidden = false;
                entry.suppressed = false;
            }
        }
        let centre = self.overflow_disc_centre_for(&self.geometry);
        let (x, y) = self.free_margins_for_disc_centre(centre.0, centre.1);
        self.move_x = x;
        self.move_y = y;
        self.fly_from = None;
        self.fly_to = None;
        self.move_exit_deadline_ms = Some(now_ms + self.config.timing.move_mode_timeout.max(0.0));
    }
    pub fn exit_move_mode(&mut self) {
        if !self.move_mode {
            return;
        }
        self.move_mode = false;
        self.move_dragging = false;
        self.move_snap_pos = None;
        self.move_exit_deadline_ms = None;
        self.fly_from = None;
        self.fly_to = None;
        self.entry_anims.clear();
        self.revealed_entries.clear();
        self.caret_anim = None;
        let revealed = self.revealed;
        self.apply_offsets(revealed);
        let hidden_names = self.hidden_names();
        let dock_visible = self.dock_visible;
        for entry in &mut self.entries {
            let hidden = entry.name != APPLET_OVERFLOW
                && (hidden_names.contains(&entry.name) || !dock_visible);
            entry.hidden = hidden;
            entry.suppressed = false;
        }
        self.overflow_rot = if self.revealed {
            self.caret_angles.1
        } else {
            self.caret_angles.0
        };
    }
    pub fn free_margin_keys(&self) -> (&'static str, &'static str) {
        let row_key = match self.geometry.row_axis {
            Axis::X => "left",
            Axis::Y => "top",
        };
        let grow_key = match (self.geometry.grow_axis, self.geometry.grow_dir < 0) {
            (Axis::Y, true) => "bottom",
            (Axis::Y, false) => "top",
            (Axis::X, true) => "right",
            (Axis::X, false) => "left",
        };
        if self.geometry.row_axis == Axis::X {
            (row_key, grow_key)
        } else {
            (grow_key, row_key)
        }
    }
    pub(super) fn free_margins_for_disc_centre(&self, cx: f64, cy: f64) -> (f64, f64) {
        let size = self.config.layout.icon_size;
        let (w, h) = window_dims(&self.geometry, &self.config);
        let (dx, dy) = disc_origin(&self.geometry, &self.config, w, h);
        if self.geometry.row_axis == Axis::X {
            (
                cx - dx - size / 2.0,
                if self.geometry.grow_dir < 0 {
                    self.screen_h - h + dy + size / 2.0 - cy
                } else {
                    cy - dy - size / 2.0
                },
            )
        } else {
            (
                if self.geometry.grow_dir < 0 {
                    self.screen_w - w + dx + size / 2.0 - cx
                } else {
                    cx - dx - size / 2.0
                },
                cy - dy - size / 2.0,
            )
        }
    }
    pub fn overflow_disc_centre_live(&self) -> (f64, f64) {
        let size = self.config.layout.icon_size;
        let (w, h) = window_dims(&self.geometry, &self.config);
        let (wx, wy) = match self.geometry.row_axis {
            Axis::X => (
                self.move_x,
                if self.geometry.grow_dir < 0 {
                    self.screen_h - self.move_y - h
                } else {
                    self.move_y
                },
            ),
            Axis::Y => (
                if self.geometry.grow_dir < 0 {
                    self.screen_w - self.move_x - w
                } else {
                    self.move_x
                },
                self.move_y,
            ),
        };
        let (dx, dy) = disc_origin(&self.geometry, &self.config, w, h);
        (wx + dx + size / 2.0, wy + dy + size / 2.0)
    }
    pub fn overflow_disc_centre_for(&self, geometry: &DockGeometry) -> (f64, f64) {
        let size = self.config.layout.icon_size;
        let offsets = self.compute_offsets_for_visible_mode(geometry, OverflowMode::Hide, &[]);
        let slot = offsets.get(APPLET_OVERFLOW).copied().unwrap_or(0.0);
        let (w, h) = window_dims(geometry, &self.config);
        let margin = geometry.margin;
        let (wx, wy) = match geometry.grow_axis {
            Axis::Y => (
                slot,
                if geometry.grow_dir < 0 {
                    self.screen_h - margin.bottom - h
                } else {
                    margin.top
                },
            ),
            Axis::X => (
                if geometry.grow_dir < 0 {
                    self.screen_w - margin.right - w
                } else {
                    margin.left
                },
                slot,
            ),
        };
        let (dx, dy) = disc_origin(geometry, &self.config, w, h);
        (wx + dx + size / 2.0, wy + dy + size / 2.0)
    }
    pub fn begin_move_drag(&mut self, from_touch: bool, now_ms: f64) {
        if !self.move_mode {
            return;
        }
        self.fly_from = None;
        self.fly_to = None;
        self.move_drag_from_touch = from_touch;
        self.move_drag_last_x = 0.0;
        self.move_drag_last_y = 0.0;
        self.move_exit_deadline_ms = None;
        self.move_drag_base_x = self.move_x;
        self.move_drag_base_y = self.move_y;
        let _ = now_ms;
    }
    pub fn update_move_drag(&mut self, ox: f64, oy: f64) {
        if !self.move_mode {
            return;
        }
        let dead_zone = self.config.appearance.thresholds.drag_dead_zone;
        if !self.move_dragging && ox.abs() <= dead_zone && oy.abs() <= dead_zone {
            return;
        }
        self.move_dragging = true;
        let (x_key, _) = self.free_margin_keys();
        let kx = if x_key == "right" { -1.0 } else { 1.0 };
        let (_, y_key) = self.free_margin_keys();
        let ky = if y_key == "bottom" { -1.0 } else { 1.0 };
        if self.move_drag_from_touch {
            let dx = (ox - self.move_drag_last_x).clamp(-64.0, 64.0);
            let dy = (oy - self.move_drag_last_y).clamp(-64.0, 64.0);
            self.move_drag_last_x = ox;
            self.move_drag_last_y = oy;
            self.move_x += dx * kx;
            self.move_y += dy * ky;
            return;
        }
        let sx = ox + kx * (self.move_x - self.move_drag_base_x);
        let sy = oy + ky * (self.move_y - self.move_drag_base_y);
        self.move_x = self.move_drag_base_x + sx * kx;
        self.move_y = self.move_drag_base_y + sy * ky;
    }
    fn corner_peer(position: &str) -> Option<&'static str> {
        match position {
            "top-right" => Some("right-top"),
            "right-top" => Some("top-right"),
            "top-left" => Some("left-top"),
            "left-top" => Some("top-left"),
            "bottom-right" => Some("right-bottom"),
            "right-bottom" => Some("bottom-right"),
            "bottom-left" => Some("left-bottom"),
            "left-bottom" => Some("bottom-left"),
            _ => None,
        }
    }
    fn same_corner(left: &str, right: &str) -> bool {
        left == right || Self::corner_peer(left) == Some(right)
    }
    pub fn nearest_dock_point(&self, cx: f64, cy: f64) -> (String, (f64, f64), f64) {
        let mut best = self.geometry.position.clone();
        let mut best_centre = self.overflow_disc_centre_for(&self.geometry);
        let mut best_dist = f64::INFINITY;
        for position in POSITIONS {
            let geometry = dock_geometry(position, &self.config.layout);
            let centre = self.overflow_disc_centre_for(&geometry);
            let distance = ((centre.0 - cx).powi(2) + (centre.1 - cy).powi(2)).sqrt();
            if distance < best_dist {
                best_dist = distance;
                best = position.to_string();
                best_centre = centre;
            }
        }
        if Self::same_corner(&best, &self.geometry.position)
            && let Some(peer) = Self::corner_peer(&best)
            && self.geometry.position == best
        {
            best = peer.to_string();
            let geometry = dock_geometry(&best, &self.config.layout);
            best_centre = self.overflow_disc_centre_for(&geometry);
        }
        (best, best_centre, best_dist)
    }
    /// Drag release: snap to the nearest placement and persist the candidate.
    pub fn end_move_drag(&mut self, now_ms: f64) -> bool {
        if !self.move_mode {
            return false;
        }
        if !self.move_dragging {
            self.arm_move_timeout(now_ms);
            return false;
        }
        self.move_dragging = false;
        let current = self.overflow_disc_centre_live();
        let (position, centre, _) = self.nearest_dock_point(current.0, current.1);
        self.move_snap_pos = Some(position);
        let target = self.free_margins_for_disc_centre(centre.0, centre.1);
        let dur = self.config.timing.move_snap.max(0.0);
        if dur <= 0.0 {
            self.move_x = target.0;
            self.move_y = target.1;
        } else {
            self.fly_from = Some((self.move_x, self.move_y));
            self.fly_to = Some(target);
            self.fly_start_ms = now_ms;
            self.fly_dur_ms = dur;
        }
        self.arm_move_timeout(now_ms);
        true
    }
    pub fn move_snap_pos(&self) -> Option<&str> {
        self.move_snap_pos.as_deref()
    }
    pub(super) fn arm_move_timeout(&mut self, now_ms: f64) {
        self.move_exit_deadline_ms = Some(now_ms + self.config.timing.move_mode_timeout.max(0.0));
    }
    /// Double-click commit: exit move mode; report a rebuild when the placement
    /// changed.
    pub fn commit_move(&mut self) -> RowAction {
        if !self.move_mode {
            return RowAction::None;
        }
        self.fly_from = None;
        self.fly_to = None;
        let target = self.move_snap_pos.clone().unwrap_or_else(|| {
            Self::corner_peer(&self.geometry.position)
                .map(str::to_string)
                .unwrap_or_else(|| self.geometry.position.clone())
        });
        if target != self.geometry.position {
            self.move_snap_pos = Some(target);
            self.move_exit_deadline_ms = None;
            self.move_mode = false;
            self.move_dragging = false;
            RowAction::RebuildDock
        } else {
            self.exit_move_mode();
            RowAction::ExitMoveMode
        }
    }
    pub fn free_margins(&self) -> (f64, f64) {
        (self.move_x, self.move_y)
    }
    pub fn set_free_margins(&mut self, x: f64, y: f64) {
        self.move_x = x;
        self.move_y = y;
    }
}
