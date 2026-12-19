//! Save-as chooser and custom-colour dialogs for annotate windows.

use std::fs;
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_app::PointerKind;
use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle};
use tinshell_ui::card::{CARD_BTN_RADIUS, CardFrame, CardFrameSpec, parse_colour};
use tinshell_ui::{
    HeadlessSurface, Key, Modifiers, RenderTarget, TextAlign, TextInput, UiError, UiStyle,
    draw_text,
};
use tinshell_window::{WindowAppId, WindowIdentity, WindowSpec};

use crate::canvas::paint_swatch;
use crate::config::AnnotateConfig;
use crate::editor::EditorWindow;
use crate::export::export_path;
use crate::style::AnnotateStyle;

const SAVE_AS_WIDTH: f64 = 520.0;
const SAVE_AS_HEIGHT: f64 = 380.0;
const COLOUR_WIDTH: f64 = 340.0;
const COLOUR_HEIGHT: f64 = 210.0;
const ROW_HEIGHT: f64 = 22.0;
const DOUBLE_CLICK_MS: u64 = 400;
const PRIMARY_BUTTON: u32 = 0x110;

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

struct SaveEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColourHit {
    None,
    Cancel,
    Apply,
    Input,
}

struct SaveLayout {
    title: Rect,
    up: Rect,
    dir: Rect,
    list: Rect,
    name_label: Rect,
    name: Rect,
    cancel: Rect,
    save: Rect,
}

fn save_layout(width: f64, height: f64) -> SaveLayout {
    let pad = 16.0;
    let inner_width = (width - pad * 2.0).max(80.0);
    let title = Rect::new(pad, 12.0, inner_width, 22.0);
    let up = Rect::new(pad, 42.0, 44.0, 24.0);
    let dir = Rect::new(pad + 52.0, 42.0, (inner_width - 52.0).max(40.0), 24.0);
    let list = Rect::new(pad, 74.0, inner_width, (height - 74.0 - 84.0).max(40.0));
    let name_label = Rect::new(pad, height - 70.0, 44.0, 28.0);
    let name = Rect::new(
        pad + 48.0,
        height - 70.0,
        (inner_width - 48.0).max(40.0),
        28.0,
    );
    let cancel = Rect::new(width - pad - 160.0, height - 34.0, 76.0, 24.0);
    let save = Rect::new(width - pad - 76.0, height - 34.0, 76.0, 24.0);
    SaveLayout {
        title,
        up,
        dir,
        list,
        name_label,
        name,
        cancel,
        save,
    }
}

fn colour_layout(width: f64, height: f64) -> (Rect, Rect, Rect, Rect, Rect) {
    let pad = 16.0;
    let inner_width = (width - pad * 2.0).max(80.0);
    let title = Rect::new(pad, 12.0, inner_width, 22.0);
    let swatch = Rect::new(pad, 44.0, 44.0, 44.0);
    let input = Rect::new(pad + 56.0, 48.0, (inner_width - 56.0).max(40.0), 28.0);
    let cancel = Rect::new(width - pad - 160.0, height - 34.0, 76.0, 24.0);
    let apply = Rect::new(width - pad - 76.0, height - 34.0, 76.0, 24.0);
    (title, swatch, input, cancel, apply)
}

fn contains(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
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
            let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
            Some(SaveEntry { name, path, is_dir })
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

/// Modal save-as chooser for one editor window.
pub struct SaveAsDialog {
    pub editor_id: u64,
    frame: CardFrame,
    home: PathBuf,
    pub directory: PathBuf,
    pub name: TextInput,
    entries: Vec<SaveEntry>,
    pub selected: Option<usize>,
    pub list_focus: bool,
    pub scroll: usize,
    pub error: Option<String>,
    width: f64,
    height: f64,
    pressed: SaveHit,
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
            .unwrap_or_else(|| export_path(&image.path, &suffix));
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
            .min_size(320.0, 220.0),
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
            error: None,
            width: SAVE_AS_WIDTH,
            height: SAVE_AS_HEIGHT,
            pressed: SaveHit::None,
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
                    && self.entries.get(index).is_some_and(|entry| entry.is_dir)
                {
                    return self.activate_entry(index);
                }
                if self.list_focus
                    && let Some(index) = self.selected
                {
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
        if !self.list_focus && self.name.handle_key(&key, &modifiers) {
            self.error = None;
        }
        SaveAsAction::None
    }

    pub fn insert_text(&mut self, text: &str) {
        if self.list_focus {
            return;
        }
        for ch in text.chars() {
            if !ch.is_control() {
                self.name.insert_char(ch);
            }
        }
        self.error = None;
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
        SaveHit::None
    }

    pub fn handle_pointer(
        &mut self,
        kind: PointerKind,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> SaveAsAction {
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
                    }
                    _ => {}
                }
                SaveAsAction::None
            }
            PointerKind::Release(button) if button == PRIMARY_BUTTON => {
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
                let layout = save_layout(self.width, self.height);
                let visible = (layout.list.height / ROW_HEIGHT).floor().max(1.0) as usize;
                let step = if dy > 0.0 { 3 } else { -3 };
                let next = self.scroll as isize + step;
                self.scroll = next.max(0) as usize;
                self.clamp_scroll(visible);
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
        let y = layout.list.y + 2.0 + row as f64 * ROW_HEIGHT + ROW_HEIGHT / 2.0;
        if y > layout.list.y + layout.list.height {
            return None;
        }
        Some((layout.list.x + layout.list.width / 2.0, y))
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

    pub fn render(&self, scale: f64, config: &ConfigStore) -> Result<ImageSurface, UiError> {
        let style = AnnotateStyle::from_store(config);
        let layout = save_layout(self.width, self.height);
        let font = UiStyle::builtin().font_family;
        HeadlessSurface::render(
            RenderTarget::new(self.width, self.height, scale),
            |canvas| {
                draw_save_dialog(canvas, self, &layout, &style, &font);
            },
        )
    }
}

fn button(
    canvas: &Canvas,
    rect: Rect,
    label: &str,
    style: &AnnotateStyle,
    font: &str,
    primary: bool,
    pressed: bool,
) {
    let fill = if primary {
        style.accent
    } else if pressed {
        style.hover
    } else {
        Paint::from_rgb8(255, 255, 255, 0.08)
    };
    canvas.fill_rounded_rect(rect, CornerRadii::uniform(CARD_BTN_RADIUS), fill);
    let ink = if primary {
        Paint::from_rgb8(26, 26, 26, 1.0)
    } else {
        style.text
    };
    let mut text_style = TextStyle::new(13.0, ink);
    text_style.family = font.to_string();
    let _ = draw_text(canvas, rect, label, &text_style, TextAlign::Center);
}

fn draw_input(
    canvas: &Canvas,
    rect: Rect,
    input: &TextInput,
    placeholder: &str,
    style: &AnnotateStyle,
    font: &str,
    focused: bool,
) {
    canvas.fill_rounded_rect(
        rect,
        CornerRadii::uniform(6.0),
        Paint::from_rgb8(0, 0, 0, 0.25),
    );
    let border = if focused {
        style.accent
    } else {
        Paint::from_rgb8(255, 255, 255, 0.14)
    };
    canvas.stroke_rounded_rect(rect, CornerRadii::uniform(6.0), border, 1.0);
    let inner = Rect::new(rect.x + 8.0, rect.y, rect.width - 16.0, rect.height);
    let mut text_style = TextStyle::new(13.0, style.text);
    text_style.family = font.to_string();
    text_style.ellipsize = true;
    text_style.wrap_width = Some(inner.width.max(0.0));
    let text = if input.text().is_empty() {
        placeholder
    } else {
        input.text()
    };
    let colour = if input.text().is_empty() {
        Paint::from_rgb8(255, 255, 255, 0.45)
    } else {
        style.text
    };
    text_style.colour = colour;
    let _ = draw_text(canvas, inner, text, &text_style, TextAlign::Left);
}

fn draw_save_dialog(
    canvas: &Canvas,
    dialog: &SaveAsDialog,
    layout: &SaveLayout,
    style: &AnnotateStyle,
    font: &str,
) {
    canvas.fill_rect(
        Rect::new(0.0, 0.0, dialog.width, dialog.height),
        parse_colour("#0a0c11", 1.0).unwrap_or(style.card),
    );
    let mut heading = TextStyle::new(14.0, style.text);
    heading.family = font.to_string();
    let _ = draw_text(
        canvas,
        layout.title,
        dialog.frame.title(),
        &heading,
        TextAlign::Left,
    );
    button(
        canvas,
        layout.up,
        "Up",
        style,
        font,
        false,
        dialog.pressed == SaveHit::Up,
    );
    let mut dir_style = TextStyle::new(12.0, style.text.with_alpha(0.7));
    dir_style.family = font.to_string();
    dir_style.ellipsize = true;
    dir_style.wrap_width = Some(layout.dir.width.max(0.0));
    let _ = draw_text(
        canvas,
        layout.dir,
        &dialog.directory.to_string_lossy(),
        &dir_style,
        TextAlign::Left,
    );
    canvas.fill_rounded_rect(
        layout.list,
        CornerRadii::uniform(6.0),
        Paint::from_rgb8(0, 0, 0, 0.22),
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
            layout.list.width - 4.0,
            ROW_HEIGHT,
        );
        if dialog.selected == Some(index) {
            canvas.fill_rounded_rect(rect, CornerRadii::uniform(4.0), style.selection);
        }
        let label = if entry.is_dir {
            format!("{}/", entry.name)
        } else {
            entry.name.clone()
        };
        let mut row_style = TextStyle::new(13.0, style.text);
        row_style.family = font.to_string();
        row_style.ellipsize = true;
        row_style.wrap_width = Some((rect.width - 16.0).max(0.0));
        let inner = Rect::new(rect.x + 8.0, rect.y, rect.width - 16.0, rect.height);
        let _ = draw_text(canvas, inner, &label, &row_style, TextAlign::Left);
    }
    if dialog.entries.is_empty() {
        let mut empty_style = TextStyle::new(13.0, style.text.with_alpha(0.45));
        empty_style.family = font.to_string();
        let inner = Rect::new(
            layout.list.x + 10.0,
            layout.list.y + 8.0,
            layout.list.width - 20.0,
            20.0,
        );
        let _ = draw_text(canvas, inner, "(empty)", &empty_style, TextAlign::Left);
    }
    let mut label_style = TextStyle::new(13.0, style.text.with_alpha(0.7));
    label_style.family = font.to_string();
    let _ = draw_text(
        canvas,
        layout.name_label,
        "Name",
        &label_style,
        TextAlign::Left,
    );
    draw_input(
        canvas,
        layout.name,
        &dialog.name,
        "file name",
        style,
        font,
        !dialog.list_focus,
    );
    if let Some(error) = &dialog.error {
        let mut error_style = TextStyle::new(12.0, Paint::from_rgb8(255, 110, 110, 1.0));
        error_style.family = font.to_string();
        let inner = Rect::new(layout.list.x, layout.name.y - 18.0, layout.list.width, 16.0);
        let _ = draw_text(canvas, inner, error, &error_style, TextAlign::Left);
    }
    button(
        canvas,
        layout.cancel,
        "Cancel",
        style,
        font,
        false,
        dialog.pressed == SaveHit::Cancel,
    );
    button(
        canvas,
        layout.save,
        "Save",
        style,
        font,
        true,
        dialog.pressed == SaveHit::Save,
    );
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
            .min_size(260.0, 180.0),
        );
        let mut dialog = Self {
            editor_id: editor.id,
            frame,
            input: TextInput::with_text(editor.colour.clone()),
            initial: editor.colour.clone(),
            error: None,
            width: COLOUR_WIDTH,
            height: COLOUR_HEIGHT,
            pressed: ColourHit::None,
        };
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

    pub fn button_points(&self) -> (f64, f64, f64, f64, f64, f64) {
        let (_title, _swatch, input, cancel, apply) = colour_layout(self.width, self.height);
        (
            apply.x + apply.width / 2.0,
            apply.y + apply.height / 2.0,
            cancel.x + cancel.width / 2.0,
            cancel.y + cancel.height / 2.0,
            input.x + input.width / 2.0,
            input.y + input.height / 2.0,
        )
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
                if modifiers.ctrl && matches!(key, Key::Character('a') | Key::Character('A')) {
                    self.input.select_all();
                    return ColourAction::None;
                }
                if self.input.handle_key(&key, &modifiers) {
                    self.error = None;
                }
                ColourAction::None
            }
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        for ch in text.chars() {
            if !ch.is_control() {
                self.input.insert_char(ch);
            }
        }
        self.error = None;
    }

    fn hit(&self, x: f64, y: f64) -> ColourHit {
        let (_title, _swatch, input, cancel, apply) = colour_layout(self.width, self.height);
        if contains(cancel, x, y) {
            return ColourHit::Cancel;
        }
        if contains(apply, x, y) {
            return ColourHit::Apply;
        }
        if contains(input, x, y) {
            return ColourHit::Input;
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
                self.pressed = self.hit(x, y);
                ColourAction::None
            }
            PointerKind::Release(button) if button == PRIMARY_BUTTON => {
                let hit = self.hit(x, y);
                let pressed = self.pressed;
                self.pressed = ColourHit::None;
                if hit != pressed {
                    return ColourAction::None;
                }
                match hit {
                    ColourHit::Cancel => ColourAction::Cancel,
                    ColourHit::Apply => self.accept(),
                    _ => ColourAction::None,
                }
            }
            _ => ColourAction::None,
        }
    }

    pub fn render(&self, scale: f64, config: &ConfigStore) -> Result<ImageSurface, UiError> {
        let style = AnnotateStyle::from_store(config);
        let font = UiStyle::builtin().font_family;
        HeadlessSurface::render(
            RenderTarget::new(self.width, self.height, scale),
            |canvas| {
                draw_colour_dialog(canvas, self, &style, &font);
            },
        )
    }
}

fn draw_colour_dialog(canvas: &Canvas, dialog: &ColourDialog, style: &AnnotateStyle, font: &str) {
    let (title, swatch, input, cancel, apply) = colour_layout(dialog.width, dialog.height);
    canvas.fill_rect(
        Rect::new(0.0, 0.0, dialog.width, dialog.height),
        parse_colour("#0a0c11", 1.0).unwrap_or(style.card),
    );
    let mut heading = TextStyle::new(14.0, style.text);
    heading.family = font.to_string();
    let _ = draw_text(canvas, title, "stroke colour", &heading, TextAlign::Left);
    let preview = normalize_hex(dialog.input.text()).unwrap_or_else(|| dialog.initial.clone());
    paint_swatch(canvas, swatch, &preview);
    canvas.stroke_rounded_rect(
        swatch,
        CornerRadii::uniform(5.0),
        Paint::from_rgb8(255, 255, 255, 0.25),
        1.0,
    );
    draw_input(canvas, input, &dialog.input, "#rrggbb", style, font, true);
    if let Some(error) = &dialog.error {
        let mut error_style = TextStyle::new(12.0, Paint::from_rgb8(255, 110, 110, 1.0));
        error_style.family = font.to_string();
        let inner = Rect::new(
            16.0,
            input.y + input.height + 8.0,
            dialog.width - 32.0,
            16.0,
        );
        let _ = draw_text(canvas, inner, error, &error_style, TextAlign::Left);
    }
    button(
        canvas,
        cancel,
        "Cancel",
        style,
        font,
        false,
        dialog.pressed == ColourHit::Cancel,
    );
    button(
        canvas,
        apply,
        "Apply",
        style,
        font,
        true,
        dialog.pressed == ColourHit::Apply,
    );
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
}
