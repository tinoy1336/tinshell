use super::*;
use crate::config::{APPLET_MEDIA, APPLET_SCREENGRAB};

impl DockApp {
    /// Run one capture request, persist the geometry choice, and return its
    /// outcome. A cancelled selection writes nothing and starts no recorder.
    pub fn run_capture(
        &mut self,
        mode: &str,
        video: bool,
        now: f64,
        copy_to_clipboard: bool,
    ) -> CaptureOutcome {
        let choice = mode.to_string();
        if choice == "cancel" {
            self.close_menu(self.host_now_ms);
            return CaptureOutcome::Cancelled;
        }
        if self.typed_config.screengrab.capture_mode != choice {
            let _ = self
                .config
                .set("screengrab.captureMode", Value::String(choice.clone()));
            self.sync_config();
        }
        let mut geo = match self.backend.call(
            APPLET_SCREENGRAB,
            "resolveGeometry",
            &[Value::String(choice.clone())],
        ) {
            AppletEnvelope::Ok(Value::String(geo)) => Some(geo),
            _ => None,
        };
        let mut window_fallback = false;
        if choice == "window" && geo.is_none() {
            geo = match self.backend.call(
                APPLET_SCREENGRAB,
                "resolveGeometry",
                &[Value::String("fullscreen".into())],
            ) {
                AppletEnvelope::Ok(Value::String(geo)) => Some(geo),
                _ => None,
            };
            window_fallback = true;
        }
        if choice == "select" && geo.is_none() {
            self.close_menu(self.host_now_ms);
            return CaptureOutcome::Cancelled;
        }
        let sg = self.typed_config.screengrab.clone();
        let dir = if let Some(rest) = sg.dir.strip_prefix("~/") {
            self.env.paths.home.join(rest).to_string_lossy().to_string()
        } else {
            sg.dir.clone()
        };
        let _ = std::fs::create_dir_all(&dir);
        let ext = if video {
            if sg.codec == "vp9" { "webm" } else { "mp4" }
        } else if sg.format.eq_ignore_ascii_case("jpg") {
            "jpg"
        } else {
            "png"
        };
        let file = match self.backend.call(
            "screengrab-naming",
            "renderCapturePath",
            &[
                Value::String(dir.clone()),
                Value::String(sg.name_template.clone()),
                Value::String(ext.to_string()),
            ],
        ) {
            AppletEnvelope::Ok(Value::String(file)) => file,
            _ => {
                let stamp = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                format!("{dir}/capture-{stamp}.{ext}")
            }
        };
        if window_fallback {
            self.spawn_capture_notice(
                "Screen capture",
                "No focused window — captured the monitor",
                &[],
            );
        }
        self.close_menu(self.host_now_ms);
        self.capture_active = true;
        self.sync_capture_visibility(now);
        let due_ms = self
            .host_now_ms
            .saturating_add(CAPTURE_HIDE_SETTLE_MS.ceil().max(0.0) as u64);
        self.pending_capture = Some(PendingCapture {
            video,
            geo,
            file: file.clone(),
            copy: copy_to_clipboard,
            due_ms,
            started_ms: now,
        });
        CaptureOutcome::Pending { file, video }
    }
    pub(crate) fn sync_capture_visibility(&mut self, now_ms: f64) {
        if self.pending_overflow_transition.is_some() || self.row.is_overflow_transitioning() {
            self.interrupt_overflow_transition(now_ms);
        }
        let visible = self.typed_config.screengrab.show_dock || !self.capture_active;
        self.row.set_dock_visible(visible, now_ms);
        self.router.set_ghosted(!visible, now_ms);
        self.scene_dirty = true;
        self.refresh_live_samples();
    }
    pub(super) fn spawn_capture_notice(&self, summary: &str, body: &str, actions: &[(&str, &str)]) {
        if !self.typed_config.screengrab.notify {
            return;
        }
        let program = self.notify_command.clone();
        let route = self.route_command.clone();
        let runner = self.external.clone();
        let summary = summary.to_string();
        let body = body.to_string();
        let actions: Vec<(String, String)> = actions
            .iter()
            .map(|(id, label)| ((*id).to_string(), (*label).to_string()))
            .collect();
        std::thread::spawn(move || {
            let mut args = vec!["-a".to_string(), "ScreenGrab".to_string()];
            for (id, label) in &actions {
                args.push(format!("--action={id}={label}"));
            }
            args.push(summary);
            args.push(body.clone());
            let output = runner.run(&program, &args);
            if actions.is_empty() {
                return;
            }
            let action = output
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
                .unwrap_or_default();
            let route_args: Option<Vec<String>> = match action.as_str() {
                "annotate" => Some(vec![
                    "annotate".to_string(),
                    "open".to_string(),
                    body.clone(),
                ]),
                "preview" => Some(vec![
                    APPLET_MEDIA.to_string(),
                    "new".to_string(),
                    body.clone(),
                ]),
                _ => None,
            };
            if let Some(args) = route_args {
                let _ = runner.run(&route, &args);
            }
        });
    }
    pub(crate) fn tick_pending_capture(&mut self, now_ms: u64) -> bool {
        let Some(pending) = self.pending_capture.clone() else {
            return false;
        };
        if now_ms < pending.due_ms {
            return false;
        }
        self.pending_capture = None;
        let now = pending.started_ms;
        let geo_value = pending
            .geo
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null);
        if pending.video {
            let result = self.backend.call(
                APPLET_SCREENGRAB,
                "startRecording",
                &[geo_value, Value::String(pending.file.clone())],
            );
            if start_recording_succeeded(&result) {
                self.models.screengrab.recording = true;
                self.models.screengrab.start_ms = Some(now);
                self.models.screengrab.hidden = false;
                self.models.screengrab.attention = true;
                self.spawn_capture_notice("Recording started", &pending.file, &[]);
            } else {
                self.capture_active = false;
                self.sync_capture_visibility(now);
                self.spawn_capture_notice("Recording failed", &pending.file, &[]);
            }
        } else {
            let ok = matches!(
                self.backend.call(
                    APPLET_SCREENGRAB,
                    "takeStill",
                    &[geo_value, Value::String(pending.file.clone())],
                ),
                AppletEnvelope::Ok(Value::Bool(true))
            );
            self.capture_active = false;
            self.sync_capture_visibility(now);
            if ok {
                if pending.copy {
                    self.copy_capture_to_clipboard(&pending.file);
                }
                self.spawn_capture_notice(
                    "Screenshot saved",
                    &pending.file,
                    &[("annotate", "Annotate"), ("preview", "Preview")],
                );
            } else {
                self.spawn_capture_notice("Screenshot failed", "grim exited non-zero", &[]);
            }
        }
        self.scene_dirty = true;
        self.sync_model_visibility();
        self.refresh_live_samples();
        true
    }
    pub(super) fn copy_capture_to_clipboard(&self, file: &str) {
        let program = self.wl_copy_command.clone();
        let path = PathBuf::from(file);
        let runner = self.external.clone();
        std::thread::spawn(move || {
            let _ = runner.copy_image(&program, &path);
        });
    }
}
