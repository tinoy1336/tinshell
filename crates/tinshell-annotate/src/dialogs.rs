//! Custom colour chooser dialog for annotate.
//!
//! Save-as and open-image requests go through the XDG portal FileChooser so
//! the Annotate chooser matches Files and the other card apps.

use cairo::{ImageSurface, LinearGradient};
use tinshell_app::PointerKind;
use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::card::{CardFrame, CardFrameSpec};
use tinshell_ui::{
    HeadlessSurface, Key, Modifiers, RenderTarget, TextAlign, TextInput, UiError, UiStyle,
    draw_text,
};
use tinshell_window::{WindowAppId, WindowIdentity, WindowSpec};

use crate::canvas::{paint_circle_ring, paint_round_glow, paint_swatch};
use crate::editor::EditorWindow;
use crate::style::AnnotateStyle;

const COLOUR_WIDTH: f64 = 620.0;
const COLOUR_HEIGHT: f64 = 420.0;
const HEADER_HEIGHT: f64 = 46.0;
const PRIMARY_BUTTON: u32 = 0x110;
const PANEL_BG: (f64, f64, f64) = (36.0 / 255.0, 36.0 / 255.0, 36.0 / 255.0);
const HEADER_BG: (f64, f64, f64) = (45.0 / 255.0, 45.0 / 255.0, 45.0 / 255.0);
const FIELD_BG: (f64, f64, f64) = (30.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0);
const TEXT: (f64, f64, f64) = (1.0, 1.0, 1.0);
const MUTED: (f64, f64, f64) = (0.62, 0.62, 0.62);
const ACCENT: (f64, f64, f64) = (53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0);
const HAIRLINE: f64 = 0.12;

/// Result of one colour dialog interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColourAction {
    None,
    Cancel,
    Pick(String),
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
    paint_round_glow(canvas, layout.preview, Paint::from_rgb8(53, 132, 228, 0.8));
    paint_swatch(canvas, layout.preview, &current);
    paint_circle_ring(canvas, layout.preview, 1.5, hairline_paint());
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
            paint_round_glow(canvas, rect, Paint::from_rgb8(53, 132, 228, 0.85));
            paint_circle_ring(canvas, rect, 2.0, text_paint());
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
