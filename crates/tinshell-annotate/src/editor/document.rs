//! Session payloads, loading, image replacement and document snapshots.

use super::*;

impl EditorWindow {
    /// True when this editor produces a persisted window-session record.
    pub(crate) fn has_session_paths(&self) -> bool {
        !self.in_memory
            && (self.image.is_some() || self.source_path.is_some() || self.working_path.is_some())
    }

    /// Hash every field that contributes to the persisted window record.
    pub(crate) fn hash_session_fields(&self, hasher: &mut impl Hasher, width: f64, height: f64) {
        self.id.hash(hasher);
        self.session_revision.hash(hasher);
        self.title().hash(hasher);
        self.title_base.hash(hasher);
        (self.mode as u8).hash(hasher);
        self.colour.hash(hasher);
        self.width_live.hash(hasher);
        self.dirty.hash(hasher);
        self.tools_scroll.to_bits().hash(hasher);
        self.in_memory.hash(hasher);
        self.source_path.hash(hasher);
        self.working_path.hash(hasher);
        self.image
            .as_ref()
            .map(|image| image.path.as_path())
            .hash(hasher);
        self.strokes.len().hash(hasher);
        self.history.len().hash(hasher);
        self.redo_stack.len().hash(hasher);
        width.to_bits().hash(hasher);
        height.to_bits().hash(hasher);
    }

    /// Adopt a compositor configure extent for live rendering and hit testing.
    pub fn configure(&mut self, width: u32, height: u32) {
        if width > 0 {
            self.configured_width = Some(f64::from(width));
        }
        if height > 0 {
            self.configured_height = Some(f64::from(height));
        }
    }

    /// Live window size: the latest compositor configure extent, falling back
    /// to the configured size raised by the content minimum before map.
    pub fn mapped_size(&self, config: &ConfigStore) -> (f64, f64) {
        let values = AnnotateConfig::from_store(config);
        (
            self.configured_width
                .unwrap_or_else(|| values.default_width.max(CARD_MIN_WIDTH)),
            self.configured_height
                .unwrap_or_else(|| values.default_height.max(CARD_MIN_HEIGHT)),
        )
    }

    /// Window descriptor for this editor.
    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        self.frame.window_spec(identity, WindowAppId::Annotate)
    }

    pub fn title(&self) -> &str {
        self.frame.title()
    }

    /// Base title before duplicate disambiguation.
    pub fn base_title(&self) -> &str {
        &self.title_base
    }

    pub fn set_title_base(&mut self, base: impl Into<String>) {
        self.title_base = base.into();
        self.touch_session();
    }

    pub fn set_display_title(&mut self, title: impl Into<String>) {
        self.frame.set_title(title);
        self.touch_session();
    }

    /// Snapshot the editor's persisted fields for the window session.
    pub fn snapshot_payload(&self, config: &ConfigStore) -> AnnotateWindowPayload {
        let (width, height) = self.mapped_size(config);
        let (image_path, source_path, working_path) = if self.in_memory {
            (None, None, None)
        } else {
            let image_path = self.image.as_ref().map(|image| image.path.clone());
            let source_path = self.source_path.clone().or_else(|| image_path.clone());
            (
                image_path,
                source_path,
                self.working_path
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned()),
            )
        };
        let undo_steps = self.history.iter().map(history_entry_to_payload).collect();
        let redo_steps = self
            .redo_stack
            .iter()
            .map(history_entry_to_payload)
            .collect();
        let redo_stack = self
            .redo_stack
            .iter()
            .filter_map(|entry| match entry {
                HistoryEntry::Stroke(stroke) => Some(stroke.clone()),
                HistoryEntry::Image { .. } => None,
            })
            .collect();
        AnnotateWindowPayload {
            source_path: source_path.map(|path| path.to_string_lossy().into_owned()),
            image_path: image_path.map(|path| path.to_string_lossy().into_owned()),
            working_path,
            strokes: self.strokes.clone(),
            redo_stack,
            undo_steps,
            redo_steps,
            mode: self.mode.as_str().to_string(),
            colour: self.colour.clone(),
            line_width: f64::from(self.width_live),
            dirty: self.dirty,
            tools_scroll: self.tools_scroll,
            width: Some(width),
            height: Some(height),
            title_base: Some(self.title_base.clone()),
        }
    }

    /// Apply a persisted payload after the source image has loaded.
    pub fn restore_snapshot(&mut self, payload: &AnnotateWindowPayload, width: f64) {
        self.mode = ToolMode::parse(&payload.mode).unwrap_or(ToolMode::Freehand);
        if !payload.colour.is_empty() {
            self.colour = payload.colour.clone();
        }
        let line_width = payload.line_width.round().clamp(1.0, 24.0) as i32;
        self.width_live = line_width;
        self.width_saved = line_width;
        self.strokes = payload.strokes.clone();
        let (history, redo_stack) = history_from_payload(payload).unwrap_or_else(|| {
            (
                payload
                    .strokes
                    .iter()
                    .cloned()
                    .map(HistoryEntry::Stroke)
                    .collect(),
                payload
                    .redo_stack
                    .iter()
                    .cloned()
                    .map(HistoryEntry::Stroke)
                    .collect(),
            )
        });
        self.history = history;
        self.redo_stack = redo_stack;
        self.working_path = payload.working_path.as_ref().map(PathBuf::from);
        let (_, max_scroll) = crate::layout::clamp_tools_scroll(0.0, width);
        self.tools_scroll = if payload.tools_scroll.is_finite() {
            payload.tools_scroll.clamp(0.0, max_scroll)
        } else {
            0.0
        };
        if let Some(base) = &payload.title_base {
            self.title_base = base.clone();
        }
        self.dirty = payload.dirty || (!self.strokes.is_empty() && self.working_path.is_none());
        self.reset_animation();
        self.touch_session();
        self.sync_status();
    }

    pub fn is_presented(&self) -> bool {
        self.frame.is_presented()
    }

    pub fn is_torn_down(&self) -> bool {
        self.torn_down
    }

    pub fn present(&mut self) {
        self.frame.present();
    }

    pub fn close_frame(&mut self) {
        self.frame.close();
        self.frame.destroy();
    }

    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Load a new source image, or clear the editor with `None`.
    pub fn load(&mut self, path: Option<&Path>) {
        self.touch_session();
        self.reset_animation();
        self.error = None;
        self.in_memory = false;
        self.loading = false;
        self.loading_frame = 0;
        self.working_path = None;
        let Some(path) = path else {
            self.image = None;
            self.source_path = None;
            self.title_base = "annotate".to_string();
            self.reset_history();
            self.dirty = false;
            self.frame.set_title("annotate");
            self.sync_status();
            return;
        };
        if !path.exists() {
            self.error = Some(format!("file not found: {}", path.display()));
            self.image = None;
            self.source_path = None;
            self.reset_history();
            self.dirty = false;
            self.sync_status();
            return;
        }
        match decode_document_file(path) {
            Ok((surface, animation)) => self.adopt_image(path, surface, animation),
            Err(error) => {
                self.error = Some(format!("cannot load image: {error}"));
                self.image = None;
                self.source_path = None;
                self.reset_history();
                self.dirty = false;
            }
        }
        self.sync_status();
    }

    pub(super) fn adopt_image(
        &mut self,
        path: &Path,
        surface: ImageSurface,
        animation: Option<Animation>,
    ) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        self.image = Some(LoadedImage {
            path: path.to_path_buf(),
            surface,
            animation,
        });
        self.source_path = Some(path.to_path_buf());
        self.title_base = name.clone();
        self.frame.set_title(name);
        self.in_memory = false;
        self.loading = false;
        self.loading_frame = 0;
        self.reset_history();
        self.dirty = false;
        self.reset_animation();
        self.touch_session();
        self.sync_status();
    }

    /// Begin lazy loading for `path`; the window maps with the shared loading
    /// placeholder until the worker result is applied.
    pub fn begin_loading(&mut self, path: &Path) {
        self.touch_session();
        self.reset_animation();
        self.clear_tooltip();
        self.hovered = None;
        self.pressed = None;
        self.focused = None;
        self.drag = None;
        self.dragged_this_press = false;
        self.text_popover = None;
        self.discard_colour_popover();
        self.width_popover_open = false;
        self.flick.cancel();
        self.error = None;
        self.in_memory = false;
        self.working_path = None;
        self.source_path = Some(path.to_path_buf());
        self.image = None;
        self.loading = true;
        self.loading_frame = 0;
        self.reset_history();
        self.dirty = false;
        self.sync_status();
    }

    /// Apply a finished background load or surface its failure cleanly.
    pub fn finish_loading(
        &mut self,
        path: &Path,
        result: Result<(ImageSurface, Option<Animation>), String>,
    ) {
        match result {
            Ok((surface, animation)) => self.adopt_image(path, surface, animation),
            Err(error) => {
                self.touch_session();
                self.loading = false;
                self.loading_frame = 0;
                self.error = Some(format!("cannot load image: {error}"));
                self.image = None;
                self.source_path = None;
                self.reset_history();
                self.dirty = false;
                self.reset_animation();
                self.sync_status();
            }
        }
    }

    /// Enter the loading placeholder while keeping the current document and
    /// history intact for rollback on failure (paste and drop loads).
    pub fn begin_transient_loading(&mut self) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.loading_frame = 0;
        self.error = None;
        self.clear_tooltip();
        self.hovered = None;
        self.pressed = None;
        self.focused = None;
        self.drag = None;
        self.dragged_this_press = false;
        self.text_popover = None;
        self.discard_colour_popover();
        self.width_popover_open = false;
        self.flick.cancel();
        self.sync_status();
    }

    /// Leave a transient loading placeholder without replacing the document.
    pub fn finish_transient_loading(&mut self) {
        self.loading = false;
        self.loading_frame = 0;
        self.sync_status();
    }

    /// True while a deferred content load blocks window interaction.
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// The file-backed image path a drag-out offers, or `None` for an
    /// in-memory, empty or still-loading document.
    pub fn drag_source_path(&self) -> Option<PathBuf> {
        if self.in_memory || self.loading {
            return None;
        }
        if let Some(path) = &self.working_path {
            return Some(path.clone());
        }
        if let Some(path) = &self.source_path {
            return Some(path.clone());
        }
        self.image.as_ref().map(|image| image.path.clone())
    }

    /// 42x42 drag icon showing the current document image.
    pub fn drag_icon(&self) -> Result<ImageSurface, String> {
        const ICON_SIZE: i32 = 42;
        if self.loading {
            return Err("image is loading".to_string());
        }
        let image = self.image.as_ref().ok_or_else(|| "no image".to_string())?;
        let surface = ImageSurface::create(cairo::Format::ARgb32, ICON_SIZE, ICON_SIZE)
            .map_err(|error| error.to_string())?;
        {
            let cr = Context::new(&surface).map_err(|error| error.to_string())?;
            let scale =
                (f64::from(ICON_SIZE) / image.width()).min(f64::from(ICON_SIZE) / image.height());
            let scaled_w = image.width() * scale;
            let scaled_h = image.height() * scale;
            let offset_x = (f64::from(ICON_SIZE) - scaled_w) / 2.0;
            let offset_y = (f64::from(ICON_SIZE) - scaled_h) / 2.0;
            cr.translate(offset_x, offset_y);
            cr.scale(scale, scale);
            let _ = cr.set_source_surface(&image.surface, 0.0, 0.0);
            let _ = cr.paint();
        }
        surface.flush();
        Ok(surface)
    }

    /// Replace the document with the first decodable image among `paths` as
    /// one undoable history step. Non-image or missing paths change nothing.
    pub fn replace_image_from_paths(&mut self, paths: &[String]) -> Result<(), String> {
        if self.loading {
            return Err("image is loading".to_string());
        }
        if paths.is_empty() {
            return Err("not an image".to_string());
        }
        let mut last_error = String::from("not an image");
        for raw in paths {
            let path = Path::new(raw);
            match self.replace_image_from_path(path) {
                Ok(()) => return Ok(()),
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }

    pub(super) fn replace_image_from_path(&mut self, path: &Path) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("file not found: {}", path.display()));
        }
        let (surface, animation) =
            decode_document_file(path).map_err(|error| format!("not an image: {error}"))?;
        self.finish_replace_image_from_path(path, surface, animation);
        Ok(())
    }

    /// Apply a completed dropped-image decode as one undoable replacement.
    pub fn finish_replace_image_from_path(
        &mut self,
        path: &Path,
        surface: ImageSurface,
        animation: Option<Animation>,
    ) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let before = self.document_snapshot();
        let after = DocumentSnapshot {
            image: Some(LoadedImage {
                path: path.to_path_buf(),
                surface,
                animation,
            }),
            strokes: Vec::new(),
            working_path: None,
            source_path: Some(path.to_path_buf()),
            in_memory: false,
            dirty: false,
            title_base: name,
        };
        self.redo_stack.clear();
        self.restore_document_snapshot(&after);
        self.history.push(HistoryEntry::Image {
            before: Box::new(before),
            after: Box::new(after),
        });
        self.touch_session();
    }

    /// Replace the document with an in-memory pasted image surface.
    pub fn load_pasted_image(&mut self, surface: ImageSurface, name: &str) {
        self.load_pasted_animation(surface, None, name);
    }

    /// Replace the document with an in-memory pasted image and its GIF
    /// animation, when present.
    pub fn load_pasted_animation(
        &mut self,
        surface: ImageSurface,
        animation: Option<Animation>,
        name: &str,
    ) {
        self.error = None;
        self.working_path = None;
        self.source_path = None;
        self.loading = false;
        self.loading_frame = 0;
        self.image = Some(LoadedImage {
            path: PathBuf::from(name),
            surface,
            animation,
        });
        self.title_base = name.to_string();
        self.frame.set_title(name);
        self.in_memory = true;
        self.reset_history();
        self.dirty = false;
        self.reset_animation();
        self.touch_session();
        self.sync_status();
    }

    pub(super) fn reset_history(&mut self) {
        self.strokes.clear();
        self.history.clear();
        self.redo_stack.clear();
        self.touch_session();
    }

    pub(super) fn mark_drawn(&mut self) {
        self.redo_stack.clear();
        self.dirty = true;
        self.touch_session();
        self.sync_status();
    }

    pub(super) fn document_snapshot(&self) -> DocumentSnapshot {
        DocumentSnapshot {
            image: self.image.clone(),
            strokes: self.strokes.clone(),
            working_path: self.working_path.clone(),
            source_path: self.source_path.clone(),
            in_memory: self.in_memory,
            dirty: self.dirty,
            title_base: self.title_base.clone(),
        }
    }

    pub(super) fn restore_document_snapshot(&mut self, snapshot: &DocumentSnapshot) {
        self.reset_animation();
        self.image = snapshot.image.clone();
        self.strokes = snapshot.strokes.clone();
        self.working_path = snapshot.working_path.clone();
        self.source_path = snapshot.source_path.clone();
        self.in_memory = snapshot.in_memory;
        self.dirty = snapshot.dirty;
        self.title_base = snapshot.title_base.clone();
        self.frame.set_title(snapshot.title_base.clone());
        self.error = None;
        self.loading = false;
        self.loading_frame = 0;
        self.touch_session();
        self.sync_status();
    }
}
