//! Places rail geometry and painting.
use super::*;

/// Place row rectangle in a places rail.
pub fn place_row_rect(rail: Rect, index: usize, scroll: f64) -> Rect {
    Rect::new(
        rail.x + 4.0,
        rail.y + 1.0 + index as f64 * PLACE_ROW_STRIDE - scroll,
        (rail.width - 9.0).max(0.0),
        PLACE_ROW_HEIGHT,
    )
}

pub fn places_content_height(count: usize) -> f64 {
    count as f64 * PLACE_ROW_STRIDE
}

pub fn places_max_scroll(count: usize, rail_height: f64) -> f64 {
    (places_content_height(count) - rail_height.max(0.0)).max(0.0)
}

pub(super) fn draw_gtk_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align: TextAlign,
) -> LayoutMetrics {
    draw_gtk_text_glow_with_colour(canvas, rect, text, style, align, None).0
}

pub(super) fn draw_gtk_text_glow_with_colour(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align: TextAlign,
    glow: Option<Paint>,
) -> (LayoutMetrics, Layout) {
    let plain = canvas.pango_layout_logical(text, style);
    let plain_metrics = canvas.layout_metrics(&plain);
    let (layout, metrics) = if text.is_empty() || plain_metrics.logical_width <= rect.width.max(0.0)
    {
        (plain, plain_metrics)
    } else {
        let mut fitted = style.clone();
        fitted.wrap_width = Some(rect.width.max(0.0));
        fitted.ellipsize = true;
        let layout = canvas.pango_layout_logical(text, &fitted);
        let metrics = canvas.layout_metrics(&layout);
        (layout, metrics)
    };
    let (pixel_w, pixel_h) = canvas.layout_pixel_size(&layout);
    let pixel_w = f64::from(pixel_w);
    let pixel_h = f64::from(pixel_h);
    let x = match align {
        TextAlign::Left => rect.x,
        TextAlign::Center => rect.x + ((rect.width - pixel_w) / 2.0).floor(),
        TextAlign::Right => rect.x + rect.width - pixel_w,
    };
    let y = rect.y + ((rect.height - pixel_h) / 2.0).floor();
    if let Some(glow_colour) = glow {
        glow::draw_text_glow(
            canvas,
            &layout,
            x,
            y,
            &metrics,
            glow_colour,
            HOVER_GLOW_BLUR,
        );
    }
    if y.fract() == 0.0 {
        let slack = if (rect.height - 30.0).abs() < 0.01 {
            0.25
        } else {
            0.05
        };
        canvas.draw_layout_clipped(
            x,
            y,
            tinshell_draw::Rect::new(-1000.0, y + metrics.ink_y + slack, 4000.0, 4000.0),
            &layout,
        );
    } else {
        canvas.draw_layout(x, y, &layout);
    }
    (metrics, layout)
}

pub(super) fn draw_place_glyph(
    canvas: &Canvas,
    ink_left: f64,
    label_y: f64,
    label_h: f64,
    glyph: &str,
    size: f64,
    colour: Paint,
) {
    let style = style_text(&UiStyle::builtin(), size, colour, TextStyleWeight::Bold);
    let layout = canvas.pango_layout_logical(glyph, &style);
    let metrics = canvas.layout_metrics(&layout);
    let x = (ink_left - metrics.ink_x).round();
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = label_y + ((label_h - f64::from(pixel_h)).max(0.0) / 2.0).floor();
    if y.fract() == 0.0 {
        canvas.draw_layout_clipped(
            x,
            y,
            tinshell_draw::Rect::new(-1000.0, y + metrics.ink_y + 0.05, 4000.0, 4000.0),
            &layout,
        );
    } else {
        canvas.draw_layout(x, y, &layout);
    }
}

/// Geometry, scroll and hover state for a places rail.
pub struct PlacesRailSpec<'a> {
    pub rail: Rect,
    pub places: &'a [PlaceRow],
    pub scroll: f64,
    pub hovered: Option<usize>,
    pub palette: PlacesPalette,
}

/// Paint a scrollable places rail and return visible row hit rectangles.
pub fn draw_places_rail(
    canvas: &Canvas,
    style: &UiStyle,
    rail: PlacesRailSpec<'_>,
) -> Vec<(Rect, usize)> {
    draw_places_rail_active(canvas, style, rail, None)
}

/// Paint a scrollable places rail with an optional current/active row rendered
/// in selection-colour ink and glow, matching Files focused-row conventions.
pub fn draw_places_rail_active(
    canvas: &Canvas,
    style: &UiStyle,
    spec: PlacesRailSpec<'_>,
    active: Option<usize>,
) -> Vec<(Rect, usize)> {
    let PlacesRailSpec {
        rail,
        places,
        scroll,
        hovered,
        palette,
    } = spec;
    let max_scroll = places_max_scroll(places.len(), rail.height);
    let scroll = scroll.clamp(0.0, max_scroll);
    let mut hits = Vec::new();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rail.x, rail.y, rail.width.max(0.0), rail.height.max(0.0));
    cr.clip();
    for (index, place) in places.iter().enumerate() {
        let row = place_row_rect(rail, index, scroll);
        if row.bottom() < rail.y || row.y > rail.bottom() {
            continue;
        }
        let is_active = active == Some(index);
        let is_hovered = hovered == Some(index);
        let ink = if is_active {
            palette.selection
        } else {
            palette.ink
        };
        let icon = if is_active {
            palette.selection
        } else {
            palette.icon
        };
        let glow_colour = if is_active {
            Some(palette.selection)
        } else if is_hovered {
            Some(HOVER_GLOW_COLOUR)
        } else {
            None
        };
        if let Some(glow_colour) = glow_colour {
            let glyph_style =
                style_text(style, palette.font_size, glow_colour, TextStyleWeight::Bold);
            let glyph_layout = canvas.pango_layout_logical(&place.glyph, &glyph_style);
            let glyph_metrics = canvas.layout_metrics(&glyph_layout);
            let glyph_x = ((row.x + 11.0) - glyph_metrics.ink_x).round();
            let (_, pixel_h) = canvas.layout_pixel_size(&glyph_layout);
            let glyph_y = row.y + 4.0 + ((18.0 - f64::from(pixel_h)).max(0.0) / 2.0).floor();
            glow::draw_text_glow(
                canvas,
                &glyph_layout,
                glyph_x,
                glyph_y,
                &glyph_metrics,
                glow_colour,
                HOVER_GLOW_BLUR,
            );
        }
        draw_place_glyph(
            canvas,
            row.x + 11.0,
            row.y + 4.0,
            18.0,
            &place.glyph,
            palette.font_size,
            icon,
        );
        let label = Rect::new(row.x + 32.0, row.y + 4.0, 103.0, 18.0);
        let label_style = style_text(style, palette.font_size, ink, TextStyleWeight::Normal);
        let _ = draw_gtk_text_glow_with_colour(
            canvas,
            label,
            &place.label,
            &label_style,
            TextAlign::Left,
            glow_colour,
        );
        hits.push((row, index));
    }
    let _ = cr.restore();
    if places_content_height(places.len()) > rail.height && max_scroll > 0.0 {
        let track = Rect::new(rail.x + rail.width - 4.0, rail.y, 2.0, rail.height);
        let length = (track.height * rail.height / places_content_height(places.len()))
            .floor()
            .max(2.0)
            .min(track.height);
        let travel = (track.height - length).max(0.0);
        let offset = ((scroll / max_scroll) * travel).floor();
        crate::scroll::draw_overlay_scrollbar(
            canvas,
            Rect::new(track.x, track.y + offset, track.width, length),
            false,
        );
    }
    hits
}
