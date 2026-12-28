//! Editor window geometry, tool palette data and hit regions.

use tinshell_draw::{Point, Rect};
use tinshell_ui::chrome as shared_header;
use tinshell_ui::{HitMap, HitRegion, WidgetId};

use crate::tools::ToolMode;

/// Minimum card window width.
pub const CARD_MIN_WIDTH: f64 = 520.0;
/// Minimum card window height.
pub const CARD_MIN_HEIGHT: f64 = 360.0;
/// Header bar height with its hairline.
pub const HEADER_HEIGHT: f64 = shared_header::HEADER_HEIGHT;
/// Header hairline y.
pub const HEADER_HAIRLINE_Y: f64 = HEADER_HEIGHT - 1.0;

/// Status bar height.
pub const STATUS_HEIGHT: f64 = shared_header::STATUS_HEIGHT;
/// Status bar top padding.
pub const STATUS_PAD_TOP: f64 = shared_header::STATUS_PAD_TOP;
/// Status bar bottom padding.
pub const STATUS_PAD_BOTTOM: f64 = 6.0;
/// Status bar side padding.
pub const STATUS_PAD_SIDE: f64 = shared_header::STATUS_PAD_SIDE;
/// Status bar font size.
pub const STATUS_FONT_SIZE: f64 = shared_header::STATUS_FONT_SIZE;

/// Popover content width (six 18px chips with 4px gaps, room for Custom…).
pub const POPOVER_WIDTH: f64 = 140.0;
/// Popover content padding.
pub const POPOVER_PAD: f64 = 6.0;
/// Popover border width.
pub const POPOVER_BORDER: f64 = 1.0;
/// Popover panel radius.
pub const POPOVER_RADIUS: f64 = 14.0;
/// Gap between anchor and popover body.
pub const POPOVER_ARROW: f64 = 6.0;
/// Swatch chip box size.
pub const CHIP_BOX: f64 = 18.0;
/// Swatch ink size inside a chip.
pub const CHIP_SWATCH: f64 = 14.0;
/// Gap between chips.
pub const CHIP_GAP: f64 = 4.0;
/// Colour well swatch size.
pub const WELL_SWATCH: f64 = 12.0;
/// Height of the custom colour card button inside the popover.
pub const CUSTOM_BUTTON_HEIGHT: f64 = 34.0;

/// Number of controls in the leading tool group.
pub const LEADING_COUNT: usize = 11;
/// Colour history chip count cap.
pub const RECENT_COLOURS_MAX: usize = 6;

pub mod ids {
    use tinshell_ui::WidgetId;

    pub const FREEHAND: WidgetId = WidgetId(1);
    pub const HIGHLIGHT: WidgetId = WidgetId(2);
    pub const ARROW: WidgetId = WidgetId(3);
    pub const RECT: WidgetId = WidgetId(4);
    pub const ELLIPSE: WidgetId = WidgetId(5);
    pub const TEXT: WidgetId = WidgetId(6);
    pub const COLOUR_WELL: WidgetId = WidgetId(7);
    pub const WIDTH: WidgetId = WidgetId(8);
    pub const UNDO: WidgetId = WidgetId(9);
    pub const REDO: WidgetId = WidgetId(10);
    pub const CLEAR: WidgetId = WidgetId(11);
    pub const COPY: WidgetId = WidgetId(12);
    pub const SAVE_AS: WidgetId = WidgetId(13);
    pub const SAVE: WidgetId = WidgetId(14);
    pub const CANVAS: WidgetId = WidgetId(20);
    /// Absorbing hit region over the bottom status bar.
    pub const STATUS: WidgetId = WidgetId(140);
    /// Interactive file-name segment in the status bar.
    pub const STATUS_NAME: WidgetId = WidgetId(141);
    pub const POPOVER_BLOCK: WidgetId = WidgetId(90);
    pub const CUSTOM_COLOUR: WidgetId = WidgetId(110);
    pub const WIDTH_SLIDER: WidgetId = WidgetId(120);
    pub const TEXT_ENTRY: WidgetId = WidgetId(130);

    pub const CHIP_BASE: u64 = 100;

    pub fn chip(index: usize) -> WidgetId {
        WidgetId(CHIP_BASE + index as u64)
    }

    pub fn chip_index(id: WidgetId) -> Option<usize> {
        if id.0 >= CHIP_BASE && id.0 < CHIP_BASE + 6 {
            Some((id.0 - CHIP_BASE) as usize)
        } else {
            None
        }
    }
}

/// One toolbar glyph action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolEntry {
    pub mode: ToolMode,
    pub id: WidgetId,
    pub glyph: &'static str,
    pub tip: &'static str,
}

/// Toolbar tools in display order.
pub const TOOLS: [ToolEntry; 6] = [
    ToolEntry {
        mode: ToolMode::Freehand,
        id: ids::FREEHAND,
        glyph: "\u{f03eb}",
        tip: "pen",
    },
    ToolEntry {
        mode: ToolMode::Highlight,
        id: ids::HIGHLIGHT,
        glyph: "\u{f0652}",
        tip: "highlighter",
    },
    ToolEntry {
        mode: ToolMode::Arrow,
        id: ids::ARROW,
        glyph: "\u{f005c}",
        tip: "arrow",
    },
    ToolEntry {
        mode: ToolMode::Rect,
        id: ids::RECT,
        glyph: "\u{f0e5f}",
        tip: "rectangle",
    },
    ToolEntry {
        mode: ToolMode::Ellipse,
        id: ids::ELLIPSE,
        glyph: "\u{f0766}",
        tip: "ellipse",
    },
    ToolEntry {
        mode: ToolMode::Text,
        id: ids::TEXT,
        glyph: "\u{f0284}",
        tip: "text (click to place)",
    },
];

/// Tooltip text for the colour well.
pub const TIP_COLOUR: &str = "colour";
/// Tooltip text for the stroke width control.
pub const TIP_WIDTH: &str = "stroke width";
/// Tooltip text for undo.
pub const TIP_UNDO: &str = "undo (Ctrl+Z)";
/// Tooltip text for redo.
pub const TIP_REDO: &str = "redo (Ctrl+Shift+Z)";
/// Tooltip text for clear all.
pub const TIP_CLEAR: &str = "clear all";
/// Tooltip text for copy.
pub const TIP_COPY: &str = "copy to clipboard (Ctrl+C)";
/// Tooltip text for save as.
pub const TIP_SAVE_AS: &str = "save as…";
/// Tooltip text for save.
pub const TIP_SAVE: &str = "save (Ctrl+S)";

/// Glyph for the stroke width control.
pub const GLYPH_WIDTH: &str = "\u{f05c9}";
/// Glyph for undo.
pub const GLYPH_UNDO: &str = "\u{f054c}";
/// Glyph for redo.
pub const GLYPH_REDO: &str = "\u{f044e}";
/// Glyph for clear all.
pub const GLYPH_CLEAR: &str = "\u{f0a7a}";
/// Glyph for copy.
pub const GLYPH_COPY: &str = "\u{f018f}";
/// Glyph for save as.
pub const GLYPH_SAVE_AS: &str = "\u{f0e27}";
/// Glyph for save.
pub const GLYPH_SAVE: &str = "\u{f0193}";

/// Tooltip label for one header control, or `None` for non-control ids.
pub fn tooltip_text(id: WidgetId) -> Option<&'static str> {
    match id {
        ids::FREEHAND => Some(TOOLS[0].tip),
        ids::HIGHLIGHT => Some(TOOLS[1].tip),
        ids::ARROW => Some(TOOLS[2].tip),
        ids::RECT => Some(TOOLS[3].tip),
        ids::ELLIPSE => Some(TOOLS[4].tip),
        ids::TEXT => Some(TOOLS[5].tip),
        ids::COLOUR_WELL => Some(TIP_COLOUR),
        ids::WIDTH => Some(TIP_WIDTH),
        ids::UNDO => Some(TIP_UNDO),
        ids::REDO => Some(TIP_REDO),
        ids::CLEAR => Some(TIP_CLEAR),
        ids::COPY => Some(TIP_COPY),
        ids::SAVE_AS => Some(TIP_SAVE_AS),
        ids::SAVE => Some(TIP_SAVE),
        _ => None,
    }
}

/// What one header control does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKind {
    Tool(ToolMode),
    ColourWell,
    Width,
    Undo,
    Redo,
    Clear,
    Copy,
    SaveAs,
    Save,
}

/// One placed header control.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlPlacement {
    pub id: WidgetId,
    pub kind: ControlKind,
    pub glyph: &'static str,
    pub tip: &'static str,
    pub rect: Rect,
}

/// Header geometry for the annotate window.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderLayout {
    pub rect: Rect,
    pub hairline_y: f64,
    pub leading_viewport: Rect,
    pub leading: Vec<ControlPlacement>,
    pub trailing: Vec<ControlPlacement>,
    pub tools_width: f64,
    pub scroll: f64,
    pub scroll_max: f64,
}

/// Full window geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorLayout {
    pub width: f64,
    pub height: f64,
    pub surface: Rect,
    pub header: HeaderLayout,
    pub body: Rect,
    pub status: Rect,
}

/// Popover body rectangles in window coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopoverBox {
    pub rect: Rect,
    pub arrow_x: f64,
    pub arrow_below: bool,
}

/// Popover geometry for the current state.
#[derive(Debug, Clone, PartialEq)]
pub struct PopoverLayout {
    pub colour: Option<PopoverBox>,
    pub width: Option<PopoverBox>,
    pub text: Option<PopoverBox>,
}

/// Clamp the tool row scroll to the overflow range.
pub fn clamp_tools_scroll(scroll: f64, window_width: f64) -> (f64, f64) {
    shared_header::clamp_header_scroll(scroll, window_width, LEADING_COUNT, 3)
}

/// Lay out the header controls across `width`.
pub fn layout_header(width: f64, scroll: f64) -> HeaderLayout {
    let slots = shared_header::layout_header(width, LEADING_COUNT, 3, scroll);
    let content_y = slots.bar.content.y;
    let scroll = slots.scroll;
    let scroll_max = slots.scroll_max;
    let leading_viewport = slots.leading_viewport;
    let tools_width = slots.leading_width;
    let mut leading = Vec::with_capacity(LEADING_COUNT);
    let entries: [(&'static str, &'static str, ControlKind); LEADING_COUNT] = [
        (
            TOOLS[0].glyph,
            TOOLS[0].tip,
            ControlKind::Tool(ToolMode::Freehand),
        ),
        (
            TOOLS[1].glyph,
            TOOLS[1].tip,
            ControlKind::Tool(ToolMode::Highlight),
        ),
        (
            TOOLS[2].glyph,
            TOOLS[2].tip,
            ControlKind::Tool(ToolMode::Arrow),
        ),
        (
            TOOLS[3].glyph,
            TOOLS[3].tip,
            ControlKind::Tool(ToolMode::Rect),
        ),
        (
            TOOLS[4].glyph,
            TOOLS[4].tip,
            ControlKind::Tool(ToolMode::Ellipse),
        ),
        (
            TOOLS[5].glyph,
            TOOLS[5].tip,
            ControlKind::Tool(ToolMode::Text),
        ),
        ("", TIP_COLOUR, ControlKind::ColourWell),
        (GLYPH_WIDTH, TIP_WIDTH, ControlKind::Width),
        (GLYPH_UNDO, TIP_UNDO, ControlKind::Undo),
        (GLYPH_REDO, TIP_REDO, ControlKind::Redo),
        (GLYPH_CLEAR, TIP_CLEAR, ControlKind::Clear),
    ];
    for (index, (glyph, tip, kind)) in entries.into_iter().enumerate() {
        let id = match kind {
            ControlKind::Tool(mode) => TOOLS
                .iter()
                .find(|entry| entry.mode == mode)
                .map(|entry| entry.id)
                .unwrap_or(ids::FREEHAND),
            ControlKind::ColourWell => ids::COLOUR_WELL,
            ControlKind::Width => ids::WIDTH,
            ControlKind::Undo => ids::UNDO,
            ControlKind::Redo => ids::REDO,
            ControlKind::Clear => ids::CLEAR,
            ControlKind::Copy => ids::COPY,
            ControlKind::SaveAs => ids::SAVE_AS,
            ControlKind::Save => ids::SAVE,
        };
        let rect = slots.leading.get(index).copied().unwrap_or(Rect::new(
            shared_header::HEADER_PAD_SIDE,
            content_y,
            shared_header::CONTROL_WIDTH,
            shared_header::CONTROL_HEIGHT,
        ));
        leading.push(ControlPlacement {
            id,
            kind,
            glyph,
            tip,
            rect,
        });
    }
    let trailing_entries: [(&'static str, &'static str, ControlKind, WidgetId); 3] = [
        (GLYPH_COPY, TIP_COPY, ControlKind::Copy, ids::COPY),
        (
            GLYPH_SAVE_AS,
            TIP_SAVE_AS,
            ControlKind::SaveAs,
            ids::SAVE_AS,
        ),
        (GLYPH_SAVE, TIP_SAVE, ControlKind::Save, ids::SAVE),
    ];
    let mut trailing = Vec::with_capacity(3);
    for (index, (glyph, tip, kind, id)) in trailing_entries.into_iter().enumerate() {
        let Some(rect) = slots.trailing.get(index).copied() else {
            continue;
        };
        trailing.push(ControlPlacement {
            id,
            kind,
            glyph,
            tip,
            rect,
        });
    }
    HeaderLayout {
        rect: slots.bar.rect,
        hairline_y: slots.bar.hairline_y,
        leading_viewport,
        leading,
        trailing,
        tools_width,
        scroll,
        scroll_max,
    }
}

/// Lay out the whole editor window.
pub fn layout(width: f64, height: f64, scroll: f64) -> EditorLayout {
    let header = layout_header(width, scroll);
    let status_top = (height - STATUS_HEIGHT).max(HEADER_HEIGHT);
    let body_bottom = status_top;
    let body = Rect::new(
        0.0,
        HEADER_HEIGHT,
        width,
        (body_bottom - HEADER_HEIGHT).max(0.0),
    );
    EditorLayout {
        width,
        height,
        surface: Rect::new(0.0, 0.0, width, height),
        header,
        body,
        status: Rect::new(0.0, status_top, width, STATUS_HEIGHT),
    }
}

fn find_control(header: &HeaderLayout, id: WidgetId) -> Option<&ControlPlacement> {
    header
        .leading
        .iter()
        .chain(header.trailing.iter())
        .find(|placement| placement.id == id)
}

fn place_popover(
    anchor: Rect,
    box_width: f64,
    box_height: f64,
    window_width: f64,
    window_height: f64,
) -> PopoverBox {
    let x = (anchor.x + anchor.width / 2.0 - box_width / 2.0)
        .clamp(0.0, (window_width - box_width).max(0.0))
        .round();
    let anchor_centre = anchor.x + anchor.width / 2.0;
    if anchor.bottom() + POPOVER_ARROW + box_height <= window_height {
        PopoverBox {
            rect: Rect::new(x, anchor.bottom() + POPOVER_ARROW, box_width, box_height),
            arrow_x: anchor_centre.round(),
            arrow_below: false,
        }
    } else {
        PopoverBox {
            rect: Rect::new(
                x,
                (anchor.y - POPOVER_ARROW - box_height).max(0.0),
                box_width,
                box_height,
            ),
            arrow_x: anchor_centre.round(),
            arrow_below: true,
        }
    }
}

/// Lay out any open popover bodies.
pub fn layout_popovers(
    width: f64,
    height: f64,
    scroll: f64,
    colour_open: bool,
    recent_count: usize,
    width_open: bool,
    text_anchor: Option<[f64; 2]>,
) -> PopoverLayout {
    let header = layout_header(width, scroll);
    let colour = if colour_open {
        find_control(&header, ids::COLOUR_WELL).map(|placement| {
            let chips = if recent_count > 0 {
                CHIP_BOX + POPOVER_PAD
            } else {
                0.0
            };
            let box_w = POPOVER_WIDTH + 2.0 * (POPOVER_PAD + POPOVER_BORDER);
            let box_h = 2.0 * (POPOVER_PAD + POPOVER_BORDER) + chips + CUSTOM_BUTTON_HEIGHT;
            place_popover(placement.rect, box_w, box_h, width, height)
        })
    } else {
        None
    };
    let width_box = if width_open {
        find_control(&header, ids::WIDTH).map(|placement| {
            let box_w = POPOVER_WIDTH + 2.0 * (POPOVER_PAD + POPOVER_BORDER);
            let box_h = 2.0 * (POPOVER_PAD + POPOVER_BORDER) + 16.0;
            place_popover(placement.rect, box_w, box_h, width, height)
        })
    } else {
        None
    };
    let text = text_anchor.map(|[ax, ay]| {
        let box_w = 180.0 + 2.0 * (POPOVER_PAD + POPOVER_BORDER);
        let box_h = 24.0 + 2.0 * (POPOVER_PAD + POPOVER_BORDER);
        let anchor = Rect::new(ax.round(), ay.round(), 1.0, 1.0);
        place_popover(anchor, box_w, box_h, width, height)
    });
    PopoverLayout {
        colour,
        width: width_box,
        text,
    }
}

/// Editor state that determines the interactive frame hit map.
pub struct HitMapState {
    pub scroll: f64,
    pub colour_open: bool,
    pub recent_count: usize,
    pub width_open: bool,
    pub text_open: bool,
    pub text_anchor: Option<[f64; 2]>,
    pub status_name: Option<Rect>,
}

/// Build the frame hit map for the editor.
pub fn hit_map(width: f64, height: f64, state: HitMapState) -> HitMap {
    hit_map_with_status(width, height, state)
}

/// Build the frame hit map including the shared status bar and optional
/// interactive status name segment.
pub fn hit_map_with_status(width: f64, height: f64, state: HitMapState) -> HitMap {
    let HitMapState {
        scroll,
        colour_open,
        recent_count,
        width_open,
        text_open,
        text_anchor,
        status_name,
    } = state;
    let layout = layout(width, height, scroll);
    let mut map = HitMap::new();
    map.push(HitRegion::new(ids::CANVAS, layout.body).focusable());
    let viewport = layout.header.leading_viewport;
    for placement in &layout.header.leading {
        let left = placement.rect.x.max(viewport.x);
        let right = placement.rect.right().min(viewport.right());
        if right > left {
            map.push(shared_header::header_control_hit(
                placement.id,
                Rect::new(left, placement.rect.y, right - left, placement.rect.height),
            ));
        }
    }
    for placement in &layout.header.trailing {
        map.push(shared_header::header_control_hit(
            placement.id,
            placement.rect,
        ));
    }
    map.push(shared_header::status_bar_hit(ids::STATUS, layout.status));
    if let Some(status_name) = status_name {
        map.push(tinshell_ui::file_picker_footer::file_picker_footer_hit(
            ids::STATUS_NAME,
            status_name,
        ));
    }
    let popovers = layout_popovers(
        width,
        height,
        scroll,
        colour_open,
        recent_count,
        width_open,
        if text_open { text_anchor } else { None },
    );
    if let Some(colour) = popovers.colour {
        map.push(HitRegion::new(ids::POPOVER_BLOCK, colour.rect));
        let inner_x = colour.rect.x + POPOVER_BORDER + POPOVER_PAD;
        let inner_y = colour.rect.y + POPOVER_BORDER + POPOVER_PAD;
        let chip_count = recent_count.min(RECENT_COLOURS_MAX);
        for index in 0..chip_count {
            let x = inner_x + index as f64 * (CHIP_BOX + CHIP_GAP);
            map.push(
                HitRegion::new(ids::chip(index), Rect::new(x, inner_y, CHIP_BOX, CHIP_BOX))
                    .focusable(),
            );
        }
        let custom_y = inner_y
            + if chip_count > 0 {
                CHIP_BOX + POPOVER_PAD
            } else {
                0.0
            };
        map.push(
            HitRegion::new(
                ids::CUSTOM_COLOUR,
                Rect::new(inner_x, custom_y, POPOVER_WIDTH, CUSTOM_BUTTON_HEIGHT),
            )
            .focusable(),
        );
    }
    if let Some(width_box) = popovers.width {
        map.push(HitRegion::new(ids::POPOVER_BLOCK, width_box.rect));
        let inner_x = width_box.rect.x + POPOVER_BORDER + POPOVER_PAD;
        let inner_y = width_box.rect.y + POPOVER_BORDER + POPOVER_PAD;
        map.push(
            HitRegion::new(
                ids::WIDTH_SLIDER,
                Rect::new(inner_x, inner_y, POPOVER_WIDTH - 30.0, 16.0),
            )
            .focusable(),
        );
    }
    if let Some(text) = popovers.text {
        map.push(HitRegion::new(ids::POPOVER_BLOCK, text.rect));
        let inner = Rect::new(
            text.rect.x + POPOVER_BORDER + POPOVER_PAD,
            text.rect.y + POPOVER_BORDER + POPOVER_PAD,
            180.0,
            24.0,
        );
        map.push(
            HitRegion::new(ids::TEXT_ENTRY, inner)
                .focusable()
                .cursor(tinshell_ui::text_input_cursor()),
        );
    }
    map
}

/// Map a slider position inside its track to an integer stroke width.
pub fn width_from_slider_x(scale_x: f64, scale_width: f64, slider_x: f64) -> i32 {
    let usable = (scale_width - 10.0).max(1.0);
    let fraction = ((slider_x - scale_x - 5.0) / usable).clamp(0.0, 1.0);
    (1.0 + fraction * 23.0).round().clamp(1.0, 24.0) as i32
}

/// Slider centre x for a width value between 1 and 24.
pub fn slider_x_for_width(scale_x: f64, scale_width: f64, width: i32) -> f64 {
    let fraction = ((width.clamp(1, 24) - 1) as f64) / 23.0;
    scale_x + 5.0 + fraction * (scale_width - 10.0)
}

/// Point containment helper used by tests and hit checks.
pub fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x && point.x < rect.right() && point.y >= rect.y && point.y < rect.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_header_control_has_a_distinct_tooltip_label() {
        let header = layout_header(630.0, 0.0);
        let controls: Vec<&ControlPlacement> = header
            .leading
            .iter()
            .chain(header.trailing.iter())
            .collect();
        assert_eq!(controls.len(), 14);
        for placement in &controls {
            let tip = tooltip_text(placement.id).expect("header control tooltip");
            assert_eq!(tip, placement.tip);
            assert!(!tip.is_empty());
        }
        let expected = [
            (ids::FREEHAND, "pen"),
            (ids::HIGHLIGHT, "highlighter"),
            (ids::ARROW, "arrow"),
            (ids::RECT, "rectangle"),
            (ids::ELLIPSE, "ellipse"),
            (ids::TEXT, "text (click to place)"),
            (ids::COLOUR_WELL, "colour"),
            (ids::WIDTH, "stroke width"),
            (ids::UNDO, "undo (Ctrl+Z)"),
            (ids::REDO, "redo (Ctrl+Shift+Z)"),
            (ids::CLEAR, "clear all"),
            (ids::COPY, "copy to clipboard (Ctrl+C)"),
            (ids::SAVE_AS, "save as…"),
            (ids::SAVE, "save (Ctrl+S)"),
        ];
        for (id, label) in expected {
            assert_eq!(tooltip_text(id), Some(label));
        }
        assert!(tooltip_text(ids::CANVAS).is_none());
        assert!(tooltip_text(ids::STATUS).is_none());
        assert!(tooltip_text(ids::POPOVER_BLOCK).is_none());
    }

    #[test]
    fn header_places_eleven_shared_controls_and_three_trailing_controls() {
        let header = layout_header(630.0, 0.0);
        assert_eq!(header.leading.len(), 11);
        assert_eq!(header.trailing.len(), 3);
        assert_eq!(header.leading_viewport, Rect::new(6.0, 6.0, 516.0, 34.0));
        assert_eq!(header.leading[0].rect, Rect::new(6.0, 6.0, 32.0, 34.0));
        assert_eq!(header.leading[10].rect, Rect::new(346.0, 6.0, 32.0, 34.0));
        assert_eq!(header.trailing[0].rect, Rect::new(524.0, 6.0, 32.0, 34.0));
        assert_eq!(header.trailing[1].rect, Rect::new(558.0, 6.0, 32.0, 34.0));
        assert_eq!(header.trailing[2].rect, Rect::new(592.0, 6.0, 32.0, 34.0));
        assert_eq!(header.hairline_y, 44.0);
        assert_eq!(header.tools_width, 372.0);
        assert_eq!(header.scroll_max, 0.0);
    }

    #[test]
    fn narrow_window_keeps_every_tool_visible_without_scrolling() {
        let header = layout_header(520.0, 100.0);
        assert_eq!(header.leading_viewport.width, 406.0);
        assert_eq!(header.scroll_max, 0.0);
        assert_eq!(header.scroll, 0.0);
        assert_eq!(header.leading[0].rect.x, 6.0);
    }

    #[test]
    fn layout_stacks_header_body_and_status() {
        let layout = layout(630.0, 450.0, 0.0);
        assert_eq!(layout.body, Rect::new(0.0, 45.0, 630.0, 379.0));
        assert_eq!(layout.status, Rect::new(0.0, 424.0, 630.0, 26.0));
    }

    #[test]
    fn popover_layout_builds_chip_and_width_boxes() {
        let pops = layout_popovers(630.0, 450.0, 0.0, true, 6, true, Some([100.0, 120.0]));
        let colour = pops.colour.unwrap();
        assert_eq!(colour.rect.width, 154.0);
        assert_eq!(colour.rect.height, 72.0);
        assert!(!colour.arrow_below);
        let width = pops.width.unwrap();
        assert_eq!(width.rect.width, 154.0);
        assert_eq!(width.rect.height, 30.0);
        let text = pops.text.unwrap();
        assert_eq!(text.rect.width, 194.0);
        assert_eq!(text.rect.height, 38.0);
    }

    #[test]
    fn hit_map_orders_popovers_above_header_and_canvas() {
        let map = hit_map(
            630.0,
            450.0,
            HitMapState {
                scroll: 0.0,
                colour_open: true,
                recent_count: 6,
                width_open: false,
                text_open: false,
                text_anchor: None,
                status_name: None,
            },
        );
        assert_eq!(map.hit(Point::new(10.0, 20.0)), Some(ids::FREEHAND));
        assert_eq!(map.hit(Point::new(530.0, 20.0)), Some(ids::COPY));
        assert_eq!(map.hit(Point::new(300.0, 200.0)), Some(ids::CANVAS));
        let pops = layout_popovers(630.0, 450.0, 0.0, true, 6, false, None);
        let box_ = pops.colour.unwrap();
        let chip = Point::new(box_.rect.x + 7.0 + 4.0, box_.rect.y + 7.0 + 4.0);
        assert_eq!(map.hit(chip), Some(ids::chip(0)));
    }

    #[test]
    fn slider_geometry_round_trips_widths() {
        assert_eq!(slider_x_for_width(100.0, 110.0, 1), 105.0);
        assert_eq!(slider_x_for_width(100.0, 110.0, 24), 205.0);
        assert_eq!(width_from_slider_x(100.0, 110.0, 105.0), 1);
        assert_eq!(width_from_slider_x(100.0, 110.0, 205.0), 24);
        assert_eq!(width_from_slider_x(100.0, 110.0, 155.0), 13);
    }

    #[test]
    fn hit_assist_contains_uses_half_open_bounds() {
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(contains(rect, Point::new(0.0, 0.0)));
        assert!(!contains(rect, Point::new(10.0, 5.0)));
    }
}
