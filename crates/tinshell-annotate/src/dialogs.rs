//! Toolkit-style save-as chooser and colour chooser dialogs for annotate.
//!
//! v1 opens `Gtk.FileDialog` (`apps/annotate/window.tsx:1101-1115`) and
//! `Gtk.ColorDialog` (`window.tsx:489-506`), whose toolkit fallbacks are the
//! header-bar file chooser and colour chooser layouts reproduced here.

use std::fs;
use std::path::{Path, PathBuf};

use cairo::{ImageSurface, LinearGradient};
use tinshell_app::{AxisSource, PointerKind};
use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::card::{CardFrame, CardFrameSpec};
use tinshell_ui::scroll::{FlickScroll, ScrollSource};
use tinshell_ui::{
    HeadlessSurface, Key, Modifiers, RenderTarget, TextAlign, TextInput, UiError, UiStyle,
    draw_text,
};
use tinshell_window::{WindowAppId, WindowIdentity, WindowSpec};

use crate::canvas::paint_swatch;
use crate::config::AnnotateConfig;
use crate::editor::EditorWindow;
use crate::export::export_path_for;
use crate::style::AnnotateStyle;

const SAVE_AS_WIDTH: f64 = 600.0;
const SAVE_AS_HEIGHT: f64 = 420.0;
const COLOUR_WIDTH: f64 = 620.0;
const COLOUR_HEIGHT: f64 = 420.0;
const HEADER_HEIGHT: f64 = 46.0;
const SIDEBAR_WIDTH: f64 = 180.0;
const ROW_HEIGHT: f64 = 26.0;
const PLACE_HEIGHT: f64 = 32.0;
const DOUBLE_CLICK_MS: u64 = 400;
const PRIMARY_BUTTON: u32 = 0x110;
const PANEL_BG: (f64, f64, f64) = (36.0 / 255.0, 36.0 / 255.0, 36.0 / 255.0);
const HEADER_BG: (f64, f64, f64) = (45.0 / 255.0, 45.0 / 255.0, 45.0 / 255.0);
const SIDEBAR_BG: (f64, f64, f64) = (43.0 / 255.0, 43.0 / 255.0, 43.0 / 255.0);
const FIELD_BG: (f64, f64, f64) = (30.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0);
const TEXT: (f64, f64, f64) = (1.0, 1.0, 1.0);
const MUTED: (f64, f64, f64) = (0.62, 0.62, 0.62);
const ACCENT: (f64, f64, f64) = (53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0);
const HAIRLINE: f64 = 0.12;

/// Result of one save-as dialog interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveAsAction {
    None,
    Cancel,
    Save(PathBuf),
}

/// Result of one colour dialog interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColourAction {
    None,
    Cancel,
    Pick(String),
}

#[derive(Debug, Clone)]
struct SaveEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveHit {
    None,
    Up,
    Cancel,
    Save,
    Name,
    List,
    Row(usize),
    Place(usize),
    Breadcrumb(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColourHit {
    None,
    Cancel,
    Select,
    Input,
    Plane,
    Hue,
    Palette(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColourDrag {
    None,
    Plane,
    Hue,
}

struct SaveLayout {
    header: Rect,
    title: Rect,
    up: Rect,
    breadcrumb: Rect,
    sidebar: Rect,
    column_header: Rect,
    list: Rect,
    name_label: Rect,
    name: Rect,
    error: Rect,
    cancel: Rect,
    save: Rect,
}

struct ContentLayout {
    plane: Rect,
    hue: Rect,
    preview: Rect,
    palette: Rect,
    hex_label: Rect,
    hex: Rect,
    error: Rect,
    cancel: Rect,
    select: Rect,
}

fn panel_paint() -> Paint {
    Paint::new(PANEL_BG.0, PANEL_BG.1, PANEL_BG.2, 1.0)
}

fn header_paint() -> Paint {
    Paint::new(HEADER_BG.0, HEADER_BG.1, HEADER_BG.2, 1.0)
}

fn sidebar_paint() -> Paint {
    Paint::new(SIDEBAR_BG.0, SIDEBAR_BG.1, SIDEBAR_BG.2, 1.0)
}

fn text_paint() -> Paint {
    Paint::new(TEXT.0, TEXT.1, TEXT.2, 1.0)
}

fn muted_paint() -> Paint {
    Paint::new(MUTED.0, MUTED.1, MUTED.2, 1.0)
}

fn accent_paint() -> Paint {
    Paint::new(ACCENT.0, ACCENT.1, ACCENT.2, 1.0)
}

fn hairline_paint() -> Paint {
    Paint::new(1.0, 1.0, 1.0, HAIRLINE)
}

fn save_layout(width: f64, height: f64) -> SaveLayout {
    let header = Rect::new(0.0, 0.0, width, HEADER_HEIGHT);
    let title = Rect::new(100.0, 8.0, (width - 200.0).max(40.0), 30.0);
    let cancel = Rect::new(12.0, 9.0, 76.0, 28.0);
    let save = Rect::new(width - 12.0 - 76.0, 9.0, 76.0, 28.0);
    let sidebar = Rect::new(0.0, HEADER_HEIGHT, SIDEBAR_WIDTH, height - HEADER_HEIGHT);
    let main_x = SIDEBAR_WIDTH + 12.0;
    let main_w = (width - SIDEBAR_WIDTH - 24.0).max(100.0);
    let name_h = 32.0;
    let name_y = height - 12.0 - name_h;
    let error = Rect::new(main_x, name_y - 20.0, main_w, 16.0);
    let name_label = Rect::new(main_x, name_y, 50.0, name_h);
    let name = Rect::new(main_x + 54.0, name_y, (main_w - 54.0).max(40.0), name_h);
    let up = Rect::new(main_x, 54.0, 28.0, 26.0);
    let breadcrumb = Rect::new(up.right() + 4.0, 54.0, (main_w - 32.0).max(40.0), 26.0);
    let column_header = Rect::new(main_x, 88.0, main_w, 24.0);
    let list_y = column_header.bottom() + 2.0;
    let list = Rect::new(main_x, list_y, main_w, (name_y - 24.0 - list_y).max(40.0));
    SaveLayout {
        header,
        title,
        up,
        breadcrumb,
        sidebar,
        column_header,
        list,
        name_label,
        name,
        error,
        cancel,
        save,
    }
}

/// Hue slider rectangle for interaction tests.
pub fn colour_hue_rect_for_test(width: f64, height: f64) -> Rect {
    colour_layout(width, height).hue
}

fn colour_layout(width: f64, _height: f64) -> ContentLayout {
    let cancel = Rect::new(12.0, 9.0, 76.0, 28.0);
    let select = Rect::new(width - 12.0 - 76.0, 9.0, 76.0, 28.0);
    let plane = Rect::new(24.0, 70.0, 260.0, 180.0);
    let hue = Rect::new(296.0, 70.0, 18.0, 180.0);
    let preview = Rect::new(330.0, 70.0, 48.0, 48.0);
    let palette = Rect::new(330.0, 152.0, (width - 354.0).max(120.0), 190.0);
    let hex_label = Rect::new(24.0, 274.0, 54.0, 32.0);
    let hex = Rect::new(82.0, 274.0, 200.0, 32.0);
    let error = Rect::new(24.0, 312.0, (width - 48.0).max(120.0), 18.0);
    ContentLayout {
        plane,
        hue,
        preview,
        palette,
        hex_label,
        hex,
        error,
        cancel,
        select,
    }
}

fn contains(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

fn input_inner_rect(rect: Rect) -> Rect {
    Rect::new(
        rect.x + 8.0,
        rect.y,
        (rect.width - 16.0).max(0.0),
        rect.height,
    )
}

fn input_text_style() -> TextStyle {
    let mut style = TextStyle::new(13.0, text_paint());
    style.family = UiStyle::builtin().font_family;
    style.weight = TextStyleWeight::Normal;
    style
}

fn measure_input<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let out = draw(&canvas);
    drop(cr);
    drop(surface);
    out
}

fn input_index_at_x(input: &TextInput, rect: Rect, x: f64) -> usize {
    let style = input_text_style();
    let inner = input_inner_rect(rect);
    measure_input(|canvas| input.index_at_x(canvas, inner, &style, x))
}

fn input_press_at_x(input: &mut TextInput, rect: Rect, x: f64) -> usize {
    let style = input_text_style();
    let inner = input_inner_rect(rect);
    measure_input(|canvas| input.pointer_press_x(canvas, inner, &style, x))
}

fn input_drag_to_x(input: &mut TextInput, rect: Rect, x: f64) -> usize {
    let style = input_text_style();
    let inner = input_inner_rect(rect);
    measure_input(|canvas| input.pointer_drag_x(canvas, inner, &style, x))
}

fn input_caret_x(input: &TextInput, rect: Rect, index: usize) -> f64 {
    let style = input_text_style();
    let inner = input_inner_rect(rect);
    measure_input(|canvas| input.char_x(canvas, inner, &style, index))
}

fn read_entries(directory: &Path) -> Vec<SaveEntry> {
    let Ok(read) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut entries: Vec<SaveEntry> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let path = entry.path();
            let meta = entry.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
            let size = meta
                .as_ref()
                .filter(|meta| meta.is_file())
                .map(|meta| meta.len())
                .unwrap_or(0);
            Some(SaveEntry {
                name,
                path,
                is_dir,
                size,
            })
        })
        .collect();
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    entries
}

fn expand_tilde(input: &str, home: &Path) -> PathBuf {
    if input == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(input)
}

fn places(home: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("Home", home.to_path_buf()),
        ("Desktop", home.join("Desktop")),
        ("Documents", home.join("Documents")),
        ("Downloads", home.join("Downloads")),
        ("Music", home.join("Music")),
        ("Pictures", home.join("Pictures")),
        ("Videos", home.join("Videos")),
    ]
}

fn breadcrumb_segments(directory: &Path) -> Vec<(String, PathBuf)> {
    let mut segments = Vec::new();
    let mut current = PathBuf::new();
    for component in directory.components() {
        current.push(component.as_os_str());
        let label = match component {
            std::path::Component::RootDir => "/".to_string(),
            other => other.as_os_str().to_string_lossy().into_owned(),
        };
        segments.push((label, current.clone()));
    }
    if segments.len() > 3 {
        let tail = segments.split_off(segments.len() - 3);
        segments = vec![("…".to_string(), directory.to_path_buf())];
        segments.extend(tail);
    }
    segments
}

fn short_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "kB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Modal save-as chooser for one editor window.
pub struct SaveAsDialog {
    pub editor_id: u64,
    frame: CardFrame,
    pub home: PathBuf,
    pub directory: PathBuf,
    pub name: TextInput,
    entries: Vec<SaveEntry>,
    pub selected: Option<usize>,
    pub list_focus: bool,
    pub scroll: usize,
    flick: FlickScroll,
    flick_px: f64,
    pub error: Option<String>,
    width: f64,
    height: f64,
    pressed: SaveHit,
    name_dragging: bool,
    last_click: Option<(u64, usize)>,
}

impl SaveAsDialog {
    pub fn new(
        editor: &EditorWindow,
        config: &ConfigStore,
        home: PathBuf,
        now_ms: u64,
    ) -> Option<Self> {
        let image = editor.image.as_ref()?;
        let suffix = AnnotateConfig::from_store(config).suffix;
        let initial_target = editor
            .working_path
            .clone()
            .unwrap_or_else(|| export_path_for(&image.path, &suffix, image.animation.is_some()));
        let initial_name = initial_target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "annotated.png".to_string());
        let directory = image
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.clone());
        let entries = read_entries(&directory);
        let frame = CardFrame::new(
            CardFrameSpec::new(
                "annotate-save",
                "save annotation as",
                SAVE_AS_WIDTH,
                SAVE_AS_HEIGHT,
            )
            .min_size(420.0, 300.0),
        );
        let mut dialog = Self {
            editor_id: editor.id,
            frame,
            home,
            directory,
            name: TextInput::with_text(initial_name),
            entries,
            selected: None,
            list_focus: false,
            scroll: 0,
            flick: FlickScroll::new(),
            flick_px: 0.0,
            error: None,
            width: SAVE_AS_WIDTH,
            height: SAVE_AS_HEIGHT,
            pressed: SaveHit::None,
            name_dragging: false,
            last_click: None,
        };
        dialog.frame.present();
        let _ = now_ms;
        Some(dialog)
    }

    pub fn window_key(&self) -> String {
        format!("annotate-save-{}", self.editor_id)
    }

    pub fn title(&self) -> &str {
        self.frame.title()
    }

    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        self.frame.window_spec(identity, WindowAppId::Annotate)
    }

    pub fn configure(&mut self, width: u32, height: u32) {
        if width > 0 {
            self.width = f64::from(width);
        }
        if height > 0 {
            self.height = f64::from(height);
        }
    }

    pub fn close(&mut self) {
        self.frame.destroy();
    }

    fn reload(&mut self) {
        self.entries = read_entries(&self.directory);
        self.selected = None;
        self.scroll = 0;
        self.cancel_flick();
    }

    fn visible_rows(&self) -> usize {
        let layout = save_layout(self.width, self.height);
        (layout.list.height / ROW_HEIGHT).floor().max(1.0) as usize
    }

    /// Largest row offset the list viewport allows.
    pub fn max_scroll(&self) -> usize {
        self.entries
            .len()
            .saturating_sub(self.visible_rows().max(1))
    }

    fn apply_wheel_step(&mut self, dy: f64) {
        let visible = self.visible_rows();
        let step = tinshell_ui::scroll::wheel_rows(dy, ROW_HEIGHT) as isize;
        let next = self.scroll as isize + step;
        self.scroll = next.max(0) as usize;
        self.clamp_scroll(visible);
    }

    fn apply_flick_rows(&mut self) -> bool {
        let steps = (self.flick_px / ROW_HEIGHT).trunc() as isize;
        if steps == 0 {
            return false;
        }
        self.flick_px -= steps as f64 * ROW_HEIGHT;
        let visible = self.visible_rows();
        let next = self.scroll as isize + steps;
        self.scroll = next.max(0) as usize;
        self.clamp_scroll(visible);
        true
    }

    fn touchpad_scroll(
        &mut self,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
    ) -> bool {
        self.flick.input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            self.flick_px += dy;
            return self.apply_flick_rows();
        }
        false
    }

    /// Advance one kinetic frame over the dialog row list.
    pub fn advance_flick(&mut self, now_ms: u64) -> bool {
        if !self.flick.is_active() {
            return false;
        }
        let mut residual = self.flick_px;
        let _ = self.flick.advance(now_ms as f64, |_dx, dy| {
            residual += dy;
            (0.0, dy)
        });
        self.flick_px = residual;
        self.apply_flick_rows()
    }

    /// Cancel an active kinetic glide and drop any partial row travel.
    pub fn cancel_flick(&mut self) {
        self.flick.cancel();
        self.flick_px = 0.0;
    }

    /// Next kinetic frame or gesture-release deadline for the row list.
    pub fn flick_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.flick
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    fn go_up(&mut self) {
        if let Some(parent) = self.directory.parent()
            && parent != self.directory
            && !parent.as_os_str().is_empty()
        {
            self.directory = parent.to_path_buf();
            self.reload();
            self.error = None;
        }
    }

    fn enter_directory(&mut self, path: PathBuf) {
        if !path.is_dir() {
            return;
        }
        self.directory = path;
        self.reload();
        self.error = None;
    }

    fn activate_entry(&mut self, index: usize) -> SaveAsAction {
        let Some(entry) = self.entries.get(index) else {
            return SaveAsAction::None;
        };
        if entry.is_dir {
            let path = entry.path.clone();
            self.enter_directory(path);
            SaveAsAction::None
        } else {
            let name = entry.name.clone();
            self.name.set_text(name);
            self.list_focus = false;
            SaveAsAction::None
        }
    }

    fn clamp_scroll(&mut self, visible: usize) {
        let max = self.entries.len().saturating_sub(visible.max(1));
        self.scroll = self.scroll.min(max);
    }

    fn accept(&mut self) -> SaveAsAction {
        let raw = self.name.text().trim().to_string();
        if raw.is_empty() {
            self.error = Some("enter a file name".to_string());
            return SaveAsAction::None;
        }
        let expanded = expand_tilde(&raw, &self.home);
        let target = if expanded.is_absolute() {
            expanded
        } else {
            self.directory.join(expanded)
        };
        if target.is_dir() {
            self.error = Some("target is a directory".to_string());
            return SaveAsAction::None;
        }
        SaveAsAction::Save(target)
    }

    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers, now_ms: u64) -> SaveAsAction {
        self.cancel_flick();
        self.last_click = None;
        let _ = now_ms;
        match key {
            Key::Escape => return SaveAsAction::Cancel,
            Key::Tab => {
                self.list_focus = !self.list_focus;
                return SaveAsAction::None;
            }
            Key::Enter => {
                if self.list_focus
                    && let Some(index) = self.selected
                {
                    if self.entries.get(index).is_some_and(|entry| entry.is_dir) {
                        return self.activate_entry(index);
                    }
                    self.activate_entry(index);
                    return SaveAsAction::None;
                }
                return self.accept();
            }
            Key::Up | Key::Down if self.list_focus => {
                let count = self.entries.len();
                if count == 0 {
                    return SaveAsAction::None;
                }
                let next = match (key, self.selected) {
                    (Key::Up, Some(0)) | (Key::Up, None) => 0,
                    (Key::Up, Some(index)) => index - 1,
                    (Key::Down, Some(index)) => (index + 1).min(count - 1),
                    (Key::Down, None) => 0,
                    _ => 0,
                };
                self.selected = Some(next);
                let layout = save_layout(self.width, self.height);
                let visible = (layout.list.height / ROW_HEIGHT).floor().max(1.0) as usize;
                if next < self.scroll {
                    self.scroll = next;
                } else if next >= self.scroll + visible {
                    self.scroll = next + 1 - visible;
                }
                self.clamp_scroll(visible);
                return SaveAsAction::None;
            }
            _ => {}
        }
        if !self.list_focus
            && modifiers.ctrl
            && matches!(key, Key::Character('a') | Key::Character('A'))
        {
            self.name.select_all();
            return SaveAsAction::None;
        }
        let mut clipboard = tinshell_ui::SystemTextClipboard;
        if !self.list_focus
            && self
                .name
                .handle_key_with_clipboard(&key, &modifiers, &mut clipboard)
        {
            self.error = None;
        }
        SaveAsAction::None
    }

    pub fn insert_text(&mut self, text: &str) {
        if self.list_focus {
            return;
        }
        self.name.insert_text(text);
        self.error = None;
    }

    pub fn pointer_cursor(&self, x: f64, y: f64) -> tinshell_ui::CursorRole {
        let layout = save_layout(self.width, self.height);
        tinshell_ui::text_input_cursor_at(layout.name, x, y)
    }

    fn breadcrumb_hit(&self, x: f64, y: f64) -> Option<usize> {
        let layout = save_layout(self.width, self.height);
        if !contains(layout.breadcrumb, x, y) {
            return None;
        }
        let segments = breadcrumb_segments(&self.directory);
        let mut cursor = layout.breadcrumb.x;
        for (index, (label, _)) in segments.iter().enumerate() {
            let width = 12.0 + label.chars().count() as f64 * 7.6 + 15.0;
            let rect = Rect::new(cursor, layout.breadcrumb.y, width, layout.breadcrumb.height);
            if contains(rect, x, y) {
                return Some(index);
            }
            cursor += width + 4.0;
            if cursor > layout.breadcrumb.right() {
                break;
            }
        }
        None
    }

    fn hit(&self, x: f64, y: f64) -> SaveHit {
        let layout = save_layout(self.width, self.height);
        if contains(layout.up, x, y) {
            return SaveHit::Up;
        }
        if contains(layout.cancel, x, y) {
            return SaveHit::Cancel;
        }
        if contains(layout.save, x, y) {
            return SaveHit::Save;
        }
        if contains(layout.name, x, y) {
            return SaveHit::Name;
        }
        if contains(layout.list, x, y) {
            let row = ((y - layout.list.y) / ROW_HEIGHT).floor().max(0.0) as usize;
            let index = self.scroll + row;
            if index < self.entries.len() {
                return SaveHit::Row(index);
            }
            return SaveHit::List;
        }
        if let Some(index) = self.breadcrumb_hit(x, y) {
            return SaveHit::Breadcrumb(index);
        }
        if contains(layout.sidebar, x, y) {
            let place_y = layout.sidebar.y + 8.0;
            if y >= place_y {
                let index = ((y - place_y) / PLACE_HEIGHT).floor() as usize;
                let list = places(&self.home);
                if index < list.len() {
                    return SaveHit::Place(index);
                }
            }
            return SaveHit::List;
        }
        SaveHit::None
    }

    pub fn handle_pointer(
        &mut self,
        kind: PointerKind,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> SaveAsAction {
        if matches!(kind, PointerKind::Press(_)) {
            self.cancel_flick();
        }
        match kind {
            PointerKind::Press(button) if button == PRIMARY_BUTTON => {
                self.pressed = self.hit(x, y);
                match self.pressed {
                    SaveHit::Row(index) => {
                        let double = self.last_click.is_some_and(|(at, row)| {
                            row == index && now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS
                        });
                        self.selected = Some(index);
                        self.list_focus = true;
                        if double {
                            self.last_click = None;
                            return self.activate_entry(index);
                        }
                        self.last_click = Some((now_ms, index));
                    }
                    SaveHit::Name => {
                        self.list_focus = false;
                        self.last_click = None;
                        let layout = save_layout(self.width, self.height);
                        input_press_at_x(&mut self.name, layout.name, x);
                        self.name_dragging = true;
                    }
                    SaveHit::Place(index) => {
                        let list = places(&self.home);
                        if let Some((_, path)) = list.get(index) {
                            let path = path.clone();
                            if path.is_dir() {
                                self.enter_directory(path);
                            }
                        }
                        self.last_click = None;
                    }
                    SaveHit::Breadcrumb(index) => {
                        let segments = breadcrumb_segments(&self.directory);
                        if let Some((_, path)) = segments.get(index) {
                            let path = path.clone();
                            self.enter_directory(path);
                        }
                        self.last_click = None;
                    }
                    _ => {}
                }
                SaveAsAction::None
            }
            PointerKind::Motion if self.name_dragging => {
                let layout = save_layout(self.width, self.height);
                input_drag_to_x(&mut self.name, layout.name, x);
                SaveAsAction::None
            }
            PointerKind::Leave => {
                self.name_dragging = false;
                SaveAsAction::None
            }
            PointerKind::Release(button) if button == PRIMARY_BUTTON => {
                if self.name_dragging {
                    self.name_dragging = false;
                    self.pressed = SaveHit::None;
                    return SaveAsAction::None;
                }
                let hit = self.hit(x, y);
                let pressed = self.pressed;
                self.pressed = SaveHit::None;
                if hit != pressed {
                    return SaveAsAction::None;
                }
                match hit {
                    SaveHit::Up => {
                        self.go_up();
                        SaveAsAction::None
                    }
                    SaveHit::Cancel => SaveAsAction::Cancel,
                    SaveHit::Save => self.accept(),
                    _ => SaveAsAction::None,
                }
            }
            PointerKind::Axis { dy, .. } if dy != 0.0 => {
                self.cancel_flick();
                self.apply_wheel_step(dy);
                SaveAsAction::None
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                let source = map_axis_source(source);
                if source.is_touchpad() {
                    let _ = self.touchpad_scroll(dx, dy, source, stop, timestamp_ms);
                } else {
                    self.cancel_flick();
                    if dy != 0.0 {
                        self.apply_wheel_step(dy);
                    }
                }
                SaveAsAction::None
            }
            _ => SaveAsAction::None,
        }
    }

    pub fn row_point(&self, index: usize) -> Option<(f64, f64)> {
        if index < self.scroll || index >= self.entries.len() {
            return None;
        }
        let layout = save_layout(self.width, self.height);
        let row = index - self.scroll;
        let y = layout.list.y + row as f64 * ROW_HEIGHT + ROW_HEIGHT / 2.0;
        if y > layout.list.y + layout.list.height {
            return None;
        }
        Some((layout.list.x + layout.list.width / 2.0, y))
    }

    pub fn place_point(&self, index: usize) -> Option<(f64, f64)> {
        let layout = save_layout(self.width, self.height);
        let y = layout.sidebar.y + 8.0 + index as f64 * PLACE_HEIGHT + PLACE_HEIGHT / 2.0;
        Some((layout.sidebar.x + layout.sidebar.width / 2.0, y))
    }

    pub fn breadcrumb_point(&self, index: usize) -> Option<(f64, f64)> {
        let layout = save_layout(self.width, self.height);
        let segments = breadcrumb_segments(&self.directory);
        let mut cursor = layout.breadcrumb.x;
        for (current, (label, _)) in segments.iter().enumerate() {
            let width = 12.0 + label.chars().count() as f64 * 7.6 + 15.0;
            if current == index {
                return Some((
                    cursor + width / 2.0,
                    layout.breadcrumb.y + layout.breadcrumb.height / 2.0,
                ));
            }
            cursor += width + 4.0;
        }
        None
    }

    pub fn button_points(&self) -> (f64, f64, f64, f64, f64, f64) {
        let layout = save_layout(self.width, self.height);
        (
            layout.up.x + layout.up.width / 2.0,
            layout.up.y + layout.up.height / 2.0,
            layout.save.x + layout.save.width / 2.0,
            layout.save.y + layout.save.height / 2.0,
            layout.cancel.x + layout.cancel.width / 2.0,
            layout.cancel.y + layout.cancel.height / 2.0,
        )
    }

    pub fn name_point(&self) -> (f64, f64) {
        let layout = save_layout(self.width, self.height);
        (
            layout.name.x + layout.name.width / 2.0,
            layout.name.y + layout.name.height / 2.0,
        )
    }

    pub fn name_index_at(&self, x: f64) -> usize {
        let layout = save_layout(self.width, self.height);
        input_index_at_x(&self.name, layout.name, x)
    }

    pub fn name_press_at(&mut self, x: f64) -> usize {
        let layout = save_layout(self.width, self.height);
        input_press_at_x(&mut self.name, layout.name, x)
    }

    pub fn name_caret_x(&self, index: usize) -> f64 {
        let layout = save_layout(self.width, self.height);
        input_caret_x(&self.name, layout.name, index)
    }

    pub fn render(&self, scale: f64, config: &ConfigStore) -> Result<ImageSurface, UiError> {
        let _style = AnnotateStyle::from_store(config);
        let layout = save_layout(self.width, self.height);
        let font = UiStyle::builtin().font_family;
        HeadlessSurface::render(
            RenderTarget::new(self.width, self.height, scale),
            |canvas| {
                draw_save_dialog(canvas, self, &layout, &font);
            },
        )
    }
}

fn button(
    canvas: &Canvas,
    rect: Rect,
    label: &str,
    font: &str,
    primary: bool,
    hovered: bool,
    pressed: bool,
) {
    let fill = if primary {
        if hovered || pressed {
            Paint::new(ACCENT.0 + 0.06, ACCENT.1 + 0.05, ACCENT.2 + 0.03, 1.0)
        } else {
            accent_paint()
        }
    } else if pressed {
        Paint::new(1.0, 1.0, 1.0, 0.12)
    } else if hovered {
        Paint::new(1.0, 1.0, 1.0, 0.08)
    } else {
        Paint::new(1.0, 1.0, 1.0, 0.04)
    };
    canvas.fill_rounded_rect(rect, CornerRadii::uniform(6.0), fill);
    let ink = if primary {
        Paint::new(1.0, 1.0, 1.0, 1.0)
    } else {
        text_paint()
    };
    let mut text_style = TextStyle::new(13.0, ink);
    text_style.family = font.to_string();
    text_style.weight = if primary {
        TextStyleWeight::SemiBold
    } else {
        TextStyleWeight::Normal
    };
    let _ = draw_text(canvas, rect, label, &text_style, TextAlign::Center);
}

fn draw_input(
    canvas: &Canvas,
    rect: Rect,
    input: &TextInput,
    placeholder: &str,
    font: &str,
    focused: bool,
    invalid: bool,
) {
    canvas.fill_rounded_rect(
        rect,
        CornerRadii::uniform(6.0),
        Paint::new(FIELD_BG.0, FIELD_BG.1, FIELD_BG.2, 1.0),
    );
    let border = if invalid {
        Paint::new(0.90, 0.33, 0.33, 1.0)
    } else if focused {
        accent_paint()
    } else {
        hairline_paint()
    };
    canvas.stroke_rounded_rect(rect, CornerRadii::uniform(6.0), border, 1.0);
    let inner = Rect::new(
        rect.x + 8.0,
        rect.y,
        (rect.width - 16.0).max(0.0),
        rect.height,
    );
    let display = input.text();
    let mut prefix_width = 0.0;
    let mut scroll = 0.0;
    let mut text_style = TextStyle::new(13.0, text_paint());
    text_style.family = font.to_string();
    if !display.is_empty() {
        let layout = canvas.pango_layout_logical(display, &text_style);
        let total = canvas.layout_metrics(&layout).logical_width;
        let prefix: String = display.chars().take(input.cursor()).collect();
        prefix_width = if prefix.is_empty() {
            0.0
        } else {
            canvas
                .layout_metrics(&canvas.pango_layout_logical(&prefix, &text_style))
                .logical_width
        };
        scroll = tinshell_ui::entry_scroll_offset(total, inner.width, prefix_width);
        let cr = canvas.context();
        let _ = cr.save();
        if scroll > 0.0 {
            cr.rectangle(inner.x, inner.y, inner.width, inner.height);
            cr.clip();
        }
        let metrics = canvas.layout_metrics(&layout);
        let y = inner.y + ((inner.height - metrics.logical_height) / 2.0).floor();
        canvas.draw_layout(inner.x - scroll, y, &layout);
        let _ = cr.restore();
    } else if !placeholder.is_empty() {
        let mut style = TextStyle::new(13.0, muted_paint());
        style.family = font.to_string();
        let _ = draw_text(canvas, inner, placeholder, &style, TextAlign::Left);
    }
    let _ = (prefix_width, scroll);
    input.draw_caret_and_selection(
        canvas,
        inner,
        &text_style,
        focused,
        true,
        accent_paint(),
        Paint::new(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.3),
    );
}

fn draw_folder(canvas: &Canvas, x: f64, cy: f64, muted: bool) {
    let colour = if muted { muted_paint() } else { text_paint() };
    let fill = if muted {
        Paint::new(colour.r, colour.g, colour.b, 0.85)
    } else {
        Paint::new(0.78, 0.78, 0.78, 1.0)
    };
    canvas.fill_rounded_rect(
        Rect::new(x, cy - 3.5, 8.0, 3.5),
        CornerRadii::uniform(1.0),
        fill,
    );
    canvas.fill_rounded_rect(
        Rect::new(x, cy - 5.0, 14.0, 10.0),
        CornerRadii::uniform(2.0),
        fill,
    );
}

fn draw_file_icon(canvas: &Canvas, x: f64, cy: f64) {
    canvas.fill_rounded_rect(
        Rect::new(x + 2.0, cy - 6.0, 10.0, 12.0),
        CornerRadii::uniform(1.5),
        Paint::new(0.72, 0.72, 0.72, 0.9),
    );
    canvas.fill_rect(
        Rect::new(x + 4.0, cy - 2.0, 6.0, 1.0),
        Paint::new(0.22, 0.22, 0.22, 1.0),
    );
    canvas.fill_rect(
        Rect::new(x + 4.0, cy + 1.0, 4.0, 1.0),
        Paint::new(0.22, 0.22, 0.22, 1.0),
    );
}

fn draw_save_dialog(canvas: &Canvas, dialog: &SaveAsDialog, layout: &SaveLayout, font: &str) {
    canvas.fill_rect(
        Rect::new(0.0, 0.0, dialog.width, dialog.height),
        panel_paint(),
    );
    canvas.fill_rect(layout.header, header_paint());
    canvas.fill_rect(
        Rect::new(
            layout.header.x,
            layout.header.bottom() - 1.0,
            layout.header.width,
            1.0,
        ),
        hairline_paint(),
    );
    canvas.fill_rect(layout.sidebar, sidebar_paint());
    canvas.fill_rect(
        Rect::new(
            layout.sidebar.x,
            layout.sidebar.y,
            1.0,
            layout.sidebar.height,
        ),
        hairline_paint(),
    );
    let mut heading = TextStyle::new(14.0, text_paint());
    heading.family = font.to_string();
    heading.weight = TextStyleWeight::SemiBold;
    let _ = draw_text(
        canvas,
        layout.title,
        dialog.frame.title(),
        &heading,
        TextAlign::Center,
    );
    let hovered_cancel = dialog.pressed == SaveHit::Cancel;
    let hovered_save = dialog.pressed == SaveHit::Save;
    button(
        canvas,
        layout.cancel,
        "Cancel",
        font,
        false,
        hovered_cancel,
        hovered_cancel,
    );
    button(
        canvas,
        layout.save,
        "Save",
        font,
        true,
        hovered_save,
        hovered_save,
    );

    let places = places(&dialog.home);
    for (index, (label, path)) in places.iter().enumerate() {
        let row = Rect::new(
            layout.sidebar.x + 6.0,
            layout.sidebar.y + 8.0 + index as f64 * PLACE_HEIGHT + 2.0,
            layout.sidebar.width - 12.0,
            PLACE_HEIGHT - 4.0,
        );
        let active = *path == dialog.directory && path.is_dir();
        if active {
            canvas.fill_rounded_rect(
                row,
                CornerRadii::uniform(6.0),
                Paint::new(1.0, 1.0, 1.0, 0.12),
            );
        }
        let muted = !path.is_dir() && *label != "Home";
        draw_folder(canvas, row.x + 10.0, row.y + row.height / 2.0, muted);
        let mut label_style =
            TextStyle::new(13.0, if muted { muted_paint() } else { text_paint() });
        label_style.family = font.to_string();
        let text_rect = Rect::new(row.x + 32.0, row.y, row.width - 38.0, row.height);
        let _ = draw_text(canvas, text_rect, label, &label_style, TextAlign::Left);
    }

    let up_hovered = dialog.pressed == SaveHit::Up;
    if up_hovered {
        canvas.fill_rounded_rect(
            layout.up,
            CornerRadii::uniform(6.0),
            Paint::new(1.0, 1.0, 1.0, 0.1),
        );
    }
    let mut arrow_style = TextStyle::new(15.0, text_paint());
    arrow_style.family = font.to_string();
    let _ = draw_text(canvas, layout.up, "↑", &arrow_style, TextAlign::Center);

    let segments = breadcrumb_segments(&dialog.directory);
    let mut cursor = layout.breadcrumb.x;
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        layout.breadcrumb.x,
        layout.breadcrumb.y,
        layout.breadcrumb.width,
        layout.breadcrumb.height,
    );
    cr.clip();
    for (index, (label, _)) in segments.iter().enumerate() {
        let width = 12.0 + label.chars().count() as f64 * 7.6 + 15.0;
        let seg = Rect::new(cursor, layout.breadcrumb.y, width, layout.breadcrumb.height);
        if cursor + width > layout.breadcrumb.x {
            canvas.fill_rounded_rect(
                seg,
                CornerRadii::uniform(6.0),
                Paint::new(1.0, 1.0, 1.0, 0.05),
            );
            let mut seg_style = TextStyle::new(13.0, text_paint());
            seg_style.family = font.to_string();
            let _ = draw_text(canvas, seg, label, &seg_style, TextAlign::Center);
        }
        cursor += width + 4.0;
        if index + 1 < segments.len() {
            let sep = Rect::new(
                cursor - 3.0,
                layout.breadcrumb.y,
                10.0,
                layout.breadcrumb.height,
            );
            let mut sep_style = TextStyle::new(12.0, muted_paint());
            sep_style.family = font.to_string();
            let _ = draw_text(canvas, sep, "›", &sep_style, TextAlign::Center);
            cursor += 8.0;
        }
    }
    let _ = cr.restore();

    let name_col = Rect::new(
        layout.column_header.x + 28.0,
        layout.column_header.y,
        layout.column_header.width - 120.0,
        layout.column_header.height,
    );
    let size_col = Rect::new(
        layout.column_header.right() - 86.0,
        layout.column_header.y,
        78.0,
        layout.column_header.height,
    );
    let mut head_style = TextStyle::new(12.0, muted_paint());
    head_style.family = font.to_string();
    let _ = draw_text(canvas, name_col, "Name", &head_style, TextAlign::Left);
    let _ = draw_text(canvas, size_col, "Size", &head_style, TextAlign::Right);
    canvas.fill_rect(
        Rect::new(
            layout.column_header.x,
            layout.column_header.bottom(),
            layout.column_header.width,
            1.0,
        ),
        hairline_paint(),
    );

    canvas.fill_rounded_rect(
        layout.list,
        CornerRadii::uniform(6.0),
        Paint::new(30.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0, 0.7),
    );
    let visible = (layout.list.height / ROW_HEIGHT).floor().max(1.0) as usize;
    for (row, entry) in dialog
        .entries
        .iter()
        .skip(dialog.scroll)
        .take(visible)
        .enumerate()
    {
        let index = dialog.scroll + row;
        let rect = Rect::new(
            layout.list.x + 2.0,
            layout.list.y + 2.0 + row as f64 * ROW_HEIGHT,
            (layout.list.width - 4.0).max(0.0),
            ROW_HEIGHT,
        );
        if dialog.selected == Some(index) {
            canvas.fill_rounded_rect(
                rect,
                CornerRadii::uniform(5.0),
                Paint::new(ACCENT.0, ACCENT.1, ACCENT.2, 0.35),
            );
        }
        let cy = rect.y + rect.height / 2.0;
        if entry.is_dir {
            draw_folder(canvas, rect.x + 8.0, cy, false);
        } else {
            draw_file_icon(canvas, rect.x + 8.0, cy);
        }
        let label_rect = Rect::new(
            rect.x + 30.0,
            rect.y,
            (rect.width - 120.0).max(20.0),
            rect.height,
        );
        let mut row_style = TextStyle::new(13.0, text_paint());
        row_style.family = font.to_string();
        let _ = draw_text(canvas, label_rect, &entry.name, &row_style, TextAlign::Left);
        if !entry.is_dir {
            let size_rect = Rect::new(rect.right() - 86.0, rect.y, 78.0, rect.height);
            let mut size_style = TextStyle::new(12.0, muted_paint());
            size_style.family = font.to_string();
            let _ = draw_text(
                canvas,
                size_rect,
                &short_size(entry.size),
                &size_style,
                TextAlign::Right,
            );
        }
    }
    if dialog.entries.is_empty() {
        let mut empty_style = TextStyle::new(13.0, muted_paint());
        empty_style.family = font.to_string();
        let inner = Rect::new(
            layout.list.x + 12.0,
            layout.list.y + 10.0,
            layout.list.width - 24.0,
            22.0,
        );
        let _ = draw_text(canvas, inner, "(empty)", &empty_style, TextAlign::Left);
    }

    let mut label_style = TextStyle::new(13.0, muted_paint());
    label_style.family = font.to_string();
    let _ = draw_text(
        canvas,
        layout.name_label,
        "Name",
        &label_style,
        TextAlign::Right,
    );
    draw_input(
        canvas,
        layout.name,
        &dialog.name,
        "file name",
        font,
        !dialog.list_focus,
        dialog.error.is_some(),
    );
    if let Some(error) = &dialog.error {
        let mut error_style = TextStyle::new(12.0, Paint::new(0.90, 0.33, 0.33, 1.0));
        error_style.family = font.to_string();
        let _ = draw_text(canvas, layout.error, error, &error_style, TextAlign::Left);
    }
}

fn map_axis_source(source: AxisSource) -> ScrollSource {
    match source {
        AxisSource::Wheel => ScrollSource::Wheel,
        AxisSource::Finger => ScrollSource::Finger,
        AxisSource::Continuous => ScrollSource::Continuous,
        AxisSource::Unknown => ScrollSource::Unknown,
    }
}

fn normalize_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let expanded = match hex.len() {
        3 => hex.chars().flat_map(|ch| [ch, ch]).collect::<String>(),
        6 => hex.to_string(),
        _ => return None,
    };
    if !expanded.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", expanded.to_ascii_lowercase()))
}

fn hex_to_rgb(hex: &str) -> (f64, f64, f64) {
    let clean = normalize_hex(hex).unwrap_or_else(|| "#ffffff".to_string());
    let r = u8::from_str_radix(&clean[1..3], 16).unwrap_or(255);
    let g = u8::from_str_radix(&clean[3..5], 16).unwrap_or(255);
    let b = u8::from_str_radix(&clean[5..7], 16).unwrap_or(255);
    (
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
    )
}

fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta <= f64::EPSILON {
        0.0
    } else if (max - r).abs() <= f64::EPSILON {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if (max - g).abs() <= f64::EPSILON {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    let sat = if max <= f64::EPSILON {
        0.0
    } else {
        delta / max
    };
    (
        hue.rem_euclid(1.0),
        sat.clamp(0.0, 1.0),
        max.clamp(0.0, 1.0),
    )
}

fn hsv_to_hex(h: f64, s: f64, v: f64) -> String {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let c = v * s;
    let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h6.floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |value: f64| ((value + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", to(r), to(g), to(b))
}

fn palette_colours() -> Vec<String> {
    let grays = [
        "#000000", "#1e1e1e", "#3d3d3d", "#5c5c5c", "#7a7a7a", "#999999", "#c4c4c4", "#ffffff",
    ];
    let mut colours: Vec<String> = grays.iter().map(|value| value.to_string()).collect();
    let hues = [0.0, 30.0, 55.0, 120.0, 190.0, 220.0, 275.0, 320.0];
    let rows = [(1.0, 0.82), (1.0, 0.55), (0.72, 0.78)];
    for (v, s) in rows {
        for hue in hues {
            colours.push(hsv_to_hex(hue / 360.0, s, v));
        }
    }
    let soft = [0.24, 0.32, 0.42, 0.52, 0.62, 0.72, 0.82, 0.92];
    for v in soft {
        colours.push(hsv_to_hex(210.0 / 360.0, 0.35, v));
    }
    colours
}

fn palette_cell(layout: &ContentLayout, index: usize) -> Rect {
    let cols = 8usize;
    let gap = 4.0;
    let cell = ((layout.palette.width - gap * (cols as f64 - 1.0)) / cols as f64).min(28.0);
    let col = index % cols;
    let row = index / cols;
    Rect::new(
        layout.palette.x + col as f64 * (cell + gap),
        layout.palette.y + row as f64 * (cell + gap),
        cell,
        cell,
    )
}

/// Modal custom-colour dialog for one editor window.
pub struct ColourDialog {
    pub editor_id: u64,
    frame: CardFrame,
    pub input: TextInput,
    pub initial: String,
    pub error: Option<String>,
    width: f64,
    height: f64,
    pressed: ColourHit,
    drag: ColourDrag,
    input_dragging: bool,
    hue: f64,
    sat: f64,
    val: f64,
}

impl ColourDialog {
    pub fn new(editor: &EditorWindow) -> Self {
        let frame = CardFrame::new(
            CardFrameSpec::new(
                "annotate-colour",
                "stroke colour",
                COLOUR_WIDTH,
                COLOUR_HEIGHT,
            )
            .min_size(440.0, 320.0),
        );
        let (r, g, b) = hex_to_rgb(&editor.colour);
        let (hue, sat, val) = rgb_to_hsv(r, g, b);
        let mut dialog = Self {
            editor_id: editor.id,
            frame,
            input: TextInput::with_text(editor.colour.clone()),
            initial: editor.colour.clone(),
            error: None,
            width: COLOUR_WIDTH,
            height: COLOUR_HEIGHT,
            pressed: ColourHit::None,
            drag: ColourDrag::None,
            input_dragging: false,
            hue,
            sat,
            val,
        };
        dialog.sync_hsv_from_input();
        dialog.frame.present();
        dialog
    }

    pub fn window_key(&self) -> String {
        format!("annotate-colour-{}", self.editor_id)
    }

    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        self.frame.window_spec(identity, WindowAppId::Annotate)
    }

    pub fn configure(&mut self, width: u32, height: u32) {
        if width > 0 {
            self.width = f64::from(width);
        }
        if height > 0 {
            self.height = f64::from(height);
        }
    }

    pub fn close(&mut self) {
        self.frame.destroy();
    }

    fn sync_hsv_from_input(&mut self) {
        if let Some(hex) = normalize_hex(self.input.text()) {
            let (r, g, b) = hex_to_rgb(&hex);
            let (hue, sat, val) = rgb_to_hsv(r, g, b);
            self.hue = hue;
            self.sat = sat;
            self.val = val;
        }
    }

    fn set_hsv(&mut self, hue: f64, sat: f64, val: f64) {
        self.hue = hue.rem_euclid(1.0);
        self.sat = sat.clamp(0.0, 1.0);
        self.val = val.clamp(0.0, 1.0);
        let hex = hsv_to_hex(self.hue, self.sat, self.val);
        self.input.set_text(hex);
        self.error = None;
    }

    fn update_plane(&mut self, x: f64, y: f64) {
        let layout = colour_layout(self.width, self.height);
        let sat = ((x - layout.plane.x) / layout.plane.width).clamp(0.0, 1.0);
        let val = 1.0 - ((y - layout.plane.y) / layout.plane.height).clamp(0.0, 1.0);
        self.set_hsv(self.hue, sat, val);
    }

    fn update_hue(&mut self, y: f64) {
        let layout = colour_layout(self.width, self.height);
        let hue = ((y - layout.hue.y) / layout.hue.height).clamp(0.0, 1.0);
        self.set_hsv(hue, self.sat, self.val);
    }

    pub fn button_points(&self) -> (f64, f64, f64, f64, f64, f64) {
        let layout = colour_layout(self.width, self.height);
        (
            layout.select.x + layout.select.width / 2.0,
            layout.select.y + layout.select.height / 2.0,
            layout.cancel.x + layout.cancel.width / 2.0,
            layout.cancel.y + layout.cancel.height / 2.0,
            layout.hex.x + layout.hex.width / 2.0,
            layout.hex.y + layout.hex.height / 2.0,
        )
    }

    pub fn plane_point(&self) -> (f64, f64) {
        let layout = colour_layout(self.width, self.height);
        (
            layout.plane.x + self.sat * layout.plane.width,
            layout.plane.y + (1.0 - self.val) * layout.plane.height,
        )
    }

    pub fn palette_point(&self, index: usize) -> Option<(f64, f64)> {
        let layout = colour_layout(self.width, self.height);
        let colours = palette_colours();
        if index >= colours.len() {
            return None;
        }
        let rect = palette_cell(&layout, index);
        if rect.bottom() > layout.palette.bottom() + 0.5 {
            return None;
        }
        Some((rect.x + rect.width / 2.0, rect.y + rect.height / 2.0))
    }

    fn accept(&mut self) -> ColourAction {
        match normalize_hex(self.input.text()) {
            Some(hex) => ColourAction::Pick(hex),
            None => {
                self.error = Some("use #rrggbb".to_string());
                ColourAction::None
            }
        }
    }

    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers, _now_ms: u64) -> ColourAction {
        match key {
            Key::Escape => ColourAction::Cancel,
            Key::Enter => self.accept(),
            _ => {
                let mut clipboard = tinshell_ui::SystemTextClipboard;
                if self
                    .input
                    .handle_key_with_clipboard(&key, &modifiers, &mut clipboard)
                {
                    self.error = None;
                    self.sync_hsv_from_input();
                }
                ColourAction::None
            }
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        self.input.insert_text(text);
        self.error = None;
        self.sync_hsv_from_input();
    }

    pub fn pointer_cursor(&self, x: f64, y: f64) -> tinshell_ui::CursorRole {
        let layout = colour_layout(self.width, self.height);
        tinshell_ui::text_input_cursor_at(layout.hex, x, y)
    }

    fn hit(&self, x: f64, y: f64) -> ColourHit {
        let layout = colour_layout(self.width, self.height);
        if contains(layout.cancel, x, y) {
            return ColourHit::Cancel;
        }
        if contains(layout.select, x, y) {
            return ColourHit::Select;
        }
        if contains(layout.hex, x, y) {
            return ColourHit::Input;
        }
        if contains(layout.plane, x, y) {
            return ColourHit::Plane;
        }
        if contains(layout.hue, x, y) {
            return ColourHit::Hue;
        }
        let colours = palette_colours();
        let cell = palette_cell(&layout, 0);
        let rows = ((layout.palette.height + 4.0) / (cell.height + 4.0))
            .floor()
            .max(0.0) as usize;
        for index in 0..colours.len().min(rows * 8) {
            if contains(palette_cell(&layout, index), x, y) {
                return ColourHit::Palette(index);
            }
        }
        ColourHit::None
    }

    pub fn handle_pointer(
        &mut self,
        kind: PointerKind,
        x: f64,
        y: f64,
        _now_ms: u64,
    ) -> ColourAction {
        match kind {
            PointerKind::Press(button) if button == PRIMARY_BUTTON => {
                let hit = self.hit(x, y);
                self.pressed = hit;
                match hit {
                    ColourHit::Plane => {
                        self.drag = ColourDrag::Plane;
                        self.update_plane(x, y);
                    }
                    ColourHit::Hue => {
                        self.drag = ColourDrag::Hue;
                        self.update_hue(y);
                    }
                    ColourHit::Palette(index) => {
                        let colours = palette_colours();
                        if let Some(hex) = colours.get(index) {
                            self.input.set_text(hex.clone());
                            self.error = None;
                            self.sync_hsv_from_input();
                        }
                    }
                    ColourHit::Input => {
                        let layout = colour_layout(self.width, self.height);
                        input_press_at_x(&mut self.input, layout.hex, x);
                        self.input_dragging = true;
                    }
                    _ => {}
                }
                ColourAction::None
            }
            PointerKind::Motion => {
                if self.input_dragging {
                    let layout = colour_layout(self.width, self.height);
                    input_drag_to_x(&mut self.input, layout.hex, x);
                    self.sync_hsv_from_input();
                    return ColourAction::None;
                }
                match self.drag {
                    ColourDrag::Plane => self.update_plane(x, y),
                    ColourDrag::Hue => self.update_hue(y),
                    ColourDrag::None => {}
                }
                ColourAction::None
            }
            PointerKind::Release(button) if button == PRIMARY_BUTTON => {
                if self.input_dragging {
                    self.input_dragging = false;
                    self.pressed = ColourHit::None;
                    return ColourAction::None;
                }
                let hit = self.hit(x, y);
                let pressed = self.pressed;
                let dragging = self.drag != ColourDrag::None;
                self.pressed = ColourHit::None;
                self.drag = ColourDrag::None;
                if dragging || hit != pressed {
                    return ColourAction::None;
                }
                match hit {
                    ColourHit::Cancel => ColourAction::Cancel,
                    ColourHit::Select => self.accept(),
                    _ => ColourAction::None,
                }
            }
            PointerKind::Leave => {
                if self.drag != ColourDrag::None {
                    self.drag = ColourDrag::None;
                }
                self.input_dragging = false;
                ColourAction::None
            }
            _ => ColourAction::None,
        }
    }

    pub fn input_index_at(&self, x: f64) -> usize {
        let layout = colour_layout(self.width, self.height);
        input_index_at_x(&self.input, layout.hex, x)
    }

    pub fn input_press_at(&mut self, x: f64) -> usize {
        let layout = colour_layout(self.width, self.height);
        input_press_at_x(&mut self.input, layout.hex, x)
    }

    pub fn input_caret_x(&self, index: usize) -> f64 {
        let layout = colour_layout(self.width, self.height);
        input_caret_x(&self.input, layout.hex, index)
    }

    pub fn render(&self, scale: f64, config: &ConfigStore) -> Result<ImageSurface, UiError> {
        let _style = AnnotateStyle::from_store(config);
        let font = UiStyle::builtin().font_family;
        let layout = colour_layout(self.width, self.height);
        HeadlessSurface::render(
            RenderTarget::new(self.width, self.height, scale),
            |canvas| {
                draw_colour_dialog(canvas, self, &layout, &font);
            },
        )
    }
}

fn paint_plane(canvas: &Canvas, rect: Rect, hue: f64) {
    let (hr, hg, hb) = hex_to_rgb(&hsv_to_hex(hue, 1.0, 1.0));
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    cr.clip();
    let white = LinearGradient::new(rect.x, rect.y, rect.right(), rect.y);
    white.add_color_stop_rgb(0.0, 1.0, 1.0, 1.0);
    white.add_color_stop_rgb(1.0, hr, hg, hb);
    let _ = cr.set_source(&white);
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    let _ = cr.fill();
    let black = LinearGradient::new(rect.x, rect.y, rect.x, rect.bottom());
    black.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
    black.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
    let _ = cr.set_source(&black);
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    let _ = cr.fill();
    let _ = cr.restore();
    canvas.stroke_rounded_rect(rect, CornerRadii::uniform(3.0), hairline_paint(), 1.0);
}

fn paint_hue(canvas: &Canvas, rect: Rect) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    cr.clip();
    let gradient = LinearGradient::new(rect.x, rect.y, rect.x, rect.bottom());
    for (stop, hue) in [
        (0.0, 0.0),
        (1.0 / 6.0, 1.0 / 6.0),
        (2.0 / 6.0, 2.0 / 6.0),
        (3.0 / 6.0, 3.0 / 6.0),
        (4.0 / 6.0, 4.0 / 6.0),
        (5.0 / 6.0, 5.0 / 6.0),
        (1.0, 1.0),
    ] {
        let (r, g, b) = hex_to_rgb(&hsv_to_hex(hue, 1.0, 1.0));
        gradient.add_color_stop_rgb(stop, r, g, b);
    }
    let _ = cr.set_source(&gradient);
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    let _ = cr.fill();
    let _ = cr.restore();
    canvas.stroke_rounded_rect(rect, CornerRadii::uniform(3.0), hairline_paint(), 1.0);
}

fn draw_colour_dialog(canvas: &Canvas, dialog: &ColourDialog, layout: &ContentLayout, font: &str) {
    canvas.fill_rect(
        Rect::new(0.0, 0.0, dialog.width, dialog.height),
        panel_paint(),
    );
    canvas.fill_rect(
        Rect::new(0.0, 0.0, dialog.width, HEADER_HEIGHT),
        header_paint(),
    );
    canvas.fill_rect(
        Rect::new(0.0, HEADER_HEIGHT - 1.0, dialog.width, 1.0),
        hairline_paint(),
    );
    let mut heading = TextStyle::new(14.0, text_paint());
    heading.family = font.to_string();
    heading.weight = TextStyleWeight::SemiBold;
    let title = Rect::new(100.0, 8.0, (dialog.width - 200.0).max(40.0), 30.0);
    let _ = draw_text(canvas, title, "stroke colour", &heading, TextAlign::Center);
    let hovered_cancel = dialog.pressed == ColourHit::Cancel;
    let hovered_select = dialog.pressed == ColourHit::Select;
    button(
        canvas,
        layout.cancel,
        "Cancel",
        font,
        false,
        hovered_cancel,
        hovered_cancel,
    );
    button(
        canvas,
        layout.select,
        "Select",
        font,
        true,
        hovered_select,
        hovered_select,
    );

    paint_plane(canvas, layout.plane, dialog.hue);
    let marker = Rect::new(
        layout.plane.x + dialog.sat * layout.plane.width - 5.0,
        layout.plane.y + (1.0 - dialog.val) * layout.plane.height - 5.0,
        10.0,
        10.0,
    );
    canvas.stroke_circle(
        marker.x + 5.0,
        marker.y + 5.0,
        5.0,
        Paint::new(0.0, 0.0, 0.0, 0.75),
        2.5,
    );
    canvas.stroke_circle(
        marker.x + 5.0,
        marker.y + 5.0,
        4.0,
        Paint::new(1.0, 1.0, 1.0, 0.95),
        1.5,
    );

    paint_hue(canvas, layout.hue);
    let hue_y = layout.hue.y + dialog.hue * layout.hue.height;
    canvas.fill_rect(
        Rect::new(layout.hue.x - 2.0, hue_y - 1.5, layout.hue.width + 4.0, 3.0),
        Paint::new(1.0, 1.0, 1.0, 0.95),
    );

    let current = normalize_hex(dialog.input.text()).unwrap_or_else(|| dialog.initial.clone());
    paint_swatch(canvas, layout.preview, &current);
    canvas.stroke_rounded_rect(
        layout.preview,
        CornerRadii::uniform(5.0),
        hairline_paint(),
        1.0,
    );
    let mut preview_label = TextStyle::new(12.0, muted_paint());
    preview_label.family = font.to_string();
    let _ = draw_text(
        canvas,
        Rect::new(layout.preview.x, layout.preview.y + 52.0, 180.0, 18.0),
        &current,
        &preview_label,
        TextAlign::Left,
    );

    let colours = palette_colours();
    let cell = palette_cell(layout, 0);
    let rows = ((layout.palette.height + 4.0) / (cell.height + 4.0))
        .floor()
        .max(0.0) as usize;
    for (index, hex) in colours.iter().take(rows * 8).enumerate() {
        let rect = palette_cell(layout, index);
        paint_swatch(canvas, rect, hex);
        if hex.eq_ignore_ascii_case(&current) {
            canvas.stroke_rounded_rect(
                Rect::new(
                    rect.x - 1.0,
                    rect.y - 1.0,
                    rect.width + 2.0,
                    rect.height + 2.0,
                ),
                CornerRadii::uniform(6.0),
                text_paint(),
                2.0,
            );
        }
    }

    let mut label_style = TextStyle::new(13.0, muted_paint());
    label_style.family = font.to_string();
    let _ = draw_text(
        canvas,
        layout.hex_label,
        "Colour",
        &label_style,
        TextAlign::Left,
    );
    draw_input(
        canvas,
        layout.hex,
        &dialog.input,
        "#rrggbb",
        font,
        true,
        dialog.error.is_some(),
    );
    if let Some(error) = &dialog.error {
        let mut error_style = TextStyle::new(12.0, Paint::new(0.90, 0.33, 0.33, 1.0));
        error_style.family = font.to_string();
        let _ = draw_text(canvas, layout.error, error, &error_style, TextAlign::Left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_three_and_six_digit_hex_colours() {
        assert_eq!(normalize_hex("#ABC"), Some("#aabbcc".to_string()));
        assert_eq!(normalize_hex("12ab34"), Some("#12ab34".to_string()));
        assert_eq!(normalize_hex("#12ab3"), None);
        assert_eq!(normalize_hex("zzzzzz"), None);
    }

    #[test]
    fn hsv_round_trips_primary_colours() {
        for hex in [
            "#ff0000", "#00ff00", "#0000ff", "#123456", "#ffffff", "#000000",
        ] {
            let (r, g, b) = hex_to_rgb(hex);
            let (h, s, v) = rgb_to_hsv(r, g, b);
            let back = hsv_to_hex(h, s, v);
            let expected = normalize_hex(hex).unwrap();
            let (er, eg, eb) = hex_to_rgb(&expected);
            let (br, bg, bb) = hex_to_rgb(&back);
            assert!((er - br).abs() < 0.01);
            assert!((eg - bg).abs() < 0.01);
            assert!((eb - bb).abs() < 0.01);
        }
    }
}
