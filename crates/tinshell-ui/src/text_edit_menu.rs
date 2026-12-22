//! GTK-style text edit context menu shared by note and prompt entries.

use std::io::Write;
use std::process::{Command, Stdio};

use tinshell_draw::{Canvas, CornerRadii, Paint, Point, Rect, TextStyle};

use crate::input::PointerButton;
use crate::text::{TextAlign, draw_text, measure_text};

/// A menu entry that edits editable text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextEditCommand {
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
}

impl TextEditCommand {
    pub const ALL: [Self; 5] = [
        Self::Cut,
        Self::Copy,
        Self::Paste,
        Self::Delete,
        Self::SelectAll,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::Delete => "Delete",
            Self::SelectAll => "Select All",
        }
    }
}

/// Enabled state for each menu command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct TextEditCapabilities {
    pub can_cut: bool,
    pub can_copy: bool,
    pub can_paste: bool,
    pub can_delete: bool,
    pub can_select_all: bool,
}

impl TextEditCapabilities {
    /// Capabilities from text state; clipboard text availability gates Paste.
    pub fn from_text(has_selection: bool, has_text: bool, editable: bool, can_paste: bool) -> Self {
        Self {
            can_cut: editable && has_selection,
            can_copy: has_selection,
            can_paste: editable && can_paste,
            can_delete: editable && has_selection,
            can_select_all: has_text,
        }
    }

    pub fn enabled(&self, command: TextEditCommand) -> bool {
        match command {
            TextEditCommand::Cut => self.can_cut,
            TextEditCommand::Copy => self.can_copy,
            TextEditCommand::Paste => self.can_paste,
            TextEditCommand::Delete => self.can_delete,
            TextEditCommand::SelectAll => self.can_select_all,
        }
    }
}

/// Theme values matching the GTK popover menu CSS of the owning app.
#[derive(Debug, Clone, PartialEq)]
pub struct TextEditMenuTheme {
    pub panel: Paint,
    pub ink: Paint,
    pub ink_disabled: Paint,
    pub hover: Paint,
    pub separator: Paint,
    pub radius: f64,
    pub item_radius: f64,
    pub padding: f64,
    pub item_pad_x: f64,
    pub item_pad_y: f64,
    pub item_margin_x: f64,
    pub item_margin_y: f64,
    pub sep_margin_x: f64,
    pub sep_margin_y: f64,
    pub font_family: String,
    pub font_size: f64,
    pub blur: f64,
}

impl Default for TextEditMenuTheme {
    fn default() -> Self {
        Self {
            panel: Paint::from_rgb8(10, 12, 17, 0.5),
            ink: Paint::from_rgb8(230, 230, 230, 1.0),
            ink_disabled: Paint::from_rgb8(166, 166, 166, 0.55),
            hover: Paint::from_rgb8(255, 255, 255, 0.06),
            separator: Paint::from_rgb8(255, 255, 255, 0.06),
            radius: 14.0,
            item_radius: 8.0,
            padding: 6.0,
            item_pad_x: 14.0,
            item_pad_y: 6.0,
            item_margin_x: 4.0,
            item_margin_y: 2.0,
            sep_margin_x: 12.0,
            sep_margin_y: 4.0,
            font_family: "JetBrainsMono Nerd Font".to_string(),
            font_size: 12.0,
            blur: 20.0,
        }
    }
}

/// Open menu state before resolving geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct TextEditMenuState {
    pub anchor: Point,
    pub capabilities: TextEditCapabilities,
    pub hovered: Option<TextEditCommand>,
    pub pressed: Option<TextEditCommand>,
}

impl TextEditMenuState {
    pub fn new(anchor: Point, capabilities: TextEditCapabilities) -> Self {
        Self {
            anchor,
            capabilities,
            hovered: None,
            pressed: None,
        }
    }
}

/// Row geometry for one menu row.
#[derive(Debug, Clone, PartialEq)]
pub enum TextEditRowKind {
    Command(TextEditCommand),
    Separator,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextEditRow {
    pub kind: TextEditRowKind,
    pub hit: Rect,
    pub fill: Rect,
    pub enabled: bool,
}

/// Popover arrow pointing at the context click.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextEditArrow {
    pub x: f64,
    pub below: bool,
}

/// Resolved popover geometry for one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct TextEditMenu {
    pub rect: Rect,
    pub arrow: TextEditArrow,
    pub rows: Vec<TextEditRow>,
    pub theme: TextEditMenuTheme,
    pub hovered: Option<TextEditCommand>,
    pub pressed: Option<TextEditCommand>,
}

const ARROW_HALF: f64 = 6.0;
const ARROW_HEIGHT: f64 = 6.0;
const ANCHOR_GAP: f64 = 4.0;
const SEPARATOR_HEIGHT: f64 = 1.0;

fn measure_canvas<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("measurement surface");
    let canvas = Canvas::new(&cr);
    let output = draw(&canvas);
    drop(cr);
    drop(surface);
    output
}

fn label_style(theme: &TextEditMenuTheme, colour: Paint) -> TextStyle {
    let mut style = TextStyle::new(theme.font_size, colour);
    style.family = theme.font_family.clone();
    style
}

impl TextEditMenu {
    /// Resolve menu placement inside `bounds` for a context anchor point.
    pub fn layout(state: &TextEditMenuState, bounds: Rect, theme: TextEditMenuTheme) -> Self {
        // GTK's label line box is one pixel shorter than Pango's ceil height
        // at the body size, which sets the 28 px modelbutton box.
        let line_height = (measure_canvas(|canvas| {
            TextEditCommand::ALL
                .iter()
                .map(|command| {
                    let style = label_style(&theme, theme.ink);
                    measure_text(canvas, command.label(), &style).logical_height
                })
                .fold(theme.font_size, f64::max)
                .max(theme.font_size)
        })
        .ceil()
            - 1.0)
            .max(theme.font_size);
        let max_label = measure_canvas(|canvas| {
            TextEditCommand::ALL
                .iter()
                .map(|command| {
                    let style = label_style(&theme, theme.ink);
                    measure_text(canvas, command.label(), &style).logical_width
                })
                .fold(0.0, f64::max)
        })
        .ceil();
        let item_height = line_height + 2.0 * theme.item_pad_y;
        let item_advance = item_height + 2.0 * theme.item_margin_y;
        let sep_advance = SEPARATOR_HEIGHT + 2.0 * theme.sep_margin_y;
        // The popover node keeps its own 6 px padding outside the contents
        // rule, so the visible panel takes two theme paddings on each side.
        let panel_padding = theme.padding * 2.0;
        let panel_width =
            panel_padding * 2.0 + theme.item_margin_x * 2.0 + max_label + 2.0 * theme.item_pad_x;
        let mut content_height = panel_padding * 2.0;
        for command in TextEditCommand::ALL {
            content_height += item_advance;
            if command == TextEditCommand::Delete {
                content_height += sep_advance;
            }
        }
        let below_y = state.anchor.y + ANCHOR_GAP + ARROW_HEIGHT;
        let above_y = state.anchor.y - ANCHOR_GAP - ARROW_HEIGHT - content_height;
        let below_fits = below_y + content_height <= bounds.bottom();
        let above_fits = above_y >= bounds.y;
        let below = below_fits || !above_fits;
        let raw_y = if below { below_y } else { above_y };
        let x =
            (state.anchor.x - 12.0).clamp(bounds.x, (bounds.right() - panel_width).max(bounds.x));
        let y = raw_y.clamp(bounds.y, (bounds.bottom() - content_height).max(bounds.y));
        let rect = Rect::new(x, y, panel_width, content_height);
        let arrow_x = state.anchor.x.clamp(
            rect.x + theme.radius.min(rect.width / 2.0),
            rect.right() - theme.radius.min(rect.width / 2.0),
        );
        let mut rows = Vec::new();
        let mut cursor_y = rect.y + panel_padding;
        for command in TextEditCommand::ALL {
            if command == TextEditCommand::SelectAll {
                rows.push(TextEditRow {
                    kind: TextEditRowKind::Separator,
                    hit: Rect::new(
                        rect.x + theme.sep_margin_x,
                        cursor_y + theme.sep_margin_y,
                        (rect.width - 2.0 * theme.sep_margin_x).max(0.0),
                        SEPARATOR_HEIGHT,
                    ),
                    fill: Rect::new(0.0, 0.0, 0.0, 0.0),
                    enabled: false,
                });
                cursor_y += sep_advance;
            }
            let fill = Rect::new(
                rect.x + panel_padding + theme.item_margin_x,
                cursor_y + theme.item_margin_y,
                (rect.width - 2.0 * (panel_padding + theme.item_margin_x)).max(0.0),
                item_height,
            );
            let hit = Rect::new(
                rect.x + panel_padding,
                cursor_y,
                rect.width - 2.0 * panel_padding,
                item_advance,
            );
            rows.push(TextEditRow {
                kind: TextEditRowKind::Command(command),
                hit,
                fill,
                enabled: state.capabilities.enabled(command),
            });
            cursor_y += item_advance;
        }
        Self {
            rect,
            arrow: TextEditArrow { x: arrow_x, below },
            rows,
            theme,
            hovered: state.hovered,
            pressed: state.pressed,
        }
    }

    /// True when `point` lies in the panel or its arrow.
    pub fn contains(&self, point: Point) -> bool {
        let in_panel = point.x >= self.rect.x
            && point.x < self.rect.right()
            && point.y >= self.rect.y
            && point.y < self.rect.bottom();
        if in_panel {
            return true;
        }
        let arrow_y = if self.arrow.below {
            self.rect.y - ARROW_HEIGHT
        } else {
            self.rect.bottom()
        };
        point.y >= arrow_y
            && point.y <= arrow_y + ARROW_HEIGHT
            && (point.x - self.arrow.x).abs() <= ARROW_HALF
    }

    /// Enabled command under `point`.
    pub fn command_at(&self, point: Point) -> Option<TextEditCommand> {
        if !self.contains(point) {
            return None;
        }
        self.rows.iter().find_map(|row| {
            if let TextEditRowKind::Command(command) = row.kind
                && row.enabled
                && point.x >= row.hit.x
                && point.x < row.hit.right()
                && point.y >= row.hit.y
                && point.y < row.hit.bottom()
            {
                Some(command)
            } else {
                None
            }
        })
    }

    /// True when `point` falls on any command row, enabled or disabled.
    pub fn row_at(&self, point: Point) -> Option<TextEditCommand> {
        if !self.contains(point) {
            return None;
        }
        self.rows.iter().find_map(|row| {
            let TextEditRowKind::Command(command) = row.kind else {
                return None;
            };
            (point.x >= row.hit.x
                && point.x < row.hit.right()
                && point.y >= row.hit.y
                && point.y < row.hit.bottom())
            .then_some(command)
        })
    }

    /// Paint the popover panel, arrow, rows and separator.
    pub fn draw(&self, canvas: &Canvas) {
        let theme = &self.theme;
        let cr = canvas.context();
        let _ = cr.save();
        cr.set_source_rgba(theme.panel.r, theme.panel.g, theme.panel.b, theme.panel.a);
        cr.new_path();
        if self.arrow.below {
            cr.move_to(self.arrow.x - ARROW_HALF, self.rect.y);
            cr.line_to(self.arrow.x + ARROW_HALF, self.rect.y);
            cr.line_to(self.arrow.x, self.rect.y - ARROW_HEIGHT);
        } else {
            cr.move_to(self.arrow.x - ARROW_HALF, self.rect.bottom());
            cr.line_to(self.arrow.x + ARROW_HALF, self.rect.bottom());
            cr.line_to(self.arrow.x, self.rect.bottom() + ARROW_HEIGHT);
        }
        cr.close_path();
        let _ = cr.fill();
        let _ = cr.restore();
        canvas.fill_rounded_rect(self.rect, CornerRadii::uniform(theme.radius), theme.panel);
        for row in &self.rows {
            match row.kind {
                TextEditRowKind::Separator => {
                    canvas.fill_rect(row.hit, theme.separator);
                }
                TextEditRowKind::Command(command) => {
                    let hovered = row.enabled
                        && (self.hovered == Some(command) || self.pressed == Some(command));
                    if hovered {
                        canvas.fill_rounded_rect(
                            row.fill,
                            CornerRadii::uniform(theme.item_radius),
                            theme.hover,
                        );
                    }
                    let colour = if row.enabled {
                        theme.ink
                    } else {
                        theme.ink_disabled
                    };
                    let style = label_style(theme, colour);
                    let text_rect = Rect::new(
                        row.fill.x + theme.item_pad_x,
                        row.fill.y,
                        (row.fill.width - 2.0 * theme.item_pad_x).max(0.0),
                        row.fill.height,
                    );
                    let _ = draw_text(canvas, text_rect, command.label(), &style, TextAlign::Left);
                }
            }
        }
    }
}

/// Text clipboard boundary used by the edit menu actions.
pub trait TextClipboard {
    fn read_text(&mut self) -> Option<String>;
    fn write_text(&mut self, text: &str);
}

/// System clipboard backed by bounded wl-paste and detached wl-copy.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemTextClipboard;

impl TextClipboard for SystemTextClipboard {
    fn read_text(&mut self) -> Option<String> {
        let output = Command::new("timeout")
            .args(["1", "wl-paste", "--no-newline"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn write_text(&mut self, text: &str) {
        let mut child = match Command::new("wl-copy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => return,
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// Primary button value used by window pointer events for the left button.
pub const PRIMARY_POINTER_BUTTON: u32 = 0x110;
/// Secondary button value used by window pointer events for the right button.
pub const SECONDARY_POINTER_BUTTON: u32 = 0x111;

/// True when a window pointer event carries the secondary button.
pub fn is_secondary_button(button: u32) -> bool {
    button == SECONDARY_POINTER_BUTTON || button == 3
}

/// True when a shared pointer button is the secondary button.
pub fn is_secondary(button: PointerButton) -> bool {
    button == PointerButton::Right
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps() -> TextEditCapabilities {
        TextEditCapabilities::from_text(true, true, true, true)
    }

    #[test]
    fn menu_contains_five_commands_and_one_separator_with_enabled_gating() {
        let theme = TextEditMenuTheme::default();
        let state = TextEditMenuState::new(
            Point::new(80.0, 60.0),
            TextEditCapabilities::from_text(false, true, true, false),
        );
        let menu = TextEditMenu::layout(&state, Rect::new(0.0, 0.0, 250.0, 250.0), theme);
        let commands: Vec<_> = menu
            .rows
            .iter()
            .filter_map(|row| match row.kind {
                TextEditRowKind::Command(command) => Some(command),
                TextEditRowKind::Separator => None,
            })
            .collect();
        assert_eq!(commands, TextEditCommand::ALL);
        assert_eq!(menu.rows.len(), 6);
        assert!(matches!(menu.rows[4].kind, TextEditRowKind::Separator));
        assert!(!menu.rows[0].enabled);
        assert!(!menu.rows[1].enabled);
        assert!(!menu.rows[2].enabled);
        assert!(!menu.rows[3].enabled);
        assert!(menu.rows[5].enabled);
    }

    #[test]
    fn hit_test_maps_rows_and_repositions_above_near_bottom_edge() {
        let theme = TextEditMenuTheme::default();
        let bounds = Rect::new(0.0, 0.0, 250.0, 200.0);
        let state = TextEditMenuState::new(Point::new(80.0, 60.0), caps());
        let menu = TextEditMenu::layout(&state, bounds, theme.clone());
        let row = &menu.rows[1];
        let point = Point::new(row.hit.x + 4.0, row.hit.y + row.hit.height / 2.0);
        assert_eq!(menu.command_at(point), Some(TextEditCommand::Copy));
        assert!(menu.contains(point));
        let tall_bounds = Rect::new(0.0, 0.0, 250.0, 320.0);
        let low = TextEditMenuState::new(Point::new(80.0, 300.0), caps());
        let above = TextEditMenu::layout(&low, tall_bounds, theme);
        assert!(!above.arrow.below);
        assert!(above.rect.bottom() < 300.0);
    }

    #[test]
    fn render_changes_with_hover_and_deterministic_bytes() {
        let theme = TextEditMenuTheme::default();
        let mut state = TextEditMenuState::new(Point::new(80.0, 60.0), caps());
        let bounds = Rect::new(0.0, 0.0, 250.0, 250.0);
        let mut first = Vec::new();
        crate::HeadlessSurface::render_png(crate::RenderTarget::new(250.0, 250.0, 1.0), |canvas| {
            TextEditMenu::layout(&state, bounds, theme.clone()).draw(canvas);
        })
        .map(|png| first = png)
        .unwrap();
        state.hovered = Some(TextEditCommand::Copy);
        let mut hovered = Vec::new();
        crate::HeadlessSurface::render_png(crate::RenderTarget::new(250.0, 250.0, 1.0), |canvas| {
            TextEditMenu::layout(&state, bounds, theme).draw(canvas);
        })
        .map(|png| hovered = png)
        .unwrap();
        assert_ne!(first, hovered);
        assert_eq!(
            hovered,
            crate::HeadlessSurface::render_png(
                crate::RenderTarget::new(250.0, 250.0, 1.0),
                |canvas| {
                    TextEditMenu::layout(&state, bounds, TextEditMenuTheme::default()).draw(canvas);
                },
            )
            .unwrap()
        );
    }
}
