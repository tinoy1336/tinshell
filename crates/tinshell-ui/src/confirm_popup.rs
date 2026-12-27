//! Shared confirmation popup: content-sized text card with glyph-only actions.

use tinshell_draw::{
    Canvas, CornerRadii, GskShadow, LayoutMetrics, Paint, Point, Rect, TextStyle, TextStyleWeight,
};

/// Confirmation action chosen by pointer or keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    Cancel,
    Confirm,
}

impl ConfirmAction {
    pub fn other(self) -> Self {
        match self {
            Self::Cancel => Self::Confirm,
            Self::Confirm => Self::Cancel,
        }
    }
}

/// Popup padding around title, body and glyph actions.
pub const CONFIRM_PADDING: f64 = 12.0;
/// Minimum outer margin kept from the window edge.
pub const CONFIRM_MARGIN: f64 = 12.0;
/// Maximum confirmation popup width in logical pixels.
pub const CONFIRM_MAX_WIDTH: f64 = 400.0;
const CONFIRM_MAX_WIDTH_FRACTION: f64 = 0.6;
const TITLE_SIZE: f64 = 16.0;
const BODY_SIZE: f64 = 13.0;
const GLYPH_SIZE: f64 = 14.0;
const GLYPH_BOX: f64 = 24.0;
const GLYPH_GAP: f64 = 8.0;
const TITLE_BODY_GAP: f64 = 4.0;
const BODY_ACTIONS_GAP: f64 = 8.0;
const PANEL_RADIUS: f64 = 14.0;
const CANCEL_GLYPH: &str = "\u{f00d}";
const CONFIRM_GLYPH: &str = "\u{f00c}";
const TITLE_INK: Paint = Paint::new(230.0 / 255.0, 230.0 / 255.0, 230.0 / 255.0, 1.0);
const BODY_INK: Paint = Paint::new(201.0 / 255.0, 201.0 / 255.0, 201.0 / 255.0, 0.9);
const GLYPH_REST: Paint = Paint::new(230.0 / 255.0, 230.0 / 255.0, 230.0 / 255.0, 0.85);
const GLYPH_HOVER: Paint = Paint::new(1.0, 1.0, 1.0, 1.0);

/// State for one confirmation popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmPopup {
    pub title: String,
    pub body: Option<String>,
    pub focus: ConfirmAction,
    pub hovered: Option<ConfirmAction>,
    pub pressed: Option<ConfirmAction>,
}

impl ConfirmPopup {
    pub fn new(title: impl Into<String>, body: Option<String>) -> Self {
        Self {
            title: crate::footer_flash::house_message(title.into()),
            body: body.map(crate::footer_flash::house_message),
            focus: ConfirmAction::Confirm,
            hovered: None,
            pressed: None,
        }
    }

    pub fn toggle_focus(&mut self) {
        self.focus = self.focus.other();
    }

    pub fn action_at(&self, layout: &ConfirmPopupLayout, point: Point) -> Option<ConfirmAction> {
        layout.action_at(point)
    }

    pub fn set_hover(&mut self, action: Option<ConfirmAction>) {
        self.hovered = action;
    }

    pub fn set_pressed(&mut self, action: Option<ConfirmAction>) {
        self.pressed = action;
    }

    pub fn take_pressed(&mut self) -> Option<ConfirmAction> {
        self.pressed.take()
    }

    /// Clear pointer hover and armed key press glow without closing the popup.
    pub fn clear_transient(&mut self) {
        self.hovered = None;
        self.pressed = None;
    }

    /// Content-sized geometry centered inside `bounds`.
    pub fn layout(&self, bounds: Rect) -> ConfirmPopupLayout {
        let max_content = (bounds.width - 2.0 * (CONFIRM_PADDING + CONFIRM_MARGIN)).max(40.0);
        let panel_cap = CONFIRM_MAX_WIDTH
            .min(bounds.width * CONFIRM_MAX_WIDTH_FRACTION)
            .max(2.0 * CONFIRM_PADDING + 40.0);
        let width_cap = (panel_cap - 2.0 * CONFIRM_PADDING).clamp(40.0, max_content);
        let title_metrics = measure_text(&self.title, TITLE_SIZE, TextStyleWeight::Bold, None);
        let body_metrics = self
            .body
            .as_deref()
            .map(|body| measure_text(body, BODY_SIZE, TextStyleWeight::Normal, None));
        let actions_width = GLYPH_BOX * 2.0 + GLYPH_GAP;
        let natural_body = body_metrics
            .map(|metrics| metrics.logical_width.ceil())
            .unwrap_or(0.0);
        let content_width = title_metrics
            .logical_width
            .ceil()
            .max(natural_body)
            .max(actions_width)
            .clamp(actions_width.min(width_cap), width_cap);
        let title_layout_metrics = measure_text(
            &self.title,
            TITLE_SIZE,
            TextStyleWeight::Bold,
            Some(content_width + 0.5),
        );
        let title_height = title_layout_metrics.logical_height.ceil().max(1.0);
        let body_layout_metrics = self.body.as_deref().map(|body| {
            measure_text(
                body,
                BODY_SIZE,
                TextStyleWeight::Normal,
                Some(content_width + 0.5),
            )
        });
        let body_height = body_layout_metrics
            .map(|metrics| metrics.logical_height.ceil())
            .unwrap_or(0.0);
        let mut height = CONFIRM_PADDING * 2.0 + title_height;
        if body_height > 0.0 {
            height += TITLE_BODY_GAP + body_height;
        }
        height += BODY_ACTIONS_GAP + GLYPH_BOX;
        let width = content_width + 2.0 * CONFIRM_PADDING;
        let x = (bounds.x + (bounds.width - width) / 2.0).floor();
        let y = (bounds.y + (bounds.height - height) / 2.0).floor();
        let panel = Rect::new(
            x.clamp(bounds.x, (bounds.right() - width).max(bounds.x)),
            y.clamp(bounds.y, (bounds.bottom() - height).max(bounds.y)),
            width,
            height,
        );
        let content = Rect::new(
            panel.x + CONFIRM_PADDING,
            panel.y + CONFIRM_PADDING,
            content_width,
            height - 2.0 * CONFIRM_PADDING,
        );
        let title = Rect::new(content.x, content.y, content.width, title_height);
        let body = (body_height > 0.0).then(|| {
            Rect::new(
                content.x,
                title.bottom() + TITLE_BODY_GAP,
                content.width,
                body_height,
            )
        });
        let actions_y = content.bottom() - GLYPH_BOX;
        let confirm = Rect::new(content.right() - GLYPH_BOX, actions_y, GLYPH_BOX, GLYPH_BOX);
        let cancel = Rect::new(
            confirm.x - GLYPH_GAP - GLYPH_BOX,
            actions_y,
            GLYPH_BOX,
            GLYPH_BOX,
        );
        ConfirmPopupLayout {
            panel,
            content,
            title,
            body,
            cancel,
            confirm,
        }
    }

    /// Paint the content card, text and glowing glyph actions.
    pub fn paint(&self, canvas: &Canvas, layout: &ConfirmPopupLayout) {
        let mut cache = None;
        self.paint_frosted(canvas, layout, 0, &mut cache, 1.0);
    }

    /// Paint the frosted popup with a caller-owned cache and fade opacity.
    pub fn paint_frosted(
        &self,
        canvas: &Canvas,
        layout: &ConfirmPopupLayout,
        key: u64,
        cache: &mut Option<crate::popup_surface::PopupSurfaceCache>,
        opacity: f64,
    ) {
        canvas.mark_backdrop_filter();
        let radii = CornerRadii::uniform(PANEL_RADIUS);
        canvas.paint_group(opacity.clamp(0.0, 1.0), |group| {
            for shadow in [
                GskShadow {
                    offset_x: 0.0,
                    offset_y: 0.0,
                    spread: 1.0,
                    blur_radius: 0.0,
                    colour: Paint::new(0.0, 0.0, 0.0, 0.03),
                },
                GskShadow {
                    offset_x: 0.0,
                    offset_y: 1.0,
                    spread: 1.0,
                    blur_radius: 3.0,
                    colour: Paint::new(0.0, 0.0, 0.0, 0.07),
                },
                GskShadow {
                    offset_x: 0.0,
                    offset_y: 2.0,
                    spread: 2.0,
                    blur_radius: 6.0,
                    colour: Paint::new(0.0, 0.0, 0.0, 0.03),
                },
            ] {
                group.fill_gsk_outset_shadow(layout.panel, radii, &shadow);
            }
        });
        let style = crate::UiStyle::builtin();
        let spec = crate::popup_surface::PopupSurfaceSpec {
            fill: panel_paint(),
            underlay: style.panel,
            border: Paint::new(0.0, 0.0, 0.0, 0.0),
            radius: PANEL_RADIUS,
            blur: 20.0,
        };
        crate::popup_surface::paint_frosted_popup(
            canvas,
            layout.panel,
            &spec,
            key,
            cache,
            opacity,
            |group| {
                let title_layout = text_layout(
                    group,
                    &self.title,
                    TITLE_SIZE,
                    TITLE_INK,
                    TextStyleWeight::Bold,
                    Some(layout.title.width + 0.5),
                );
                draw_layout_clipped(
                    group,
                    layout.title.x,
                    layout.title.y,
                    layout.title,
                    &title_layout,
                );
                if let (Some(body), Some(rect)) = (self.body.as_deref(), layout.body) {
                    let body_layout = text_layout(
                        group,
                        body,
                        BODY_SIZE,
                        BODY_INK,
                        TextStyleWeight::Normal,
                        Some(rect.width + 0.5),
                    );
                    draw_layout_clipped(group, rect.x, rect.y, rect, &body_layout);
                }
                self.draw_glyph_action(group, layout.cancel, ConfirmAction::Cancel, CANCEL_GLYPH);
                self.draw_glyph_action(
                    group,
                    layout.confirm,
                    ConfirmAction::Confirm,
                    CONFIRM_GLYPH,
                );
            },
        );
    }

    fn draw_glyph_action(&self, canvas: &Canvas, rect: Rect, action: ConfirmAction, glyph: &str) {
        let active = self.hovered == Some(action) || self.pressed == Some(action);
        let family = tinshell_ui_style_family();
        if active {
            crate::glow::draw_glyph_hover_glow(
                canvas,
                rect,
                glyph,
                &family,
                GLYPH_SIZE,
                GLYPH_HOVER,
            );
        } else {
            let _ = canvas.draw_glyph_boxed(
                rect,
                glyph,
                &family,
                GLYPH_SIZE,
                GLYPH_REST,
                TextStyleWeight::Normal,
            );
        }
    }
}

/// Resolved content-fit popup geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConfirmPopupLayout {
    pub panel: Rect,
    pub content: Rect,
    pub title: Rect,
    pub body: Option<Rect>,
    pub cancel: Rect,
    pub confirm: Rect,
}

impl ConfirmPopupLayout {
    pub fn action_rect(&self, action: ConfirmAction) -> Rect {
        match action {
            ConfirmAction::Cancel => self.cancel,
            ConfirmAction::Confirm => self.confirm,
        }
    }

    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.panel.x
            && point.x < self.panel.right()
            && point.y >= self.panel.y
            && point.y < self.panel.bottom()
    }

    pub fn action_at(&self, point: Point) -> Option<ConfirmAction> {
        let inside = |rect: Rect| {
            point.x >= rect.x
                && point.x < rect.right()
                && point.y >= rect.y
                && point.y < rect.bottom()
        };
        if inside(self.cancel) {
            Some(ConfirmAction::Cancel)
        } else if inside(self.confirm) {
            Some(ConfirmAction::Confirm)
        } else {
            None
        }
    }
}

fn panel_paint() -> Paint {
    crate::UiStyle::builtin().panel
}

fn tinshell_ui_style_family() -> String {
    crate::UiStyle::builtin().font_family
}

fn text_style(
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    wrap_width: Option<f64>,
) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.family = crate::UiStyle::builtin().font_family;
    style.weight = weight;
    style.wrap_width = wrap_width;
    style
}

fn measure_text(
    text: &str,
    size: f64,
    weight: TextStyleWeight,
    wrap_width: Option<f64>,
) -> LayoutMetrics {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let style = text_style(size, TITLE_INK, weight, wrap_width);
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    drop(cr);
    drop(surface);
    metrics
}

fn text_layout(
    canvas: &Canvas,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    wrap_width: Option<f64>,
) -> crate::pango::Layout {
    let style = text_style(size, colour, weight, wrap_width);
    canvas.pango_layout_logical(text, &style)
}

fn draw_layout_clipped(canvas: &Canvas, x: f64, y: f64, rect: Rect, layout: &crate::pango::Layout) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    cr.clip();
    canvas.draw_layout(x, y, layout);
    let _ = cr.restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeadlessSurface;
    use crate::RenderTarget;

    #[test]
    fn layout_is_content_sized_centered_and_has_glyph_hit_boxes() {
        let bounds = Rect::new(0.0, 0.0, 900.0, 600.0);
        let short = ConfirmPopup::new("Move to trash?", Some("file.txt".into()));
        let layout = short.layout(bounds);
        assert!(layout.panel.width < bounds.width / 2.0);
        assert!(layout.panel.height < bounds.height / 2.0);
        assert_eq!(
            layout.panel.width,
            layout.content.width + 2.0 * CONFIRM_PADDING
        );
        assert_eq!(
            layout.panel.height,
            layout.content.height + 2.0 * CONFIRM_PADDING
        );
        assert!((layout.panel.x + layout.panel.width / 2.0 - bounds.width / 2.0).abs() <= 1.0);
        assert!((layout.panel.y + layout.panel.height / 2.0 - bounds.height / 2.0).abs() <= 1.0);
        assert_eq!(
            layout.action_at(Point::new(layout.cancel.x + 2.0, layout.cancel.y + 2.0)),
            Some(ConfirmAction::Cancel)
        );
        assert_eq!(
            layout.action_at(Point::new(layout.confirm.x + 2.0, layout.confirm.y + 2.0)),
            Some(ConfirmAction::Confirm)
        );
        assert_eq!(
            layout.action_at(Point::new(layout.title.x + 1.0, layout.title.y + 1.0)),
            None
        );
        assert!(!layout.contains(Point::new(1.0, 1.0)));

        let long = ConfirmPopup::new("Replace existing file?", Some("a-very-long-existing-file-name-that-needs-wrapping-across-lines-in-a-narrow-window.txt".repeat(3)));
        let narrow = Rect::new(0.0, 0.0, 420.0, 340.0);
        let wrapped = long.layout(narrow);
        assert!(wrapped.panel.width <= narrow.width - 2.0 * CONFIRM_MARGIN + 0.01);
        assert!(wrapped.panel.height > 100.0);
        assert!(wrapped.panel.x >= narrow.x);
        assert!(wrapped.panel.right() <= narrow.right() + 0.01);
        assert!(wrapped.panel.bottom() <= narrow.bottom() + 0.01);
    }

    #[test]
    fn popup_caps_width_and_wraps_long_filenames_without_dead_space() {
        let bounds = Rect::new(0.0, 0.0, 900.0, 600.0);
        let long_name = "a-very-long-existing-file-name-that-must-wrap-instead-of-stretching-across-the-whole-window-with-no-spaces.txt";
        let popup = ConfirmPopup::new("File already exists", Some(long_name.into()));
        let layout = popup.layout(bounds);
        let cap = CONFIRM_MAX_WIDTH.min(bounds.width * CONFIRM_MAX_WIDTH_FRACTION);
        assert!(
            layout.panel.width <= cap + 0.001,
            "popup respects house max width cap: {} > {cap}",
            layout.panel.width
        );
        assert!(
            layout.panel.x >= CONFIRM_MARGIN - 0.001
                && layout.panel.right() <= bounds.right() - CONFIRM_MARGIN + 0.001
        );
        let body = layout.body.unwrap();
        let single_line = measure_text(long_name, BODY_SIZE, TextStyleWeight::Normal, None);
        assert!(
            body.height > single_line.logical_height.ceil(),
            "long filename wraps onto multiple lines"
        );
        assert!(body.right() <= layout.panel.right() - CONFIRM_PADDING + 0.001);
        assert!(body.x >= layout.panel.x + CONFIRM_PADDING - 0.001);
        let expected_height = CONFIRM_PADDING * 2.0
            + layout.title.height
            + TITLE_BODY_GAP
            + body.height
            + BODY_ACTIONS_GAP
            + layout.cancel.height;
        assert!((layout.panel.height - expected_height).abs() < 1e-9);
        assert_eq!(
            layout.cancel.bottom(),
            layout.panel.bottom() - CONFIRM_PADDING
        );
    }

    #[test]
    fn popup_fill_matches_shared_promptd_glass_token() {
        let style = crate::UiStyle::builtin();
        let fill = panel_paint();
        assert_eq!(fill, style.panel);
        assert_eq!(fill, Paint::from_rgb8(10, 12, 17, 0.5));
        assert!((fill.a - 0.5).abs() < 1e-6);
        assert!(fill.a < 0.9, "popup glass stays translucent");

        let bounds = Rect::new(0.0, 0.0, 620.0, 390.0);
        let popup = ConfirmPopup::new("Move to trash?", Some("asset.bin".into()));
        let layout = popup.layout(bounds);
        let surface = HeadlessSurface::render(RenderTarget::new(620.0, 390.0, 1.0), |canvas| {
            popup.paint(canvas, &layout)
        })
        .unwrap();
        let point = (
            (layout.panel.x + 3.0) as usize,
            (layout.panel.y + layout.panel.height / 2.0) as usize,
        );
        let mut pixel = [0u8; 4];
        surface
            .with_data(|data| {
                let index = point.1 * surface.stride() as usize + point.0 * 4;
                pixel.copy_from_slice(&data[index..index + 4]);
            })
            .unwrap();
        let glass = crate::popup_surface::glass_fill(fill, style.panel);
        assert_eq!(pixel[3], (glass.a * 255.0).round() as u8);
        let expected = [
            (glass.b * glass.a * 255.0).round() as u8,
            (glass.g * glass.a * 255.0).round() as u8,
            (glass.r * glass.a * 255.0).round() as u8,
        ];
        assert_eq!(&pixel[..3], &expected);
    }

    #[test]
    fn popup_height_tracks_content_and_bottom_padding_has_no_dead_space() {
        let bounds = Rect::new(0.0, 0.0, 620.0, 390.0);
        let popup = ConfirmPopup::new(
            "Move to trash?",
            Some("Colourful Propeller Hat Rubber Duck.png".into()),
        );
        let layout = popup.layout(bounds);
        let body = layout.body.unwrap();
        assert_eq!(layout.title.y - layout.panel.y, CONFIRM_PADDING);
        assert_eq!(body.y - layout.title.bottom(), TITLE_BODY_GAP);
        assert_eq!(layout.cancel.y - body.bottom(), BODY_ACTIONS_GAP);
        assert_eq!(layout.confirm.y, layout.cancel.y);
        assert_eq!(layout.cancel.bottom(), layout.content.bottom());
        assert_eq!(
            layout.panel.bottom() - layout.cancel.bottom(),
            CONFIRM_PADDING
        );
        assert_eq!(
            layout.panel.right() - layout.confirm.right(),
            CONFIRM_PADDING
        );
        assert!(layout.cancel.height <= 24.0);
        assert!(layout.confirm.height <= 24.0);
        let expected = CONFIRM_PADDING * 2.0
            + layout.title.height
            + TITLE_BODY_GAP
            + body.height
            + BODY_ACTIONS_GAP
            + layout.cancel.height;
        assert!((layout.panel.height - expected).abs() < 1e-9);

        let surface = HeadlessSurface::render(RenderTarget::new(620.0, 390.0, 1.0), |canvas| {
            popup.paint(canvas, &layout)
        })
        .unwrap();
        let mut max_y = i32::MIN;
        surface
            .with_data(|data| {
                let stride = surface.stride() as usize;
                for y in layout.cancel.y as usize..layout.panel.bottom() as usize {
                    for x in layout.cancel.x as usize..layout.confirm.right() as usize {
                        if data[y * stride + x * 4 + 3] > 200 {
                            max_y = max_y.max(y as i32);
                        }
                    }
                }
            })
            .unwrap();
        assert!(max_y > i32::MIN, "glyph actions paint ink");
        let glyph_bottom_gap = layout.panel.bottom() - (max_y + 1) as f64;
        assert!(
            glyph_bottom_gap <= CONFIRM_PADDING + 8.0,
            "bottom glyph gap {glyph_bottom_gap} keeps compact padding"
        );
    }

    #[test]
    fn popup_button_glow_and_text_stay_inside_panel_without_edge_cutoff() {
        let bounds = Rect::new(0.0, 0.0, 620.0, 390.0);
        let mut popup = ConfirmPopup::new(
            "Move to trash?",
            Some("Colourful Propeller Hat Rubber Duck.png".into()),
        );
        let layout = popup.layout(bounds);
        let render = |popup: &ConfirmPopup| {
            HeadlessSurface::render(RenderTarget::new(620.0, 390.0, 1.0), |canvas| {
                popup.paint(canvas, &layout)
            })
            .unwrap()
        };
        let rest = render(&popup);
        popup.set_hover(Some(ConfirmAction::Confirm));
        let hovered = render(&popup);
        let mut sides = [false; 4];
        let cx = layout.confirm.x + layout.confirm.width / 2.0;
        let cy = layout.confirm.y + layout.confirm.height / 2.0;
        rest.with_data(|a| {
            let _ = hovered.with_data(|b| {
                let stride = rest.stride() as usize;
                for py in 0..rest.height() as usize {
                    for px in 0..rest.width() as usize {
                        let index = py * stride + px * 4;
                        if a[index..index + 4] == b[index..index + 4] {
                            continue;
                        }
                        let x = px as f64;
                        let y = py as f64;
                        assert!(
                            x >= layout.confirm.x - 1.0
                                && x <= layout.confirm.right() + 1.0
                                && y >= layout.confirm.y - 1.0
                                && y <= layout.confirm.bottom() + 1.0,
                            "button glow escapes its box at ({x},{y})"
                        );
                        if x <= cx - 6.0 && (y - cy).abs() <= 4.0 {
                            sides[0] = true;
                        }
                        if x >= cx + 6.0 && (y - cy).abs() <= 4.0 {
                            sides[1] = true;
                        }
                        if y <= cy - 6.0 && (x - cx).abs() <= 4.0 {
                            sides[2] = true;
                        }
                        if y >= cy + 6.0 && (x - cx).abs() <= 4.0 {
                            sides[3] = true;
                        }
                    }
                }
            });
        })
        .unwrap();
        assert_eq!(sides, [true; 4], "hover glow paints on all four sides");
        assert!(layout.panel.right() - layout.confirm.right() >= CONFIRM_PADDING);
        assert!(layout.panel.bottom() - layout.confirm.bottom() >= CONFIRM_PADDING);

        let mut text_bbox = [i32::MAX, i32::MIN, i32::MAX, i32::MIN];
        rest.with_data(|data| {
            let stride = rest.stride() as usize;
            for (rect, label) in [(layout.title, "title"), (layout.body.unwrap(), "body")] {
                let mut min_x = i32::MAX;
                let mut max_x = i32::MIN;
                let mut min_y = i32::MAX;
                let mut max_y = i32::MIN;
                for py in rect.y as usize..rect.bottom() as usize {
                    for px in rect.x as usize..rect.right() as usize {
                        if data[py * stride + px * 4 + 3] > 200 {
                            min_x = min_x.min(px as i32);
                            max_x = max_x.max(px as i32);
                            min_y = min_y.min(py as i32);
                            max_y = max_y.max(py as i32);
                        }
                    }
                }
                assert!(min_x <= max_x, "{label} paints ink");
                assert!(min_x >= rect.x as i32 && max_x < rect.right() as i32);
                assert!(min_y >= rect.y as i32 && max_y < rect.bottom() as i32);
                assert!(rect.x >= layout.panel.x + CONFIRM_PADDING - 0.001);
                assert!(rect.right() <= layout.panel.right() - CONFIRM_PADDING + 0.001);
                text_bbox[0] = text_bbox[0].min(min_x);
                text_bbox[1] = text_bbox[1].max(max_x);
                text_bbox[2] = text_bbox[2].min(min_y);
                text_bbox[3] = text_bbox[3].max(max_y);
            }
        })
        .unwrap();
        assert!(text_bbox[0] < text_bbox[1] && text_bbox[2] < text_bbox[3]);
        assert!(text_bbox[0] as f64 >= layout.panel.x + CONFIRM_PADDING - 1.0);
        assert!(text_bbox[1] as f64 <= layout.panel.right() - CONFIRM_PADDING + 1.0);
    }

    #[test]
    fn popup_frost_blurs_underlay_and_fades_in_and_out() {
        let bounds = Rect::new(0.0, 0.0, 400.0, 260.0);
        let popup = ConfirmPopup::new("Move to trash?", Some("asset.bin".into()));
        let layout = popup.layout(bounds);
        let render = |opacity: f64, underlay_colour: Paint| {
            let mut cache = None;
            HeadlessSurface::render(RenderTarget::new(400.0, 260.0, 1.0), |canvas| {
                canvas.fill_rect(Rect::new(0.0, 0.0, 400.0, 260.0), underlay_colour);
                canvas.fill_rect(
                    Rect::new(layout.panel.x + 8.0, layout.panel.y + 8.0, 48.0, 24.0),
                    Paint::new(0.95, 0.2, 0.1, 1.0),
                );
                popup.paint_frosted(canvas, &layout, 11, &mut cache, opacity);
            })
            .unwrap()
        };
        let full_a = render(1.0, Paint::new(0.15, 0.2, 0.3, 1.0));
        let full_b = render(1.0, Paint::new(0.4, 0.1, 0.2, 1.0));
        let half = render(0.5, Paint::new(0.15, 0.2, 0.3, 1.0));
        let zero = render(0.0, Paint::new(0.15, 0.2, 0.3, 1.0));
        let pixel = |surface: &cairo::ImageSurface, x: i32, y: i32| -> [u8; 4] {
            let mut out = [0u8; 4];
            surface
                .with_data(|data| {
                    let index = y as usize * surface.stride() as usize + x as usize * 4;
                    out.copy_from_slice(&data[index..index + 4]);
                })
                .unwrap();
            out
        };
        let sample_x = (layout.panel.right() - 6.0) as i32;
        let sample_y = (layout.panel.bottom() - 6.0) as i32;
        assert_ne!(
            pixel(&full_a, sample_x, sample_y),
            pixel(&full_b, sample_x, sample_y),
            "underlay content bleeds through the frosted popup"
        );
        assert_ne!(
            pixel(&full_a, sample_x, sample_y),
            pixel(&zero, sample_x, sample_y)
        );
        assert_ne!(
            pixel(&full_a, sample_x, sample_y),
            pixel(&half, sample_x, sample_y)
        );
    }

    #[test]
    fn glyph_actions_glow_on_hover_and_never_paint_text_labels() {
        let bounds = Rect::new(0.0, 0.0, 620.0, 390.0);
        let mut popup = ConfirmPopup::new("Move to trash?", Some("asset.bin".into()));
        let layout = popup.layout(bounds);
        let rest = HeadlessSurface::render(RenderTarget::new(620.0, 390.0, 1.0), |canvas| {
            popup.paint(canvas, &layout)
        })
        .unwrap();
        popup.set_hover(Some(ConfirmAction::Confirm));
        let hovered = HeadlessSurface::render(RenderTarget::new(620.0, 390.0, 1.0), |canvas| {
            popup.paint(canvas, &layout)
        })
        .unwrap();
        let read_alpha = |surface: &cairo::ImageSurface| -> u8 {
            let mut out = 0u8;
            surface
                .with_data(|data| {
                    let index = (layout.confirm.y as usize + 14) * surface.stride() as usize
                        + (layout.confirm.x as usize + 14) * 4;
                    out = data[index + 3];
                })
                .unwrap();
            out
        };
        assert!(surface_differs(&rest, &hovered));
        assert!(read_alpha(&hovered) >= read_alpha(&rest));
        assert_eq!(popup.focus, ConfirmAction::Confirm);
        popup.toggle_focus();
        assert_eq!(popup.focus, ConfirmAction::Cancel);
    }

    #[test]
    fn pressed_action_glows_and_clear_transient_restores_rest_state() {
        let bounds = Rect::new(0.0, 0.0, 620.0, 390.0);
        let mut popup = ConfirmPopup::new("Move to trash?", Some("asset.bin".into()));
        let layout = popup.layout(bounds);
        let render = |popup: &ConfirmPopup| {
            HeadlessSurface::render(RenderTarget::new(620.0, 390.0, 1.0), |canvas| {
                popup.paint(canvas, &layout)
            })
            .unwrap()
        };
        let rest = render(&popup);
        popup.set_pressed(Some(ConfirmAction::Confirm));
        let pressed = render(&popup);
        assert!(surface_differs(&rest, &pressed));
        assert_eq!(popup.take_pressed(), Some(ConfirmAction::Confirm));
        assert_eq!(popup.pressed, None);
        assert!(!surface_differs(&rest, &render(&popup)));

        popup.set_hover(Some(ConfirmAction::Confirm));
        popup.set_pressed(Some(ConfirmAction::Confirm));
        popup.clear_transient();
        assert_eq!(popup.hovered, None);
        assert_eq!(popup.pressed, None);
        assert!(!surface_differs(&rest, &render(&popup)));
    }

    fn surface_differs(left: &cairo::ImageSurface, right: &cairo::ImageSurface) -> bool {
        let mut different = false;
        left.with_data(|a| {
            let _ = right.with_data(|b| {
                different = a != b;
            });
        })
        .unwrap();
        different
    }
}
