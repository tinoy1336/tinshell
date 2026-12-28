//! Key handling, saving, copy and teardown.

use super::*;

fn tool_mode_for_key(key: Key) -> Option<ToolMode> {
    match key {
        Key::Character('p') => Some(ToolMode::Freehand),
        Key::Character('h') => Some(ToolMode::Highlight),
        Key::Character('a') => Some(ToolMode::Arrow),
        Key::Character('r') => Some(ToolMode::Rect),
        Key::Character('e') => Some(ToolMode::Ellipse),
        Key::Character('t') => Some(ToolMode::Text),
        _ => None,
    }
}

impl EditorWindow {
    /// Handle one key press. Returns a save or copy action for the app.
    pub fn key_down(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        config: &mut ConfigStore,
    ) -> KeyCommand {
        if self.loading {
            return KeyCommand::None;
        }
        self.clear_tooltip();
        if self.text_popover.is_some() {
            self.handle_text_popover_key(key, modifiers, config);
            return KeyCommand::None;
        }
        if key == Key::Escape {
            if self.colour_popover_open || self.width_popover_open {
                self.close_popovers(config);
            } else if self.text_popover.is_some() {
                self.cancel_text();
            } else {
                self.mode = ToolMode::Cursor;
            }
            return KeyCommand::None;
        }
        let lower = match key {
            Key::Character(ch) => Some(ch.to_ascii_lowercase()),
            _ => None,
        };
        if modifiers.ctrl && lower.is_some() {
            let letter = lower.unwrap_or('\0');
            match (letter, modifiers.shift) {
                ('z', true) => self.redo(),
                ('z', false) => self.undo(),
                ('s', true) => return KeyCommand::SaveAs,
                ('s', false) => return KeyCommand::Save,
                ('c', false) => return KeyCommand::Copy,
                ('v', false) => return KeyCommand::Paste,
                _ => {}
            }
            return KeyCommand::None;
        }
        if self.text_popover.is_some() {
            return KeyCommand::None;
        }
        if modifiers.ctrl || modifiers.alt || modifiers.shift || modifiers.super_key {
            return KeyCommand::None;
        }
        if let Some(mode) = tool_mode_for_key(key) {
            self.set_mode(mode);
        }
        KeyCommand::None
    }

    fn handle_text_popover_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        config: &mut ConfigStore,
    ) {
        match key {
            Key::Enter => self.commit_text(config),
            Key::Escape => self.cancel_text(),
            _ => {
                if let Some(popover) = &mut self.text_popover {
                    let mut clipboard = tinshell_ui::SystemTextClipboard;
                    popover
                        .input
                        .handle_key_with_clipboard(&key, &modifiers, &mut clipboard);
                }
            }
        }
    }

    /// Save the newest image and strokes to the working path or derived path.
    pub fn save(&mut self, config: &ConfigStore, effects: &dyn SideEffects) -> SaveResult {
        if self.loading {
            return SaveResult::error("image is loading");
        }
        let Some(image) = &self.image else {
            return SaveResult::error("no image loaded");
        };
        let suffix = AnnotateConfig::from_store(config).suffix;
        let path = self
            .working_path
            .clone()
            .unwrap_or_else(|| export_path_for(&image.path, &suffix, image.animation.is_some()));
        self.write_composite(&path, config, effects)
    }

    /// Save the composite to an explicit destination and adopt it.
    pub fn save_as(
        &mut self,
        path: PathBuf,
        config: &ConfigStore,
        effects: &dyn SideEffects,
    ) -> SaveResult {
        if self.loading {
            return SaveResult::error("image is loading");
        }
        let result = self.write_composite(&path, config, effects);
        if result.ok {
            let title = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.title_base = title.clone();
            self.frame.set_title(title);
        }
        result
    }

    pub(super) fn write_composite(
        &mut self,
        path: &Path,
        config: &ConfigStore,
        effects: &dyn SideEffects,
    ) -> SaveResult {
        let Some(image) = &self.image else {
            return SaveResult::error("no image loaded");
        };
        let is_gif = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"));
        if is_gif {
            let bytes = match encode_gif(&image.surface, image.animation.as_ref(), &self.strokes) {
                Ok(bytes) => bytes,
                Err(error) => return SaveResult::error(error),
            };
            if let Err(error) = std::fs::write(path, bytes) {
                return SaveResult::error(format!("io failed: {error}"));
            }
        } else {
            let composite = match render_composite(&image.surface, &self.strokes) {
                Ok(surface) => surface,
                Err(error) => return SaveResult::error(error.to_string()),
            };
            if let Err(error) = write_png(&composite, path) {
                return SaveResult::error(error.to_string());
            }
        }
        self.working_path = Some(path.to_path_buf());
        self.dirty = false;
        self.sync_status();
        effects.notify_saved(path);
        if AnnotateConfig::from_store(config).copy_to_clipboard {
            effects.copy_text(&path.to_string_lossy());
        }
        SaveResult::ok(Some(path.to_path_buf()))
    }

    /// Put the annotated image on the clipboard through a scratch file in
    /// its natural format: animated GIF when the document carries frames,
    /// otherwise PNG.
    pub fn copy_image(&mut self, paths: &Paths, effects: &dyn SideEffects) -> SaveResult {
        if self.loading {
            return SaveResult::error("image is loading");
        }
        let Some(image) = &self.image else {
            return SaveResult::error("no image loaded");
        };
        if image.animation.is_some() {
            let bytes = match encode_gif(&image.surface, image.animation.as_ref(), &self.strokes) {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.set_flash("copy failed");
                    return SaveResult::error(error);
                }
            };
            let scratch = paths.runtime_home.join("annotate-copy.gif");
            if let Err(error) = std::fs::write(&scratch, bytes) {
                self.set_flash("copy failed");
                return SaveResult::error(format!("io failed: {error}"));
            }
            effects.copy_image_file_mime(&scratch, "image/gif");
            self.set_flash("copied");
            return SaveResult::ok(None);
        }
        let composite = match render_composite(&image.surface, &self.strokes) {
            Ok(surface) => surface,
            Err(error) => {
                self.set_flash("copy failed");
                return SaveResult::error(error.to_string());
            }
        };
        let scratch = paths.runtime_home.join("annotate-copy.png");
        if let Err(error) = write_png(&composite, &scratch) {
            self.set_flash("copy failed");
            return SaveResult::error(error.to_string());
        }
        effects.copy_image_file_mime(&scratch, "image/png");
        self.set_flash("copied");
        SaveResult::ok(None)
    }

    /// Tear down this window before destroying it. Idempotent.
    pub fn teardown(&mut self, config: &mut ConfigStore) {
        if self.torn_down {
            return;
        }
        self.torn_down = true;
        let _ = self.commit_width(config);
        self.discard_colour_popover();
        self.colour_popover_frost = None;
        self.width_popover_open = false;
        self.text_popover = None;
        self.image = None;
        self.source_path = None;
        self.clear_tooltip();
        self.reset_animation();
        self.canvas_overlay = None;
        self.header_cache = None;
        self.status_cache = None;
        self.loading = false;
        self.loading_frame = 0;
        self.reset_history();
        self.frame.destroy();
    }

    /// Fit scale for the current image and canvas size.
    pub fn fit_scale_for(&self, width: f64, height: f64) -> f64 {
        self.fit_scale_in(self.layout(width, height).body)
    }

    pub(crate) fn fit_scale_in(&self, body: tinshell_draw::Rect) -> f64 {
        let Some(image) = &self.image else {
            return 1.0;
        };
        let transform = fit_transform(image.width(), image.height(), body);
        if transform.scale > 0.0 {
            transform.scale
        } else {
            1.0
        }
    }
}
