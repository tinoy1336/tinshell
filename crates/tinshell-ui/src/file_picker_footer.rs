//! Shared clickable file-picker footer element for Media, Annotate and the
//! portal chooser status strip.

use tinshell_draw::{Canvas, Paint, Rect};
use tinshell_window::CursorRole;

use crate::chrome::{
    STATUS_SEPARATOR, StatusBarLayout, StatusBarState, StatusSpan, draw_status_bar, layout_status,
    measure_status_text_cached, status_bar_rect, status_name_hit,
};
use crate::hit::{HitRegion, WidgetId};

/// Empty-window footer label shared by Media and Annotate.
pub const EMPTY_FOOTER_LABEL: &str = "no media";

/// Geometry of the shared clickable file-picker footer name and details.
#[derive(Debug, Clone, PartialEq)]
pub struct FilePickerFooterLayout {
    pub bar: Rect,
    pub name: Rect,
    pub label: String,
    pub separator: Option<Rect>,
    pub details: Vec<StatusSpan>,
    pub separators: Vec<Rect>,
}

/// Footer label rule: hidden while loading, `no media` when empty, otherwise
/// the viewer name; `None` hides the footer.
pub fn file_picker_footer_label(
    loading: bool,
    empty: bool,
    viewer: bool,
    name: &str,
) -> Option<String> {
    if loading {
        return None;
    }
    if empty {
        return Some(EMPTY_FOOTER_LABEL.to_string());
    }
    (viewer && !name.is_empty()).then(|| name.to_string())
}

/// Lay out the bottom-left clickable name span and optional right-hand detail
/// spans in the shared status strip. `details` carries measured widths.
pub fn layout_file_picker_footer(
    width: f64,
    height: f64,
    font_family: &str,
    label: &str,
    details: &[(String, f64)],
) -> FilePickerFooterLayout {
    let bar = status_bar_rect(width, height);
    let name_width = measure_status_text_cached(font_family, label);
    let separator_width = measure_status_text_cached(font_family, STATUS_SEPARATOR);
    let layout = layout_status(
        bar,
        Some((label.to_string(), name_width)),
        separator_width,
        details,
    );
    let name = layout
        .name
        .as_ref()
        .map(|span| span.rect)
        .unwrap_or(Rect::new(bar.x, bar.y, 0.0, 0.0));
    FilePickerFooterLayout {
        bar,
        name,
        label: label.to_string(),
        separator: layout.separators.first().copied(),
        details: layout.details,
        separators: layout.separators,
    }
}

/// Focusable hit region for the clickable footer name span; it carries the
/// grab cursor so callers route name clicks to their chooser request.
pub fn file_picker_footer_hit(id: WidgetId, name: Rect) -> HitRegion {
    status_name_hit(id, name).cursor(CursorRole::Grab)
}

/// True when `(x, y)` hits the clickable name span.
pub fn file_picker_footer_clicked(layout: &FilePickerFooterLayout, x: f64, y: f64) -> bool {
    x >= layout.name.x && x < layout.name.right() && y >= layout.name.y && y < layout.name.bottom()
}

/// Paint the shared footer name and detail spans. The name glows white when
/// hovered and switches to emphasis ink, matching the card status strip.
pub fn draw_file_picker_footer(
    canvas: &Canvas,
    font_family: &str,
    layout: &FilePickerFooterLayout,
    muted: Paint,
    emphasis: Paint,
    hovered: bool,
) {
    let bar = StatusBarLayout {
        rect: layout.bar,
        name: Some(StatusSpan {
            rect: layout.name,
            text: layout.label.clone(),
        }),
        separators: layout.separators.clone(),
        details: layout.details.clone(),
    };
    draw_status_bar(
        canvas,
        font_family,
        &bar,
        muted,
        emphasis,
        StatusBarState {
            name_hovered: hovered,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::status_bar_rect;
    use crate::hit::HitMap;
    use tinshell_draw::Point;

    #[test]
    fn footer_layout_places_the_clickable_name_at_the_status_strip_start() {
        let layout = layout_file_picker_footer(
            670.0,
            380.0,
            "monospace",
            "no media",
            &[("fit".to_string(), 20.0)],
        );
        assert_eq!(layout.bar, status_bar_rect(670.0, 380.0));
        assert_eq!(layout.name.x, layout.bar.x + 10.0);
        assert_eq!(layout.name.y, layout.bar.y + 4.0);
        assert!(layout.name.width > 20.0);
        assert!(file_picker_footer_clicked(
            &layout,
            layout.name.x + 1.0,
            layout.name.y + 1.0
        ));
        assert!(!file_picker_footer_clicked(
            &layout,
            layout.name.x - 1.0,
            layout.name.y
        ));
        let hit = file_picker_footer_hit(WidgetId(1), layout.name);
        assert!(hit.focusable);
        assert_eq!(hit.cursor, CursorRole::Grab);
        let mut map = HitMap::new();
        map.push(hit);
        assert_eq!(
            map.cursor_at(Point::new(layout.name.x + 1.0, layout.name.y + 1.0)),
            CursorRole::Grab
        );
    }

    #[test]
    fn footer_label_covers_loading_empty_and_viewer_states() {
        assert_eq!(file_picker_footer_label(true, false, true, "a.png"), None);
        assert_eq!(
            file_picker_footer_label(false, true, false, ""),
            Some("no media".to_string())
        );
        assert_eq!(
            file_picker_footer_label(false, false, true, "a.png"),
            Some("a.png".to_string())
        );
        assert_eq!(file_picker_footer_label(false, false, true, ""), None);
        assert_eq!(file_picker_footer_label(false, false, false, "a.png"), None);
    }
}
