//! Shared frosted context menu state, layout and paint for note editors.

use tinshell_draw::{Canvas, Paint, Point, Rect, TextStyleWeight};
use tinshell_ui::glow::{HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR, draw_text_glow};
use tinshell_ui::popup_surface::{
    PopupFade, PopupFadePhase, PopupSurfaceCache, frosted_menu_spec, paint_frosted_popup,
};
use tinshell_ui::row::{RowState, draw_row};
use tinshell_ui::text::{measure_canvas, measure_text, style_text};
use tinshell_ui::{Menu, MenuItem, TextEditCapabilities, TextEditCommand, UiStyle};

use crate::style::NotesStyle;

/// Frame interval used while a context menu fades in or out.
const FADE_FRAME_MS: u64 = 16;

/// Open context menu state before resolving window geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteContextMenu {
    pub anchor: Point,
    pub capabilities: TextEditCapabilities,
    pub hovered: Option<TextEditCommand>,
    pub pressed: Option<TextEditCommand>,
    pub fade: PopupFade,
}

impl NoteContextMenu {
    pub fn new(anchor: Point, capabilities: TextEditCapabilities, now_ms: u64) -> Self {
        Self {
            anchor,
            capabilities,
            hovered: None,
            pressed: None,
            fade: PopupFade::opening(now_ms),
        }
    }

    /// True while the menu accepts pointer and keyboard input.
    pub fn is_interactive(&self) -> bool {
        matches!(
            self.fade.phase,
            PopupFadePhase::Opening | PopupFadePhase::Open
        )
    }

    pub fn is_closed(&self) -> bool {
        self.fade.phase == PopupFadePhase::Closed
    }

    pub fn opacity(&self, now_ms: u64) -> f64 {
        self.fade.opacity(now_ms)
    }

    /// Begin the closing fade; input clears immediately.
    pub fn dismiss(&mut self, now_ms: u64) {
        if matches!(
            self.fade.phase,
            PopupFadePhase::Opening | PopupFadePhase::Open
        ) {
            self.fade = PopupFade::closing(now_ms);
        }
        self.hovered = None;
        self.pressed = None;
    }

    pub fn tick(&mut self, now_ms: u64) -> bool {
        self.fade.tick(now_ms)
    }

    /// Next frame deadline while the open or closing fade is active.
    pub fn deadline(&self, now_ms: u64) -> Option<u64> {
        let end = self.fade.next_deadline_ms(now_ms)?;
        Some(now_ms.saturating_add(FADE_FRAME_MS).min(end))
    }

    pub fn layout(&self, bounds: Rect, style: &NotesStyle) -> NoteContextMenuLayout {
        let ui = menu_style(style);
        let label_width = measure_canvas(|canvas| {
            TextEditCommand::ALL
                .iter()
                .map(|command| {
                    let text_style = style_text(&ui, ui.body_size, ui.ink, TextStyleWeight::Normal);
                    measure_text(canvas, command.label(), &text_style)
                        .logical_width
                        .ceil()
                })
                .fold(0.0, f64::max)
        });
        let width = Menu::width_for(&ui, label_width);
        let items = TextEditCommand::ALL
            .iter()
            .map(|command| {
                MenuItem::new(command.label()).enabled(self.capabilities.enabled(*command))
            })
            .collect();
        let anchor = Rect::new(self.anchor.x, self.anchor.y, 0.0, 0.0);
        let mut menu = Menu::anchored(anchor, width, items, bounds, &ui);
        menu.hovered = self.hovered.and_then(|command| {
            TextEditCommand::ALL
                .iter()
                .position(|item| *item == command)
        });
        menu.active = self.pressed.and_then(|command| {
            TextEditCommand::ALL
                .iter()
                .position(|item| *item == command)
        });
        NoteContextMenuLayout { menu }
    }
}

/// Resolved context menu geometry for one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteContextMenuLayout {
    pub menu: Menu,
}

impl NoteContextMenuLayout {
    pub fn rect(&self) -> Rect {
        self.menu.rect
    }

    pub fn contains(&self, point: Point) -> bool {
        let rect = self.menu.rect;
        point.x >= rect.x && point.x < rect.right() && point.y >= rect.y && point.y < rect.bottom()
    }

    /// Enabled command under `point`.
    pub fn command_at(&self, point: Point) -> Option<TextEditCommand> {
        let command = self.row_at(point)?.0;
        self.command_enabled(command).then_some(command)
    }

    /// Command row under `point`, enabled or disabled.
    pub fn row_at(&self, point: Point) -> Option<(TextEditCommand, bool)> {
        if !self.contains(point) {
            return None;
        }
        let index = self.menu.hit_index(point)?;
        let command = *TextEditCommand::ALL.get(index)?;
        Some((command, self.command_enabled(command)))
    }

    pub fn command_enabled(&self, command: TextEditCommand) -> bool {
        self.command_index(command)
            .and_then(|index| self.menu.items.get(index))
            .is_some_and(|item| item.item.enabled)
    }

    pub fn item_rect(&self, command: TextEditCommand) -> Option<Rect> {
        let index = self.command_index(command)?;
        (index < self.menu.items.len()).then(|| self.menu.item_rect(index))
    }

    pub fn enabled_commands(&self) -> Vec<TextEditCommand> {
        TextEditCommand::ALL
            .into_iter()
            .filter(|command| self.command_enabled(*command))
            .collect()
    }

    fn command_index(&self, command: TextEditCommand) -> Option<usize> {
        TextEditCommand::ALL
            .iter()
            .position(|item| *item == command)
    }

    /// Paint the frosted surface, row glow and menu labels at `opacity`.
    pub fn paint(
        &self,
        canvas: &Canvas,
        style: &NotesStyle,
        opacity: f64,
        cache: &mut Option<PopupSurfaceCache>,
        key: u64,
    ) {
        let ui = menu_style(style);
        let spec = frosted_menu_spec(&ui, style.card);
        paint_frosted_popup(
            canvas,
            self.menu.rect,
            &spec,
            key,
            cache,
            opacity,
            |group| {
                let cr = group.context();
                let _ = cr.save();
                group.rounded_rect_path(
                    self.menu.rect,
                    tinshell_draw::CornerRadii::uniform(spec.radius),
                );
                cr.clip();
                for (index, item) in self.menu.items.iter().enumerate() {
                    let row = self.menu.item_rect(index);
                    let hovered = item.item.enabled
                        && (self.menu.hovered == Some(index) || self.menu.active == Some(index));
                    if hovered {
                        let text_style = style_text(
                            &ui,
                            ui.body_size,
                            HOVER_GLOW_COLOUR,
                            TextStyleWeight::Normal,
                        );
                        let layout = group.pango_layout(&item.item.label, &text_style);
                        let metrics = group.layout_metrics(&layout);
                        let x = row.x + ui.row_padding.1;
                        let y = row.y + (row.height - metrics.ink_height) / 2.0;
                        let _ = cr.save();
                        cr.rectangle(row.x, row.y, row.width.max(0.0), row.height.max(0.0));
                        cr.clip();
                        draw_text_glow(
                            group,
                            &layout,
                            x,
                            y,
                            &metrics,
                            HOVER_GLOW_COLOUR,
                            HOVER_GLOW_BLUR,
                        );
                        let _ = cr.restore();
                    }
                    draw_row(group, &ui, row, &item.item, RowState::default());
                }
                let _ = cr.restore();
            },
        );
    }
}

fn menu_style(style: &NotesStyle) -> UiStyle {
    let mut ui = UiStyle::builtin();
    ui.font_family = style.font_family.clone();
    ui.body_size = 12.0;
    ui.panel = style.card;
    ui.ink = style.text;
    ui.ink_faint = style.text.with_alpha(0.55);
    ui.hover = Paint::new(0.0, 0.0, 0.0, 0.0);
    ui.row_height = 32.0;
    ui.row_radius = 8.0;
    ui.row_padding = (6.0, 12.0);
    ui
}
