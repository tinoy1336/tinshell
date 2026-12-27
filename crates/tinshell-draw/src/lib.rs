//! Cairo and Pango drawing primitives for tinshell v2.
//!
//! Shapes, rounded rectangles, rings, gradients, opacity groups and text use
//! the system Cairo and Pango libraries. Ring geometry follows the applet
//! drawing helpers: rings sweep clockwise from the top, and overlapping rings
//! split into non-overlapping bands with screen-blended colours.
//!
//! Frost blur is compositor side. `Frost` carries the radius and ignore-alpha
//! values a glass surface requests, and `fill_frost` paints its translucent
//! fill.

use std::f64::consts::{PI, TAU};

use cairo::{
    Context, Error as CairoError, Format, ImageSurface, LineCap, LinearGradient, Operator,
};
use pango::{AttrColor, AttrList, EllipsizeMode, FontDescription, Layout, Weight};
use pangocairo::functions::{create_context, show_layout};
use tinshell_theme::{Colour, FONT_FAMILY};

pub mod caret;

/// Straight alpha colour with 0..1 channels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Paint {
    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    pub fn from_rgb8(r: u8, g: u8, b: u8, a: f64) -> Self {
        Self {
            r: f64::from(r) / 255.0,
            g: f64::from(g) / 255.0,
            b: f64::from(b) / 255.0,
            a,
        }
    }

    pub fn with_alpha(mut self, alpha: f64) -> Self {
        self.a = alpha;
        self
    }

    fn apply(self, cr: &Context) {
        cr.set_source_rgba(self.r, self.g, self.b, self.a);
    }
}

impl From<Colour> for Paint {
    fn from(colour: Colour) -> Self {
        let (r, g, b, a) = colour.channels();
        Self { r, g, b, a }
    }
}

/// Axis-aligned rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> f64 {
        self.x + self.width
    }

    pub const fn bottom(self) -> f64 {
        self.y + self.height
    }
}

/// Point in surface coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// Corner radii for a rounded rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CornerRadii {
    pub top_left: f64,
    pub top_right: f64,
    pub bottom_right: f64,
    pub bottom_left: f64,
}

impl CornerRadii {
    pub const fn uniform(radius: f64) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    pub const fn zero() -> Self {
        Self::uniform(0.0)
    }
}

/// Stroke cap style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineCapStyle {
    Butt,
    Round,
    Square,
}

impl LineCapStyle {
    fn to_cairo(self) -> LineCap {
        match self {
            LineCapStyle::Butt => LineCap::Butt,
            LineCapStyle::Round => LineCap::Round,
            LineCapStyle::Square => LineCap::Square,
        }
    }
}

/// One colour stop in a linear gradient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    pub offset: f64,
    pub colour: Paint,
}

impl GradientStop {
    pub const fn new(offset: f64, colour: Paint) -> Self {
        Self { offset, colour }
    }
}

/// Non-overlapping ring arc segment. Angles are percentages from the top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RingSpec {
    pub start: f64,
    pub end: f64,
    pub colour: Paint,
}

/// Ring sharing a start angle with other rings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlapRing {
    pub value: f64,
    pub colour: Paint,
    pub radius_offset: f64,
    pub thickness: Option<f64>,
}

/// A ring radius group and its resolved segments.
#[derive(Debug, Clone, PartialEq)]
pub struct RingGroup {
    pub radius: f64,
    pub thickness: f64,
    pub segments: Vec<RingSpec>,
}

/// Compositor blur request painted under a translucent glass fill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frost {
    pub colour: Paint,
    pub radius: f64,
    pub ignore_alpha: f64,
}

/// An outset box shadow drawn the way Gtk's Cairo renderer draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GskShadow {
    pub offset_x: f64,
    pub offset_y: f64,
    pub spread: f64,
    pub blur_radius: f64,
    pub colour: Paint,
}

/// Font weight for drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextStyleWeight {
    Normal,
    SemiBold,
    Bold,
}

/// Text style for Pango layout.
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    pub family: String,
    pub size_px: f64,
    pub colour: Paint,
    pub weight: TextStyleWeight,
    pub ellipsize: bool,
    pub wrap_width: Option<f64>,
    pub letter_spacing: f64,
}

impl TextStyle {
    /// Body text style using the suite face and token.
    pub fn new(size_px: f64, colour: impl Into<Paint>) -> Self {
        Self {
            family: FONT_FAMILY.to_string(),
            size_px,
            colour: colour.into(),
            weight: TextStyleWeight::Normal,
            ellipsize: false,
            wrap_width: None,
            letter_spacing: 0.0,
        }
    }

    pub fn bold(mut self) -> Self {
        self.weight = TextStyleWeight::Bold;
        self
    }

    pub fn semi_bold(mut self) -> Self {
        self.weight = TextStyleWeight::SemiBold;
        self
    }

    pub fn ellipsized(mut self) -> Self {
        self.ellipsize = true;
        self
    }

    pub fn with_wrap_width(mut self, width: f64) -> Self {
        self.wrap_width = Some(width);
        self
    }

    /// Extra advance between glyphs in pixels.
    pub fn with_letter_spacing(mut self, spacing: f64) -> Self {
        self.letter_spacing = spacing;
        self
    }
}

/// One byte-range override merged into an attributed text layout.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSpan {
    pub start: usize,
    pub end: usize,
    pub weight: Option<TextStyleWeight>,
    pub italic: bool,
    pub family: Option<String>,
    pub underline: bool,
    pub strikethrough: bool,
    pub size_scale: Option<f64>,
    pub colour: Option<Paint>,
}

impl TextSpan {
    pub fn new(start: usize, end: usize) -> Self {
        Self {
            start,
            end,
            weight: None,
            italic: false,
            family: None,
            underline: false,
            strikethrough: false,
            size_scale: None,
            colour: None,
        }
    }
}

/// Pango layout extents in pixels.
///
/// Horizontal fields are Pango ink and logical metrics. Vertical ink fields
/// cover the layout line box and any ink overflow, rounded outward to whole
/// logical pixels, so clipping to `y + ink_y .. y + ink_y + ink_height` keeps
/// rasterized ascenders and descenders instead of cutting their top row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutMetrics {
    pub logical_x: f64,
    pub logical_y: f64,
    pub logical_width: f64,
    pub logical_height: f64,
    pub ink_x: f64,
    pub ink_y: f64,
    pub ink_width: f64,
    pub ink_height: f64,
}

impl LayoutMetrics {
    /// Rounded horizontal adjustment that centres ink inside its logical box.
    pub fn ink_center_offset_x(&self) -> f64 {
        ((self.ink_x + self.ink_width / 2.0) - (self.logical_x + self.logical_width / 2.0)).round()
    }
}

/// Cairo toy text extents in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphExtents {
    pub x_bearing: f64,
    pub y_bearing: f64,
    pub width: f64,
    pub height: f64,
    pub x_advance: f64,
    pub y_advance: f64,
}

impl From<cairo::TextExtents> for GlyphExtents {
    fn from(extents: cairo::TextExtents) -> Self {
        Self {
            x_bearing: extents.x_bearing(),
            y_bearing: extents.y_bearing(),
            width: extents.width(),
            height: extents.height(),
            x_advance: extents.x_advance(),
            y_advance: extents.y_advance(),
        }
    }
}

/// Clamp a value to `[0, 1]`.
pub fn clamp01(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

/// Resolve a ring segment to Cairo angles, matching the v1 sweep rules.
pub fn ring_angles(start: f64, end: f64, ring_fill: f64, base_angle: f64) -> Option<(f64, f64)> {
    let fill = clamp01(ring_fill);
    if fill < 0.001 {
        return None;
    }
    let s = start.clamp(0.0, 100.0);
    let e = end.clamp(s, 100.0);
    if e <= s {
        return None;
    }
    let a1 = base_angle + (TAU * s / 100.0) * fill;
    let a2 = base_angle + (TAU * e / 100.0) * fill;
    Some((a1, a2))
}

/// Screen-equivalent blend across colours with averaged alpha.
pub fn blend_screen(colours: &[Paint]) -> Paint {
    let mut r_prod = 1.0;
    let mut g_prod = 1.0;
    let mut b_prod = 1.0;
    let mut alpha = 0.0;
    for colour in colours {
        r_prod *= 1.0 - colour.r;
        g_prod *= 1.0 - colour.g;
        b_prod *= 1.0 - colour.b;
        alpha += colour.a;
    }
    Paint::new(
        1.0 - r_prod,
        1.0 - g_prod,
        1.0 - b_prod,
        if colours.is_empty() {
            0.0
        } else {
            alpha / colours.len() as f64
        },
    )
}

/// Decompose overlapping rings into per-radius non-overlapping segments.
///
/// Groups keep first-seen radius order. Within a same-radius group, rings
/// sort by sweep value and each band carries the blend of rings reaching it.
pub fn overlap_ring_groups(
    rings: &[OverlapRing],
    radius: f64,
    default_thickness: f64,
) -> Vec<RingGroup> {
    let active: Vec<&OverlapRing> = rings
        .iter()
        .filter(|ring| ring.value > 0.0 && ring.value <= 100.0)
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    let mut groups: Vec<(f64, Vec<&OverlapRing>)> = Vec::new();
    for ring in active {
        let group_radius = radius + ring.radius_offset;
        if let Some((_, list)) = groups.iter_mut().find(|(r, _)| *r == group_radius) {
            list.push(ring);
        } else {
            groups.push((group_radius, vec![ring]));
        }
    }
    let mut result = Vec::new();
    for (group_radius, group) in groups {
        let thickness = group[0].thickness.unwrap_or(default_thickness);
        if group.len() == 1 {
            let ring = group[0];
            result.push(RingGroup {
                radius: group_radius,
                thickness,
                segments: vec![RingSpec {
                    start: 0.0,
                    end: ring.value,
                    colour: ring.colour,
                }],
            });
            continue;
        }
        let mut sorted = group.clone();
        sorted.sort_by(|a, b| a.value.total_cmp(&b.value));
        let mut segments = Vec::new();
        let mut prev = 0.0;
        for ring in &sorted {
            if ring.value <= prev {
                continue;
            }
            let contributing: Vec<Paint> = sorted
                .iter()
                .filter(|candidate| candidate.value >= ring.value)
                .map(|candidate| candidate.colour)
                .collect();
            segments.push(RingSpec {
                start: prev,
                end: ring.value,
                colour: blend_screen(&contributing),
            });
            prev = ring.value;
        }
        if !segments.is_empty() {
            result.push(RingGroup {
                radius: group_radius,
                thickness,
                segments,
            });
        }
    }
    result
}

/// Drawing context wrapper around one Cairo context.
pub struct Canvas<'a> {
    cr: &'a Context,
}

impl<'a> Canvas<'a> {
    pub fn new(cr: &'a Context) -> Self {
        Self { cr }
    }

    /// Create an ARGB32 image surface and its context.
    pub fn new_surface(width: i32, height: i32) -> Result<(ImageSurface, Context), CairoError> {
        let surface = ImageSurface::create(Format::ARgb32, width, height)?;
        let cr = Context::new(&surface)?;
        Ok((surface, cr))
    }

    /// Underlying Cairo context.
    pub fn context(&self) -> &Context {
        self.cr
    }

    /// Fill the whole target with a colour.
    pub fn clear(&self, colour: impl Into<Paint>) {
        let paint = colour.into();
        let _ = self.cr.save();
        self.cr.set_operator(Operator::Source);
        paint.apply(self.cr);
        let _ = self.cr.paint();
        let _ = self.cr.restore();
    }

    /// Fill an axis-aligned rectangle.
    pub fn fill_rect(&self, rect: Rect, colour: impl Into<Paint>) {
        colour.into().apply(self.cr);
        self.cr.rectangle(rect.x, rect.y, rect.width, rect.height);
        let _ = self.cr.fill();
    }

    /// Stroke an axis-aligned rectangle.
    pub fn stroke_rect(&self, rect: Rect, colour: impl Into<Paint>, line_width: f64) {
        colour.into().apply(self.cr);
        self.cr.set_line_width(line_width);
        self.cr.rectangle(rect.x, rect.y, rect.width, rect.height);
        let _ = self.cr.stroke();
    }

    /// Append a rounded rectangle path to the current path.
    pub fn rounded_rect_path(&self, rect: Rect, radii: CornerRadii) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let max = rect.width.min(rect.height) / 2.0;
        let tl = radii.top_left.clamp(0.0, max);
        let tr = radii.top_right.clamp(0.0, max);
        let br = radii.bottom_right.clamp(0.0, max);
        let bl = radii.bottom_left.clamp(0.0, max);
        let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);

        self.cr.new_sub_path();
        if tr > 0.0 {
            self.cr.arc(x + w - tr, y + tr, tr, -PI / 2.0, 0.0);
        } else {
            self.cr.line_to(x + w, y);
        }
        if br > 0.0 {
            self.cr.arc(x + w - br, y + h - br, br, 0.0, PI / 2.0);
        } else {
            self.cr.line_to(x + w, y + h);
        }
        if bl > 0.0 {
            self.cr.arc(x + bl, y + h - bl, bl, PI / 2.0, PI);
        } else {
            self.cr.line_to(x, y + h);
        }
        if tl > 0.0 {
            self.cr.arc(x + tl, y + tl, tl, PI, 3.0 * PI / 2.0);
        } else {
            self.cr.line_to(x, y);
        }
        self.cr.close_path();
    }

    /// Append a rounded rectangle path using Gtk's elliptical arc construction.
    pub fn gsk_rounded_rect_path(&self, rect: Rect, radii: CornerRadii) {
        fn ellipsis(cr: &Context, xc: f64, yc: f64, xr: f64, yr: f64, a1: f64, a2: f64) {
            if xr <= 0.0 || yr <= 0.0 {
                cr.line_to(xc, yc);
                return;
            }
            let saved = cr.matrix();
            cr.translate(xc, yc);
            cr.scale(xr, yr);
            cr.arc(0.0, 0.0, 1.0, a1, a2);
            cr.set_matrix(saved);
        }
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let max = rect.width.min(rect.height) / 2.0;
        let tl = radii.top_left.clamp(0.0, max);
        let tr = radii.top_right.clamp(0.0, max);
        let br = radii.bottom_right.clamp(0.0, max);
        let bl = radii.bottom_left.clamp(0.0, max);
        let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
        self.cr.new_sub_path();
        ellipsis(self.cr, x + tl, y + tl, tl, tl, PI, 1.5 * PI);
        ellipsis(self.cr, x + w - tr, y + tr, tr, tr, -PI / 2.0, 0.0);
        ellipsis(self.cr, x + w - br, y + h - br, br, br, 0.0, PI / 2.0);
        ellipsis(self.cr, x + bl, y + h - bl, bl, bl, PI / 2.0, PI);
        self.cr.close_path();
    }

    /// Fill a rounded rectangle.
    pub fn fill_rounded_rect(&self, rect: Rect, radii: CornerRadii, colour: impl Into<Paint>) {
        colour.into().apply(self.cr);
        self.cr.new_path();
        self.rounded_rect_path(rect, radii);
        let _ = self.cr.fill();
    }

    /// Fill a rounded rectangle through an 8-bit coverage mask.
    ///
    /// Gsk rounds the clip coverage before it multiplies by the colour alpha.
    /// Direct Cairo clipping keeps the fractional coverage and drops faint
    /// corner fringe pixels to zero instead of one alpha step.
    pub fn fill_rounded_rect_masked(
        &self,
        rect: Rect,
        radii: CornerRadii,
        colour: impl Into<Paint>,
    ) {
        let paint = colour.into();
        let cr = self.cr;
        let _ = cr.save();
        cr.identity_matrix();
        let Ok(extents) = cr.clip_extents() else {
            let _ = cr.restore();
            return;
        };
        let _ = cr.restore();
        let (x0, y0, x1, y1) = extents;
        let origin_x = x0.floor();
        let origin_y = y0.floor();
        let width = x1.ceil() - origin_x;
        let height = y1.ceil() - origin_y;
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let Ok(mask) = ImageSurface::create(Format::A8, width as i32, height as i32) else {
            self.fill_rounded_rect(rect, radii, paint);
            return;
        };
        let Ok(mask_cr) = Context::new(&mask) else {
            self.fill_rounded_rect(rect, radii, paint);
            return;
        };
        let mut matrix = cr.matrix();
        matrix.set_x0(matrix.x0() - origin_x);
        matrix.set_y0(matrix.y0() - origin_y);
        mask_cr.set_matrix(matrix);
        mask_cr.new_path();
        Canvas::new(&mask_cr).gsk_rounded_rect_path(rect, radii);
        mask_cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let _ = mask_cr.fill();
        let _ = cr.save();
        cr.identity_matrix();
        cr.reset_clip();
        cr.rectangle(origin_x, origin_y, width, height);
        cr.clip();
        cr.set_source_rgba(paint.r, paint.g, paint.b, paint.a);
        let _ = cr.mask_surface(&mask, origin_x, origin_y);
        let _ = cr.restore();
    }

    /// Fill the 1px (or uniform-width) border band between a rounded outline
    /// and the same outline shrunk by `width`, matching Gsk's border node.
    pub fn fill_gsk_border(
        &self,
        outline: Rect,
        radii: CornerRadii,
        width: f64,
        colour: impl Into<Paint>,
    ) {
        let paint = colour.into();
        let inside = shrink_rounded_rect(outline, radii, width, width, width, width);
        let cr = self.cr;
        let _ = cr.save();
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.new_path();
        self.gsk_rounded_rect_path(outline, radii);
        self.gsk_rounded_rect_path(inside.0, inside.1);
        paint.apply(cr);
        let _ = cr.fill();
        let _ = cr.restore();
    }

    /// Fill a zero-blur inset shadow band, matching Gsk's Cairo inset-shadow
    /// path: the outline clipped to its rounded shape with the offset box cut
    /// out even-odd.
    pub fn fill_gsk_inset_shadow(&self, outline: Rect, radii: CornerRadii, shadow: &GskShadow) {
        if shadow.colour.a <= 0.0 {
            return;
        }
        let cr = self.cr;
        let box_rect = Rect::new(
            outline.x + shadow.offset_x,
            outline.y + shadow.offset_y,
            outline.width,
            outline.height,
        );
        let (box_rect, box_radii) = shrink_rounded_rect(
            box_rect,
            radii,
            shadow.spread,
            shadow.spread,
            shadow.spread,
            shadow.spread,
        );
        let _ = cr.save();
        cr.new_path();
        self.gsk_rounded_rect_path(outline, radii);
        cr.clip();
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.new_path();
        self.gsk_rounded_rect_path(box_rect, box_radii);
        cr.rectangle(outline.x, outline.y, outline.width, outline.height);
        shadow.colour.apply(cr);
        let _ = cr.fill();
        let _ = cr.restore();
    }

    /// Draw an outset shadow behind a rounded rectangle, matching Gtk's
    /// Cairo renderer nine-part shadow with corner and side masks.
    pub fn fill_gsk_outset_shadow(&self, outline: Rect, radii: CornerRadii, shadow: &GskShadow) {
        const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;
        if shadow.colour.a <= 0.0 {
            return;
        }
        let cr = self.cr;
        let radius = shadow.blur_radius / 2.0;
        let clip_radius = (radius * GAUSSIAN_SCALE * 1.5 + 0.5).floor();
        let box_rect = Rect::new(
            outline.x + shadow.offset_x - shadow.spread,
            outline.y + shadow.offset_y - shadow.spread,
            outline.width + 2.0 * shadow.spread,
            outline.height + 2.0 * shadow.spread,
        );
        let corner_radii = [
            radii.top_left + shadow.spread,
            radii.top_right + shadow.spread,
            radii.bottom_right + shadow.spread,
            radii.bottom_left + shadow.spread,
        ];
        let clip_box = Rect::new(
            outline.x - ((clip_radius + shadow.spread - shadow.offset_x).max(0.0)).ceil(),
            outline.y - ((clip_radius + shadow.spread - shadow.offset_y).max(0.0)).ceil(),
            outline.width
                + ((clip_radius + shadow.spread - shadow.offset_x).max(0.0)).ceil()
                + ((clip_radius + shadow.spread + shadow.offset_x).max(0.0)).ceil(),
            outline.height
                + ((clip_radius + shadow.spread - shadow.offset_y).max(0.0)).ceil()
                + ((clip_radius + shadow.spread + shadow.offset_y).max(0.0)).ceil(),
        );
        if radius <= 1.0 {
            let box_radii = CornerRadii {
                top_left: corner_radii[0],
                top_right: corner_radii[1],
                bottom_right: corner_radii[2],
                bottom_left: corner_radii[3],
            };
            let _ = cr.save();
            cr.set_fill_rule(cairo::FillRule::EvenOdd);
            cr.new_path();
            Canvas::new(cr).gsk_rounded_rect_path(outline, radii);
            cr.rectangle(clip_box.x, clip_box.y, clip_box.width, clip_box.height);
            cr.clip();
            cr.set_source_rgba(
                shadow.colour.r,
                shadow.colour.g,
                shadow.colour.b,
                shadow.colour.a,
            );
            cr.new_path();
            Canvas::new(cr).gsk_rounded_rect_path(box_rect, box_radii);
            let _ = cr.fill();
            let _ = cr.restore();
            return;
        }
        let _ = cr.save();
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.new_path();
        Canvas::new(cr).gsk_rounded_rect_path(outline, radii);
        cr.rectangle(clip_box.x, clip_box.y, clip_box.width, clip_box.height);
        cr.clip();
        let base_x = (box_rect.x - clip_radius).floor() as i32;
        let base_y = (box_rect.y - clip_radius).floor() as i32;
        let base_w = (box_rect.x + box_rect.width + clip_radius).ceil() as i32 - base_x;
        let base_h = (box_rect.y + box_rect.height + clip_radius).ceil() as i32 - base_y;
        let mut remaining = vec![IRect {
            x: base_x,
            y: base_y,
            width: base_w,
            height: base_h,
        }];
        for (corner, &corner_radius) in corner_radii.iter().enumerate() {
            let left = corner == 0 || corner == 3;
            let top = corner == 0 || corner == 1;
            let mut r = corner_radius;
            if r > 0.0 {
                r = r.min(box_rect.width / 2.0).min(box_rect.height / 2.0);
            }
            let (x1, x2, x, sx) = if left {
                (
                    (box_rect.x - clip_radius).floor() as i32,
                    (box_rect.x + corner_radius + clip_radius).ceil() as i32,
                    (box_rect.x - clip_radius).floor(),
                    1.0,
                )
            } else {
                (
                    (box_rect.x + box_rect.width - corner_radius - clip_radius).floor() as i32,
                    (box_rect.x + box_rect.width + clip_radius).ceil() as i32,
                    (box_rect.x + box_rect.width + clip_radius).ceil(),
                    -1.0,
                )
            };
            let (y1, y2, y, sy) = if top {
                (
                    (box_rect.y - clip_radius).floor() as i32,
                    (box_rect.y + corner_radius + clip_radius).ceil() as i32,
                    (box_rect.y - clip_radius).floor(),
                    1.0,
                )
            } else {
                (
                    (box_rect.y + box_rect.height - corner_radius - clip_radius).floor() as i32,
                    (box_rect.y + box_rect.height + clip_radius).ceil() as i32,
                    (box_rect.y + box_rect.height + clip_radius).ceil(),
                    -1.0,
                )
            };
            let drawn = IRect {
                x: x1,
                y: y1,
                width: x2 - x1,
                height: y2 - y1,
            };
            let max_other_width = if left {
                corner_radii[1].max(corner_radii[2])
            } else {
                corner_radii[0].max(corner_radii[3])
            };
            let max_other_height = if top {
                corner_radii[2].max(corner_radii[3])
            } else {
                corner_radii[0].max(corner_radii[1])
            };
            let overlap_x = if left {
                let x3 = (box_rect.x + box_rect.width - max_other_width - clip_radius).floor();
                f64::from(x2) > x3
            } else {
                let x3 = (box_rect.x + max_other_width + clip_radius).ceil();
                x3 > f64::from(x1)
            };
            let overlap_y = if top {
                let y3 = (box_rect.y + box_rect.height - max_other_height - clip_radius).floor();
                f64::from(y2) > y3
            } else {
                let y3 = (box_rect.y + max_other_height + clip_radius).ceil();
                y3 > f64::from(y1)
            };
            let _ = cr.save();
            clip_rects(cr, &remaining);
            if overlap_x || overlap_y {
                cr.rectangle(
                    f64::from(x1),
                    f64::from(y1),
                    drawn.width as f64,
                    drawn.height as f64,
                );
                cr.clip();
                draw_gsk_shadow(
                    cr,
                    &box_rect,
                    corner_radii,
                    radius,
                    shadow.colour,
                    BlurFlags::both(),
                );
            } else {
                draw_gsk_shadow_corner(
                    cr,
                    &box_rect,
                    corner_radii,
                    radius,
                    clip_radius as i32,
                    r,
                    shadow.colour,
                    &drawn,
                    x,
                    y,
                    sx,
                    sy,
                );
            }
            let _ = cr.restore();
            remaining = subtract_rect(&remaining, drawn);
        }
        for side in 0..4 {
            let flags = match side {
                0 => BlurFlags::repeat_y(),
                2 => BlurFlags::repeat_y(),
                1 => BlurFlags::repeat_x(),
                _ => BlurFlags::repeat_x(),
            };
            let (x1, x2, y1, y2) = match side {
                0 => (
                    (box_rect.x - clip_radius).floor() as i32,
                    (box_rect.x + box_rect.width + clip_radius).ceil() as i32,
                    (box_rect.y - clip_radius).floor() as i32,
                    (box_rect.y + clip_radius).ceil() as i32,
                ),
                1 => (
                    (box_rect.x + box_rect.width - clip_radius).floor() as i32,
                    (box_rect.x + box_rect.width + clip_radius).ceil() as i32,
                    (box_rect.y - clip_radius).floor() as i32,
                    (box_rect.y + box_rect.height + clip_radius).ceil() as i32,
                ),
                2 => (
                    (box_rect.x - clip_radius).floor() as i32,
                    (box_rect.x + box_rect.width + clip_radius).ceil() as i32,
                    (box_rect.y + box_rect.height - clip_radius).floor() as i32,
                    (box_rect.y + box_rect.height + clip_radius).ceil() as i32,
                ),
                _ => (
                    (box_rect.x - clip_radius).floor() as i32,
                    (box_rect.x + clip_radius).ceil() as i32,
                    (box_rect.y - clip_radius).floor() as i32,
                    (box_rect.y + box_rect.height + clip_radius).ceil() as i32,
                ),
            };
            let drawn = IRect {
                x: x1,
                y: y1,
                width: x2 - x1,
                height: y2 - y1,
            };
            let _ = cr.save();
            clip_rects(cr, &remaining);
            cr.rectangle(
                f64::from(x1),
                f64::from(y1),
                drawn.width as f64,
                drawn.height as f64,
            );
            cr.clip();
            draw_gsk_shadow(cr, &box_rect, corner_radii, radius, shadow.colour, flags);
            let _ = cr.restore();
            remaining = subtract_rect(&remaining, drawn);
        }
        let _ = cr.save();
        clip_rects(cr, &remaining);
        draw_gsk_shadow(
            cr,
            &box_rect,
            corner_radii,
            radius,
            shadow.colour,
            BlurFlags::none(),
        );
        let _ = cr.restore();
        let _ = cr.restore();
    }

    /// Stroke a rounded rectangle.
    pub fn stroke_rounded_rect(
        &self,
        rect: Rect,
        radii: CornerRadii,
        colour: impl Into<Paint>,
        line_width: f64,
    ) {
        colour.into().apply(self.cr);
        self.cr.set_line_width(line_width);
        self.cr.new_path();
        self.rounded_rect_path(rect, radii);
        let _ = self.cr.stroke();
    }

    /// Fill a circle.
    pub fn fill_circle(&self, cx: f64, cy: f64, radius: f64, colour: impl Into<Paint>) {
        colour.into().apply(self.cr);
        self.cr.new_path();
        self.cr.arc(cx, cy, radius, 0.0, TAU);
        let _ = self.cr.fill();
    }

    /// Stroke a circle.
    pub fn stroke_circle(
        &self,
        cx: f64,
        cy: f64,
        radius: f64,
        colour: impl Into<Paint>,
        line_width: f64,
    ) {
        colour.into().apply(self.cr);
        self.cr.set_line_width(line_width);
        self.cr.new_path();
        self.cr.arc(cx, cy, radius, 0.0, TAU);
        let _ = self.cr.stroke();
    }

    /// Stroke one arc segment.
    #[allow(clippy::too_many_arguments)]
    pub fn stroke_arc(
        &self,
        cx: f64,
        cy: f64,
        radius: f64,
        angle_start: f64,
        angle_end: f64,
        colour: impl Into<Paint>,
        line_width: f64,
        cap: LineCapStyle,
    ) {
        colour.into().apply(self.cr);
        self.cr.set_line_width(line_width);
        self.cr.set_line_cap(cap.to_cairo());
        self.cr.new_path();
        self.cr.arc(cx, cy, radius, angle_start, angle_end);
        let _ = self.cr.stroke();
    }

    /// Stroke one straight line segment.
    pub fn stroke_line(
        &self,
        from: Point,
        to: Point,
        colour: impl Into<Paint>,
        line_width: f64,
        cap: LineCapStyle,
    ) {
        colour.into().apply(self.cr);
        self.cr.set_line_width(line_width);
        self.cr.set_line_cap(cap.to_cairo());
        self.cr.new_path();
        self.cr.move_to(from.x, from.y);
        self.cr.line_to(to.x, to.y);
        let _ = self.cr.stroke();
    }

    /// Fill a rectangle with a linear gradient.
    pub fn fill_rect_linear_gradient(
        &self,
        rect: Rect,
        start: Point,
        end: Point,
        stops: &[GradientStop],
    ) {
        let gradient = LinearGradient::new(start.x, start.y, end.x, end.y);
        for stop in stops {
            gradient.add_color_stop_rgba(
                stop.offset,
                stop.colour.r,
                stop.colour.g,
                stop.colour.b,
                stop.colour.a,
            );
        }
        let _ = self.cr.save();
        self.cr.rectangle(rect.x, rect.y, rect.width, rect.height);
        self.cr.clip();
        let _ = self.cr.set_source(&gradient);
        let _ = self.cr.paint();
        let _ = self.cr.restore();
    }

    /// Fill a rounded rectangle with a linear gradient.
    pub fn fill_rounded_rect_linear_gradient(
        &self,
        rect: Rect,
        radii: CornerRadii,
        start: Point,
        end: Point,
        stops: &[GradientStop],
    ) {
        let gradient = LinearGradient::new(start.x, start.y, end.x, end.y);
        for stop in stops {
            gradient.add_color_stop_rgba(
                stop.offset,
                stop.colour.r,
                stop.colour.g,
                stop.colour.b,
                stop.colour.a,
            );
        }
        let _ = self.cr.save();
        self.cr.new_path();
        self.rounded_rect_path(rect, radii);
        self.cr.clip();
        let _ = self.cr.set_source(&gradient);
        let _ = self.cr.paint();
        let _ = self.cr.restore();
    }

    /// Draw non-overlapping ring arcs in declaration order.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_rings(
        &self,
        cx: f64,
        cy: f64,
        radius: f64,
        thickness: f64,
        rings: &[RingSpec],
        ring_fill: f64,
        cap: LineCapStyle,
    ) {
        if clamp01(ring_fill) < 0.001 {
            return;
        }
        self.cr.set_line_width(thickness);
        self.cr.set_line_cap(cap.to_cairo());
        for ring in rings {
            if let Some((a1, a2)) = ring_angles(ring.start, ring.end, ring_fill, -PI / 2.0) {
                ring.colour.apply(self.cr);
                self.cr.new_path();
                self.cr.arc(cx, cy, radius, a1, a2);
                let _ = self.cr.stroke();
            }
        }
    }

    /// Draw overlapping rings sharing a start angle.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_overlap_rings(
        &self,
        cx: f64,
        cy: f64,
        radius: f64,
        thickness: f64,
        rings: &[OverlapRing],
        ring_fill: f64,
        base_angle: f64,
    ) {
        if clamp01(ring_fill) < 0.001 {
            return;
        }
        for group in overlap_ring_groups(rings, radius, thickness) {
            self.cr.set_line_width(group.thickness);
            self.cr.set_line_cap(LineCap::Butt);
            for segment in &group.segments {
                if let Some((a1, a2)) =
                    ring_angles(segment.start, segment.end, ring_fill, base_angle)
                {
                    segment.colour.apply(self.cr);
                    self.cr.new_path();
                    self.cr.arc(cx, cy, group.radius, a1, a2);
                    let _ = self.cr.stroke();
                }
            }
        }
    }

    /// Draw a closure into an offscreen group and composite it at `alpha`.
    pub fn paint_group(&self, alpha: f64, draw: impl FnOnce(&Canvas)) {
        self.cr.push_group();
        draw(&Canvas::new(self.cr));
        let _ = self.cr.pop_group_to_source();
        let _ = self.cr.paint_with_alpha(alpha);
    }

    /// Draw a closure into a clipped offscreen image and apply a brightness
    /// filter through an 8-bit unpremultiplied matrix pass.
    pub fn paint_brightness(&self, clip: Rect, factor: f64, draw: impl FnOnce(&Canvas)) {
        if !factor.is_finite() || factor == 1.0 {
            draw(self);
            return;
        }
        let cr = self.cr;
        let (x0, y0) = cr.user_to_device(clip.x, clip.y);
        let (x1, y1) = cr.user_to_device(clip.x + clip.width, clip.y + clip.height);
        let left = x0.floor();
        let top = y0.floor();
        let width = (x1.ceil() - left).max(1.0) as i32;
        let height = (y1.ceil() - top).max(1.0) as i32;
        let mut surface = match ImageSurface::create(Format::ARgb32, width, height) {
            Ok(surface) => surface,
            Err(_) => {
                draw(self);
                return;
            }
        };
        let matrix = cr.matrix();
        let local = cairo::Matrix::new(
            matrix.xx(),
            matrix.yx(),
            matrix.xy(),
            matrix.yy(),
            matrix.x0() - left,
            matrix.y0() - top,
        );
        {
            let group_cr = Context::new(&surface).expect("image context");
            group_cr.set_matrix(local);
            group_cr.set_operator(Operator::Source);
            group_cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = group_cr.paint();
            group_cr.set_operator(Operator::Over);
            draw(&Canvas::new(&group_cr));
        }
        apply_brightness_surface(&mut surface, factor);
        let _ = cr.save();
        cr.new_path();
        cr.rectangle(clip.x, clip.y, clip.width, clip.height);
        cr.clip();
        let _ = cr.set_source_surface(&surface, 0.0, 0.0);
        let pattern = cr.source();
        pattern.set_matrix(local);
        let _ = cr.set_source(&pattern);
        let _ = cr.paint();
        let _ = cr.restore();
    }

    /// Mark the target dirty for a widget with backdrop blur.
    /// Gtk draws a transparent blur pass before the widget's shadow and
    /// background; pixels do not change, but Cairo leaves its clear fast path.
    pub fn mark_backdrop_filter(&self) {
        self.cr.target().mark_dirty();
    }

    /// Paint a translucent glass fill and return its blur request.
    pub fn fill_frost(&self, rect: Rect, radii: CornerRadii, frost: &Frost) -> Frost {
        self.fill_rounded_rect(rect, radii, frost.colour);
        *frost
    }

    fn apply_toy_font(&self, family: &str, size_px: f64, weight: TextStyleWeight) {
        let cairo_weight = match weight {
            TextStyleWeight::Normal => cairo::FontWeight::Normal,
            TextStyleWeight::SemiBold | TextStyleWeight::Bold => cairo::FontWeight::Bold,
        };
        self.cr
            .select_font_face(family, cairo::FontSlant::Normal, cairo_weight);
        self.cr.set_font_size(size_px);
    }

    fn digit_origin_x(&self, cx: f64, text: &str) -> Result<f64, CairoError> {
        let reference = (!text.is_empty() && text.chars().all(|c| c.is_ascii_digit()))
            .then(|| "0".repeat(text.chars().count()));
        let extents: GlyphExtents = match reference.as_deref() {
            Some(reference) => self.cr.text_extents(reference)?.into(),
            None => self.cr.text_extents(text)?.into(),
        };
        Ok(cx - extents.width / 2.0 - extents.x_bearing)
    }

    fn paint_glyph_run(
        &self,
        tx: f64,
        ty: f64,
        text: &str,
        colour: Paint,
        shadow: Option<(Paint, f64)>,
    ) -> Result<(), CairoError> {
        if let Some((shadow_colour, offset)) = shadow {
            shadow_colour.apply(self.cr);
            self.cr.new_path();
            let _ = self.cr.save();
            self.cr.translate(tx + offset, ty + offset);
            self.cr.show_text(text)?;
            let _ = self.cr.restore();
            self.cr.new_path();
        }
        colour.apply(self.cr);
        let _ = self.cr.save();
        self.cr.new_path();
        self.cr.translate(tx, ty);
        self.cr.show_text(text)?;
        let _ = self.cr.restore();
        Ok(())
    }

    /// Draw a glyph centred with Cairo toy text metrics.
    ///
    /// Returns the text extents used for centring. Shadow is drawn first at
    /// the same offset as the suite text shadow.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glyph(
        &self,
        cx: f64,
        cy: f64,
        text: &str,
        family: &str,
        size_px: f64,
        colour: impl Into<Paint>,
        weight: TextStyleWeight,
        shadow: Option<(Paint, f64)>,
    ) -> Result<GlyphExtents, CairoError> {
        self.apply_toy_font(family, size_px, weight);
        let extents: GlyphExtents = self.cr.text_extents(text)?.into();
        let tx = cx - extents.width / 2.0 - extents.x_bearing;
        let ty = cy - extents.height / 2.0 - extents.y_bearing;
        self.paint_glyph_run(tx, ty, text, colour.into(), shadow)?;
        Ok(extents)
    }

    /// Draw a numeric readout centred on a fixed tabular cell.
    ///
    /// Digit ink widths vary with the glyph, so the horizontal origin comes
    /// from a reference string of zeros with the same length. Non-digit text
    /// falls back to ink centring.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_digits(
        &self,
        cx: f64,
        cy: f64,
        text: &str,
        family: &str,
        size_px: f64,
        colour: impl Into<Paint>,
        weight: TextStyleWeight,
        shadow: Option<(Paint, f64)>,
    ) -> Result<GlyphExtents, CairoError> {
        self.apply_toy_font(family, size_px, weight);
        let extents: GlyphExtents = self.cr.text_extents(text)?.into();
        let tx = self.digit_origin_x(cx, text)?;
        let ty = cy - extents.height / 2.0 - extents.y_bearing;
        self.paint_glyph_run(tx, ty, text, colour.into(), shadow)?;
        Ok(extents)
    }

    /// Draw a glyph centred in `bounds`, recorded into a surface sized to the
    /// widget box before compositing. The box clips the glyph and keeps its
    /// rasterisation identical to a Cairo node drawn under the scene scale.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glyph_boxed(
        &self,
        bounds: Rect,
        text: &str,
        family: &str,
        size_px: f64,
        colour: impl Into<Paint>,
        weight: TextStyleWeight,
    ) -> Result<GlyphExtents, CairoError> {
        let cairo_weight = match weight {
            TextStyleWeight::Normal => cairo::FontWeight::Normal,
            TextStyleWeight::SemiBold | TextStyleWeight::Bold => cairo::FontWeight::Bold,
        };
        let (surface, probe_cr) = Self::new_surface(1, 1)?;
        let probe = Canvas::new(&probe_cr);
        probe
            .cr
            .select_font_face(family, cairo::FontSlant::Normal, cairo_weight);
        probe.cr.set_font_size(size_px);
        let extents: GlyphExtents = probe.cr.text_extents(text)?.into();
        drop(surface);
        let cx = bounds.x + bounds.width / 2.0;
        let cy = bounds.y + bounds.height / 2.0;
        let tx = cx - extents.width / 2.0 - extents.x_bearing;
        let ty = cy - extents.height / 2.0 - extents.y_bearing;
        let recording = cairo::RecordingSurface::create(
            cairo::Content::ColorAlpha,
            Some(cairo::Rectangle::new(
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
            )),
        )?;
        {
            let cr = Context::new(&recording)?;
            cr.select_font_face(family, cairo::FontSlant::Normal, cairo_weight);
            cr.set_font_size(size_px);
            colour.into().apply(&cr);
            cr.move_to(tx, ty);
            cr.show_text(text)?;
        }
        self.cr.set_source_surface(&recording, 0.0, 0.0)?;
        self.cr.paint()?;
        Ok(extents)
    }

    /// Build a Pango layout with attribute-sized text in pixels.
    pub fn pango_layout(&self, text: &str, style: &TextStyle) -> Layout {
        let context = create_context(self.cr);
        build_layout(&context, text, style)
    }

    /// Build a Pango layout scaled at one logical pixel per unit. GTK lays out
    /// text before applying the surface scale factor, so the layout metrics
    /// come from an unscaled context and only the draw is scaled.
    pub fn pango_layout_logical(&self, text: &str, style: &TextStyle) -> Layout {
        self.pango_layout_attributed_logical(text, style, &[])
    }

    /// Build a logical Pango layout with style spans merged over the base style.
    pub fn pango_layout_attributed_logical(
        &self,
        text: &str,
        style: &TextStyle,
        spans: &[TextSpan],
    ) -> Layout {
        let surface = ImageSurface::create(Format::ARgb32, 1, 1)
            .expect("one pixel image surface should be creatable");
        let cr = Context::new(&surface).expect("cairo context should be creatable");
        let context = create_context(&cr);
        let options = pango_font_options();
        pangocairo::functions::context_set_font_options(&context, Some(&options));
        build_layout_with_spans(&context, text, style, spans)
    }

    /// Draw a prepared Pango layout at `(x, y)`.
    ///
    /// The origin goes through the context matrix rather than a path point so
    /// the glyph baseline is quantized once, as Gsk's Cairo renderer does.
    pub fn draw_layout(&self, x: f64, y: f64, layout: &Layout) {
        let options = pango_font_options();
        self.cr.set_font_options(&options);
        let _ = self.cr.save();
        self.cr.new_path();
        self.cr.translate(x, y);
        show_layout(self.cr, layout);
        let _ = self.cr.restore();
    }

    /// Draw a prepared Pango layout clipped to a rectangle.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_layout_clipped(
        &self,
        x: f64,
        y: f64,
        clip_x: f64,
        clip_y: f64,
        clip_width: f64,
        clip_height: f64,
        layout: &Layout,
    ) {
        let _ = self.cr.save();
        self.cr
            .rectangle(clip_x, clip_y, clip_width.max(0.0), clip_height.max(0.0));
        self.cr.clip();
        self.draw_layout(x, y, layout);
        let _ = self.cr.restore();
    }

    /// Integer logical size of a Pango layout, matching
    /// `pango_layout_get_pixel_extents`.
    pub fn layout_pixel_size(&self, layout: &Layout) -> (i32, i32) {
        let (_, logical) = layout.pixel_extents();
        (logical.width(), logical.height())
    }

    /// Logical width of each line in a Pango layout, in pixels.
    pub fn layout_line_widths(&self, layout: &Layout) -> Vec<f64> {
        let scale = f64::from(pango::SCALE);
        layout
            .lines()
            .iter()
            .map(|line| f64::from(line.extents().1.width()) / scale)
            .collect()
    }

    /// Measure a Pango layout extents in pixels.
    pub fn layout_metrics(&self, layout: &Layout) -> LayoutMetrics {
        let (ink, logical) = layout.extents();
        let scale = f64::from(pango::SCALE);
        let ink_top = f64::from(ink.y()) / scale;
        let ink_bottom = f64::from(ink.y() + ink.height()) / scale;
        let logical_top = f64::from(logical.y()) / scale;
        let logical_bottom = f64::from(logical.y() + logical.height()) / scale;
        let paint_top = ink_top.min(logical_top).floor();
        let paint_bottom = ink_bottom.max(logical_bottom).ceil();
        LayoutMetrics {
            logical_x: f64::from(logical.x()) / scale,
            logical_y: f64::from(logical.y()) / scale,
            logical_width: f64::from(logical.width()) / scale,
            logical_height: f64::from(logical.height()) / scale,
            ink_x: f64::from(ink.x()) / scale,
            ink_y: paint_top,
            ink_width: f64::from(ink.width()) / scale,
            ink_height: (paint_bottom - paint_top).max(0.0),
        }
    }

    /// Draw a Pango layout at `(x, y)` and return its metrics.
    pub fn draw_text(&self, x: f64, y: f64, text: &str, style: &TextStyle) -> LayoutMetrics {
        let layout = self.pango_layout(text, style);
        let metrics = self.layout_metrics(&layout);
        self.draw_layout(x, y, &layout);
        metrics
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

fn shrink_rounded_rect(
    rect: Rect,
    radii: CornerRadii,
    top: f64,
    right: f64,
    bottom: f64,
    left: f64,
) -> (Rect, CornerRadii) {
    let shrink = |radius: f64, horizontal: f64, vertical: f64| {
        if radius <= 0.0 {
            return 0.0;
        }
        let w = radius - horizontal;
        let h = radius - vertical;
        if w <= 0.0 || h <= 0.0 { 0.0 } else { w.min(h) }
    };
    let out = Rect::new(
        rect.x + left,
        rect.y + top,
        rect.width - left - right,
        rect.height - top - bottom,
    );
    let max = out.width.min(out.height) / 2.0;
    let clamp = |v: f64| v.clamp(0.0, max);
    let r = CornerRadii {
        top_left: clamp(shrink(radii.top_left, left, top)),
        top_right: clamp(shrink(radii.top_right, right, top)),
        bottom_right: clamp(shrink(radii.bottom_right, right, bottom)),
        bottom_left: clamp(shrink(radii.bottom_left, left, bottom)),
    };
    (out, r)
}

fn subtract_rect(region: &[IRect], cut: IRect) -> Vec<IRect> {
    let mut out = Vec::new();
    let cx1 = cut.x;
    let cy1 = cut.y;
    let cx2 = cut.x + cut.width;
    let cy2 = cut.y + cut.height;
    for r in region {
        let x1 = r.x;
        let y1 = r.y;
        let x2 = r.x + r.width;
        let y2 = r.y + r.height;
        if cx2 <= x1 || cx1 >= x2 || cy2 <= y1 || cy1 >= y2 {
            out.push(*r);
            continue;
        }
        if cy1 > y1 {
            out.push(IRect {
                x: x1,
                y: y1,
                width: x2 - x1,
                height: cy1 - y1,
            });
        }
        if cy2 < y2 {
            out.push(IRect {
                x: x1,
                y: cy2,
                width: x2 - x1,
                height: y2 - cy2,
            });
        }
        let my1 = y1.max(cy1);
        let my2 = y2.min(cy2);
        if my2 <= my1 {
            continue;
        }
        if cx1 > x1 {
            out.push(IRect {
                x: x1,
                y: my1,
                width: cx1 - x1,
                height: my2 - my1,
            });
        }
        if cx2 < x2 {
            out.push(IRect {
                x: cx2,
                y: my1,
                width: x2 - cx2,
                height: my2 - my1,
            });
        }
    }
    out.into_iter()
        .filter(|rect| rect.width > 0 && rect.height > 0)
        .collect()
}

fn clip_rects(cr: &Context, rects: &[IRect]) {
    cr.new_path();
    if rects.is_empty() {
        cr.rectangle(0.0, 0.0, 0.0, 0.0);
    } else {
        for rect in rects {
            cr.rectangle(
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            );
        }
    }
    cr.clip();
}

#[derive(Clone, Copy)]
struct BlurFlags {
    x: bool,
    y: bool,
    repeat: bool,
}

impl BlurFlags {
    fn none() -> Self {
        Self {
            x: false,
            y: false,
            repeat: false,
        }
    }

    fn both() -> Self {
        Self {
            x: true,
            y: true,
            repeat: false,
        }
    }

    fn repeat_x() -> Self {
        Self {
            x: true,
            y: false,
            repeat: true,
        }
    }

    fn repeat_y() -> Self {
        Self {
            x: false,
            y: true,
            repeat: true,
        }
    }
}

fn blur_compute_pixels(radius: f64) -> f64 {
    const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;
    (radius * GAUSSIAN_SCALE * 1.5 + 0.5).floor()
}

fn apply_current_scale(cr: &Context, x_scale: &mut f64, y_scale: &mut f64) {
    let matrix = cr.matrix();
    let (sx, sy) = if matrix.xx() != 0.0 || matrix.yx() != 0.0 {
        let xs = (matrix.xx() * matrix.xx() + matrix.yx() * matrix.yx()).sqrt();
        let ys = (matrix.xx() * matrix.yy() - matrix.yx() * matrix.xy()) / xs;
        (xs, ys)
    } else if matrix.xy() != 0.0 || matrix.yy() != 0.0 {
        let ys = (matrix.xy() * matrix.xy() + matrix.yy() * matrix.yy()).sqrt();
        let xs = (matrix.xx() * matrix.yy() - matrix.yx() * matrix.xy()) / ys;
        (xs, ys)
    } else {
        return;
    };
    *x_scale *= sx.abs();
    *y_scale *= sy.abs();
}

#[allow(clippy::too_many_arguments)]
fn draw_gsk_shadow_corner(
    cr: &Context,
    box_rect: &Rect,
    corner_radii: [f64; 4],
    radius: f64,
    _clip_radius: i32,
    corner_radius: f64,
    colour: Paint,
    drawn: &IRect,
    x: f64,
    y: f64,
    sx: f64,
    sy: f64,
) {
    let clip_radius = blur_compute_pixels(radius);
    cr.rectangle(
        f64::from(drawn.x),
        f64::from(drawn.y),
        drawn.width as f64,
        drawn.height as f64,
    );
    cr.clip();
    let mask_w = drawn.width + clip_radius as i32;
    let mask_h = drawn.height + clip_radius as i32;
    if mask_w <= 0 || mask_h <= 0 {
        return;
    }
    let Ok(mut mask) = ImageSurface::create(Format::A8, mask_w, mask_h) else {
        return;
    };
    {
        let Ok(mask_cr) = Context::new(&mask) else {
            return;
        };
        let corner_box = Rect::new(
            clip_radius,
            clip_radius,
            2.0 * drawn.width as f64,
            2.0 * drawn.height as f64,
        );
        let radii = CornerRadii {
            top_left: corner_radius,
            top_right: 0.0,
            bottom_right: 0.0,
            bottom_left: 0.0,
        };
        mask_cr.new_path();
        Canvas::new(&mask_cr).gsk_rounded_rect_path(corner_box, radii);
        mask_cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let _ = mask_cr.fill();
    }
    mask.flush();
    let int_radius = radius as i32;
    if int_radius > 1 {
        let stride = mask.stride() as usize;
        let height_px = mask.height() as usize;
        if let Ok(mut data) = mask.data() {
            box_blur(data.as_mut(), stride, height_px, int_radius);
        }
        mask.mark_dirty();
    }
    let pattern = cairo::SurfacePattern::create(&mask);
    let mut matrix = cairo::Matrix::identity();
    matrix.scale(sx, sy);
    matrix.translate(-x, -y);
    pattern.set_matrix(matrix);
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    let _ = cr.mask(&pattern);
    let _ = (box_rect, corner_radii);
}

fn draw_gsk_shadow(
    cr: &Context,
    box_rect: &Rect,
    corner_radii: [f64; 4],
    radius: f64,
    colour: Paint,
    flags: BlurFlags,
) {
    let radii = CornerRadii {
        top_left: corner_radii[0],
        top_right: corner_radii[1],
        bottom_right: corner_radii[2],
        bottom_left: corner_radii[3],
    };
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    if radius <= 1.0 || (!flags.x && !flags.y) {
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.new_path();
        Canvas::new(cr).gsk_rounded_rect_path(*box_rect, radii);
        let _ = cr.fill();
        return;
    }
    let Ok((clip_x1, clip_y1, clip_x2, clip_y2)) = cr.clip_extents() else {
        return;
    };
    let clip_radius = blur_compute_pixels(radius);
    let (mut x_scale, mut y_scale) = cr.target().device_scale();
    apply_current_scale(cr, &mut x_scale, &mut y_scale);
    let mut clip_width =
        x_scale * (clip_x2 - clip_x1 + if flags.x { 2.0 * clip_radius } else { 0.0 });
    let mut clip_height =
        y_scale * (clip_y2 - clip_y1 + if flags.y { 2.0 * clip_radius } else { 0.0 });
    if flags.repeat {
        if !flags.x {
            clip_width = 1.0;
        }
        if !flags.y {
            clip_height = 1.0;
        }
    }
    let width = (clip_width as i32).max(1);
    let height = (clip_height as i32).max(1);
    let Ok(mut mask) = ImageSurface::create(Format::A8, width, height) else {
        return;
    };
    mask.set_device_scale(x_scale, y_scale);
    mask.set_device_offset(
        x_scale * (if flags.x { clip_radius } else { 0.0 } - clip_x1),
        y_scale * (if flags.y { clip_radius } else { 0.0 } - clip_y1),
    );
    {
        let Ok(mask_cr) = Context::new(&mask) else {
            return;
        };
        mask_cr.set_fill_rule(cairo::FillRule::EvenOdd);
        Canvas::new(&mask_cr).gsk_rounded_rect_path(*box_rect, radii);
        mask_cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let _ = mask_cr.fill();
    }
    mask.flush();
    let scaled_radius = ((x_scale + 0.0001) * radius).round() as i32;
    if scaled_radius > 1 {
        let stride = mask.stride() as usize;
        let height_px = mask.height() as usize;
        if let Ok(mut data) = mask.data() {
            box_blur_flags(
                data.as_mut(),
                stride,
                height_px,
                scaled_radius,
                flags.x,
                flags.y,
            );
        }
        mask.mark_dirty();
    }
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    if flags.repeat {
        let pattern = cairo::SurfacePattern::create(&mask);
        pattern.set_extend(cairo::Extend::Repeat);
        let _ = cr.mask(&pattern);
    } else {
        let _ = cr.mask_surface(&mask, 0.0, 0.0);
    }
}

fn box_blur(buffer: &mut [u8], stride: usize, height: usize, radius: i32) {
    box_blur_flags(buffer, stride, height, radius, true, true);
}

fn box_blur_flags(
    buffer: &mut [u8],
    stride: usize,
    height: usize,
    radius: i32,
    blur_x: bool,
    blur_y: bool,
) {
    if radius <= 1 || stride == 0 || height == 0 || (!blur_x && !blur_y) {
        return;
    }
    const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;
    let d = (GAUSSIAN_SCALE * f64::from(radius)) as usize;
    if d == 0 {
        return;
    }
    let width = stride;
    let mut flipped = vec![0u8; width * height];
    if blur_y {
        flip_buffer(&mut flipped, buffer, width, height);
        blur_rows(&mut flipped, buffer, height, width, d);
        flip_buffer(buffer, &flipped, height, width);
    }
    if blur_x {
        blur_rows(buffer, &mut flipped, width, height, d);
    }
}

fn flip_buffer(dst: &mut [u8], src: &[u8], width: usize, height: usize) {
    for y in 0..height {
        for x in 0..width {
            dst[x * height + y] = src[y * width + x];
        }
    }
}

fn blur_rows(dst: &mut [u8], tmp: &mut [u8], width: usize, height: usize, d: usize) {
    for y in 0..height {
        let start = y * width;
        let row = &mut dst[start..start + width];
        let temp = &mut tmp[..width];
        if d % 2 == 1 {
            blur_xspan(row, temp, width, d, 0);
            blur_xspan(row, temp, width, d, 0);
            blur_xspan(row, temp, width, d, 0);
        } else {
            blur_xspan(row, temp, width, d, 1);
            blur_xspan(row, temp, width, d, -1);
            blur_xspan(row, temp, width, d + 1, 0);
        }
    }
}

fn blur_xspan(row: &mut [u8], tmp: &mut [u8], width: usize, d: usize, shift: i32) {
    let offset = if d % 2 == 1 {
        (d / 2) as i32
    } else {
        ((d as i32) - shift) / 2
    };
    let mut sum: i32 = 0;
    for i in (offset - d as i32)..(width as i32 + offset) {
        if i >= 0 && (i as usize) < width {
            sum += i32::from(row[i as usize]);
        }
        if i >= offset {
            if i >= d as i32 {
                sum -= i32::from(row[(i - d as i32) as usize]);
            }
            let idx = (i - offset) as usize;
            if idx < width {
                tmp[idx] = ((sum + (d as i32) / 2) / (d as i32)) as u8;
            }
        }
    }
    row.copy_from_slice(&tmp[..width]);
}

/// Font options matching the pinned fontconfig fixture for GTK layouts.
fn pango_font_options() -> cairo::FontOptions {
    let mut options = cairo::FontOptions::new().expect("font options should be creatable");
    options.set_antialias(cairo::Antialias::Gray);
    options.set_hint_style(cairo::HintStyle::Slight);
    options.set_hint_metrics(cairo::HintMetrics::Off);
    options
}

fn build_layout(context: &pango::Context, text: &str, style: &TextStyle) -> Layout {
    build_layout_with_spans(context, text, style, &[])
}

fn apply_span_attribute(attrs: &AttrList, mut attr: pango::Attribute, start: usize, end: usize) {
    attr.set_start_index(start.min(u32::MAX as usize) as u32);
    attr.set_end_index(end.min(u32::MAX as usize) as u32);
    attrs.insert(attr);
}

/// Build a layout with `style`'s family, weight, colour and pixel size plus
/// byte-range span overrides merged on top of the base attributes.
fn build_layout_with_spans(
    context: &pango::Context,
    text: &str,
    style: &TextStyle,
    spans: &[TextSpan],
) -> Layout {
    context.set_round_glyph_positions(false);
    let mut description = FontDescription::new();
    description.set_family(&style.family);
    match style.weight {
        TextStyleWeight::Normal => description.set_weight(Weight::Normal),
        TextStyleWeight::SemiBold => description.set_weight(Weight::Semibold),
        TextStyleWeight::Bold => description.set_weight(Weight::Bold),
    }
    let pango_size = (style.size_px * f64::from(pango::SCALE)).round() as i32;
    description.set_absolute_size(f64::from(pango_size));
    let layout = Layout::new(context);
    layout.set_font_description(Some(&description));
    layout.set_text(text);
    let attrs = AttrList::new();
    let red = (style.colour.r.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let green = (style.colour.g.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let blue = (style.colour.b.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let alpha = (style.colour.a.clamp(0.0, 1.0) * 65535.0).round() as u16;
    attrs.insert(AttrColor::new_foreground(red, green, blue));
    attrs.insert(pango::AttrInt::new_foreground_alpha(alpha));
    if style.letter_spacing != 0.0 {
        attrs.insert(pango::AttrInt::new_letter_spacing(
            (style.letter_spacing * f64::from(pango::SCALE)).round() as i32,
        ));
    }
    for span in spans {
        if span.end <= span.start || span.start >= text.len() {
            continue;
        }
        let start = span.start.min(text.len());
        let end = span.end.min(text.len());
        if let Some(weight) = span.weight {
            let pango_weight = match weight {
                TextStyleWeight::Normal => Weight::Normal,
                TextStyleWeight::SemiBold => Weight::Semibold,
                TextStyleWeight::Bold => Weight::Bold,
            };
            let attr: pango::Attribute = pango::AttrInt::new_weight(pango_weight).into();
            apply_span_attribute(&attrs, attr, start, end);
        }
        if span.italic {
            let attr: pango::Attribute = pango::AttrInt::new_style(pango::Style::Italic).into();
            apply_span_attribute(&attrs, attr, start, end);
        }
        if let Some(family) = &span.family {
            let attr: pango::Attribute = pango::AttrString::new_family(family).into();
            apply_span_attribute(&attrs, attr, start, end);
        }
        if span.underline {
            let attr: pango::Attribute =
                pango::AttrInt::new_underline(pango::Underline::Single).into();
            apply_span_attribute(&attrs, attr, start, end);
        }
        if span.strikethrough {
            let attr: pango::Attribute = pango::AttrInt::new_strikethrough(true).into();
            apply_span_attribute(&attrs, attr, start, end);
        }
        if let Some(scale) = span.size_scale {
            let size = (style.size_px * scale * f64::from(pango::SCALE)).round() as i32;
            let attr: pango::Attribute = pango::AttrSize::new_size_absolute(size).into();
            apply_span_attribute(&attrs, attr, start, end);
        }
        if let Some(colour) = span.colour {
            let red = (colour.r.clamp(0.0, 1.0) * 65535.0).round() as u16;
            let green = (colour.g.clamp(0.0, 1.0) * 65535.0).round() as u16;
            let blue = (colour.b.clamp(0.0, 1.0) * 65535.0).round() as u16;
            let alpha = (colour.a.clamp(0.0, 1.0) * 65535.0).round() as u16;
            let fg: pango::Attribute = AttrColor::new_foreground(red, green, blue).into();
            apply_span_attribute(&attrs, fg, start, end);
            let fg_alpha: pango::Attribute = pango::AttrInt::new_foreground_alpha(alpha).into();
            apply_span_attribute(&attrs, fg_alpha, start, end);
        }
    }
    layout.set_attributes(Some(&attrs));
    if style.ellipsize {
        layout.set_ellipsize(EllipsizeMode::End);
    }
    if let Some(width) = style.wrap_width {
        layout.set_width((width * f64::from(pango::SCALE)).round() as i32);
        layout.set_wrap(pango::WrapMode::WordChar);
    }
    layout
}

/// Apply the Gsk brightness colour matrix to 8-bit unpremultiplied pixels.
fn apply_brightness_surface(surface: &mut ImageSurface, factor: f64) {
    let width = surface.width() as usize;
    let height = surface.height() as usize;
    let stride = surface.stride() as usize;
    let Ok(mut data) = surface.data() else {
        return;
    };
    let scale = factor as f32;
    for y in 0..height {
        for x in 0..width {
            let offset = y * stride + x * 4;
            let raw = u32::from_ne_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ]);
            let alpha = (f64::from((raw >> 24) & 0xff) / 255.0) as f32;
            let out = if alpha == 0.0 {
                0u32
            } else {
                let denominator = 255.0 * f64::from(alpha);
                let red = (f64::from((raw >> 16) & 0xff) / denominator) as f32 * scale;
                let green = (f64::from((raw >> 8) & 0xff) / denominator) as f32 * scale;
                let blue = (f64::from(raw & 0xff) / denominator) as f32 * scale;
                let a = alpha.min(1.0);
                let out_a = (a * 255.0).round() as u32;
                let out_r = (red.clamp(0.0, 1.0) * a * 255.0).round() as u32;
                let out_g = (green.clamp(0.0, 1.0) * a * 255.0).round() as u32;
                let out_b = (blue.clamp(0.0, 1.0) * a * 255.0).round() as u32;
                (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
            };
            data[offset..offset + 4].copy_from_slice(&out.to_ne_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface_pixel(surface: &ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut pixel = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = (y * stride + x * 4) as usize;
                pixel = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        pixel
    }

    fn digit_origin(canvas: &Canvas, scale: f64, text: &str) -> f64 {
        let cr = canvas.context();
        let _ = cr.save();
        cr.scale(scale, scale);
        canvas.apply_toy_font("JetBrainsMono Nerd Font", 11.0, TextStyleWeight::Normal);
        let origin = canvas.digit_origin_x(10.0, text).unwrap();
        let _ = cr.restore();
        origin
    }

    fn surface_bytes(surface: &mut ImageSurface) -> Vec<u8> {
        surface.flush();
        let data = surface.data().unwrap();
        data.to_vec()
    }

    fn render_logical_layout(
        text: &str,
        size: f64,
        weight: TextStyleWeight,
        scale: f64,
        origin: (f64, f64),
        vertical_clip: bool,
    ) -> (Vec<u8>, LayoutMetrics) {
        let (mut surface, cr) =
            Canvas::new_surface((320.0 * scale) as i32, (80.0 * scale) as i32).unwrap();
        let metrics = {
            let canvas = Canvas::new(&cr);
            cr.scale(scale, scale);
            let mut style = TextStyle::new(size, Paint::new(1.0, 1.0, 1.0, 1.0));
            style.weight = weight;
            let layout = canvas.pango_layout_logical(text, &style);
            let metrics = canvas.layout_metrics(&layout);
            if vertical_clip {
                canvas.draw_layout_clipped(
                    origin.0,
                    origin.1,
                    0.0,
                    origin.1 + metrics.ink_y,
                    320.0,
                    metrics.ink_height,
                    &layout,
                );
            } else {
                canvas.draw_layout(origin.0, origin.1, &layout);
            }
            metrics
        };
        drop(cr);
        (surface_bytes(&mut surface), metrics)
    }

    fn render_canvas_text(
        text: &str,
        size: f64,
        weight: TextStyleWeight,
        scale: f64,
        origin: (f64, f64),
        vertical_clip: bool,
    ) -> Vec<u8> {
        let (mut surface, cr) =
            Canvas::new_surface((320.0 * scale) as i32, (80.0 * scale) as i32).unwrap();
        {
            let canvas = Canvas::new(&cr);
            cr.scale(scale, scale);
            let mut style = TextStyle::new(size, Paint::new(1.0, 1.0, 1.0, 1.0));
            style.weight = weight;
            if vertical_clip {
                let probe = canvas.pango_layout(text, &style);
                let metrics = canvas.layout_metrics(&probe);
                let _ = cr.save();
                cr.rectangle(0.0, origin.1 + metrics.ink_y, 320.0, metrics.ink_height);
                cr.clip();
                canvas.draw_text(origin.0, origin.1, text, &style);
                let _ = cr.restore();
            } else {
                canvas.draw_text(origin.0, origin.1, text, &style);
            }
        }
        drop(cr);
        surface_bytes(&mut surface)
    }

    #[test]
    fn layout_metrics_vertical_ink_bounds_keep_ascender_tops_under_tight_clip() {
        for scale in [1.0, 2.0] {
            for (text, size, weight) in [
                ("wallpapers", 13.0, TextStyleWeight::Bold),
                ("3.7 MP", 12.0, TextStyleWeight::Normal),
            ] {
                let (unclipped, metrics) =
                    render_logical_layout(text, size, weight, scale, (10.0, 10.0), false);
                let (clipped, _) =
                    render_logical_layout(text, size, weight, scale, (10.0, 10.0), true);
                assert_eq!(
                    clipped,
                    unclipped,
                    "{text:?} at scale {scale} clipped to vertical ink bounds {:?}",
                    (metrics.ink_y, metrics.ink_height)
                );
            }
        }
    }

    #[test]
    fn canvas_draw_text_vertical_ink_clip_keeps_antialias_top_row() {
        for scale in [1.0, 2.0] {
            for text in ["3.7 MP", "wallpapers"] {
                let unclipped = render_canvas_text(
                    text,
                    12.0,
                    TextStyleWeight::Normal,
                    scale,
                    (10.0, 9.5),
                    false,
                );
                let clipped = render_canvas_text(
                    text,
                    12.0,
                    TextStyleWeight::Normal,
                    scale,
                    (10.0, 9.5),
                    true,
                );
                assert_eq!(clipped, unclipped, "{text:?} at scale {scale}");
            }
        }
    }

    #[test]
    fn draw_digits_tight_row_keeps_ascender_pixels() {
        for scale in [1.0, 2.0] {
            let render = |clip: bool| {
                let (mut surface, cr) =
                    Canvas::new_surface((200.0 * scale) as i32, (60.0 * scale) as i32).unwrap();
                {
                    let canvas = Canvas::new(&cr);
                    cr.scale(scale, scale);
                    if clip {
                        let _ = cr.save();
                        cr.rectangle(0.0, 14.0, 200.0, 18.0);
                        cr.clip();
                    }
                    let _ = canvas.draw_digits(
                        60.0,
                        23.0,
                        "3.7 MP",
                        "JetBrainsMono Nerd Font",
                        12.0,
                        Paint::new(1.0, 1.0, 1.0, 1.0),
                        TextStyleWeight::Normal,
                        None,
                    );
                    if clip {
                        let _ = cr.restore();
                    }
                }
                drop(cr);
                surface_bytes(&mut surface)
            };
            let unclipped = render(false);
            let clipped = render(true);
            assert_eq!(clipped, unclipped, "scale {scale}");
            assert!(unclipped.chunks_exact(4).any(|pixel| pixel[3] != 0));
        }
    }

    #[test]
    fn digit_readout_origin_stays_equal_across_glyph_ink_widths() {
        let (_surface, cr) = Canvas::new_surface(30, 30).unwrap();
        let canvas = Canvas::new(&cr);
        for scale in [1.0, 2.0] {
            let origin_22 = digit_origin(&canvas, scale, "22");
            let origin_24 = digit_origin(&canvas, scale, "24");
            let origin_27 = digit_origin(&canvas, scale, "27");
            assert_eq!(origin_22, origin_24, "scale {scale}: 22 and 24");
            assert_eq!(origin_22, origin_27, "scale {scale}: 22 and 27");
        }
    }

    #[test]
    fn ring_angles_follow_start_end_and_fill_rules() {
        let base = -PI / 2.0;
        assert_eq!(ring_angles(0.0, 50.0, 0.0, base), None);
        assert_eq!(ring_angles(0.0, 50.0, 0.0005, base), None);
        assert_eq!(ring_angles(50.0, 50.0, 1.0, base), None);
        assert_eq!(ring_angles(60.0, 50.0, 1.0, base), None);
        let (a1, a2) = ring_angles(25.0, 75.0, 1.0, base).unwrap();
        assert_eq!(a1, base + TAU * 25.0 / 100.0);
        assert_eq!(a2, base + TAU * 75.0 / 100.0);
        let (b1, b2) = ring_angles(-10.0, 150.0, 0.5, base).unwrap();
        assert_eq!(b1, base);
        assert_eq!(b2, base + TAU * 100.0 / 100.0 * 0.5);
    }

    #[test]
    fn blend_screen_matches_screen_equivalent_formula() {
        let a = Paint::new(0.5, 0.25, 0.0, 0.5);
        let b = Paint::new(0.5, 0.5, 1.0, 1.0);
        let blended = blend_screen(&[a, b]);
        assert_eq!(blended.r, 0.75);
        assert_eq!(blended.g, 0.625);
        assert_eq!(blended.b, 1.0);
        assert_eq!(blended.a, 0.75);
    }

    #[test]
    fn overlap_groups_sort_split_and_blend_segments() {
        let red = Paint::new(1.0, 0.0, 0.0, 1.0);
        let blue = Paint::new(0.0, 0.0, 1.0, 1.0);
        let rings = [
            OverlapRing {
                value: 75.0,
                colour: red,
                radius_offset: 0.0,
                thickness: None,
            },
            OverlapRing {
                value: 25.0,
                colour: blue,
                radius_offset: 0.0,
                thickness: None,
            },
        ];
        let groups = overlap_ring_groups(&rings, 10.0, 2.0);
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert_eq!(group.radius, 10.0);
        assert_eq!(group.thickness, 2.0);
        assert_eq!(group.segments.len(), 2);
        assert_eq!(group.segments[0].start, 0.0);
        assert_eq!(group.segments[0].end, 25.0);
        assert_eq!(group.segments[0].colour, blend_screen(&[red, blue]));
        assert_eq!(group.segments[1].start, 25.0);
        assert_eq!(group.segments[1].end, 75.0);
        assert_eq!(group.segments[1].colour, red);
    }

    #[test]
    fn overlap_groups_separate_radii_and_drop_inactive() {
        let colour = Paint::new(1.0, 1.0, 1.0, 1.0);
        let rings = [
            OverlapRing {
                value: 0.0,
                colour,
                radius_offset: 0.0,
                thickness: None,
            },
            OverlapRing {
                value: 150.0,
                colour,
                radius_offset: 0.0,
                thickness: None,
            },
            OverlapRing {
                value: 50.0,
                colour,
                radius_offset: 3.0,
                thickness: Some(4.0),
            },
            OverlapRing {
                value: 50.0,
                colour,
                radius_offset: 0.0,
                thickness: None,
            },
        ];
        let groups = overlap_ring_groups(&rings, 10.0, 2.0);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].radius, 13.0);
        assert_eq!(groups[0].thickness, 4.0);
        assert_eq!(groups[1].radius, 10.0);
        assert_eq!(groups[1].segments.len(), 1);
    }

    #[test]
    fn overlap_blend_single_colour_is_screen_of_one() {
        let colour = Paint::new(0.25, 0.5, 0.75, 0.4);
        assert_eq!(blend_screen(&[colour]), colour);
    }

    #[test]
    fn fill_rect_sets_exact_centre_and_edge_pixels() {
        let (surface, cr) = Canvas::new_surface(4, 4).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::from_rgb8(0, 0, 0, 1.0));
        canvas.fill_rect(
            Rect::new(1.0, 1.0, 2.0, 2.0),
            Paint::from_rgb8(255, 0, 0, 1.0),
        );
        surface.flush();
        assert_eq!(surface_pixel(&surface, 0, 0), (0, 0, 0, 255));
        assert_eq!(surface_pixel(&surface, 1, 1), (255, 0, 0, 255));
        assert_eq!(surface_pixel(&surface, 2, 2), (255, 0, 0, 255));
        assert_eq!(surface_pixel(&surface, 3, 3), (0, 0, 0, 255));
    }

    #[test]
    fn brightness_filter_clips_the_group_and_scales_colour() {
        let (surface, cr) = Canvas::new_surface(4, 2).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        canvas.paint_brightness(Rect::new(1.0, 0.0, 2.0, 2.0), 1.5, |inner| {
            inner.fill_rect(
                Rect::new(0.0, 0.0, 4.0, 2.0),
                Paint::from_rgb8(100, 80, 40, 1.0),
            );
        });
        surface.flush();
        assert_eq!(surface_pixel(&surface, 0, 0).3, 0);
        assert_eq!(surface_pixel(&surface, 3, 0).3, 0);
        assert_eq!(surface_pixel(&surface, 1, 1), (150, 120, 60, 255));
        assert_eq!(surface_pixel(&surface, 2, 1), (150, 120, 60, 255));
    }

    #[test]
    fn rounded_rect_keeps_corners_empty_and_edges_filled() {
        let (surface, cr) = Canvas::new_surface(8, 8).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::from_rgb8(0, 0, 0, 0.0));
        canvas.fill_rounded_rect(
            Rect::new(0.0, 0.0, 8.0, 8.0),
            CornerRadii::uniform(4.0),
            Paint::from_rgb8(0, 255, 0, 1.0),
        );
        surface.flush();
        assert_eq!(surface_pixel(&surface, 0, 0).3, 0);
        assert_eq!(surface_pixel(&surface, 7, 0).3, 0);
        assert_eq!(surface_pixel(&surface, 4, 4), (0, 255, 0, 255));
        assert_eq!(surface_pixel(&surface, 4, 1), (0, 255, 0, 255));
        assert_eq!(surface_pixel(&surface, 1, 4), (0, 255, 0, 255));
    }

    #[test]
    fn circle_and_stroke_geometry_hits_expected_pixels() {
        let (surface, cr) = Canvas::new_surface(16, 16).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::from_rgb8(0, 0, 0, 0.0));
        canvas.fill_circle(8.0, 8.0, 4.0, Paint::from_rgb8(0, 0, 255, 1.0));
        canvas.stroke_circle(8.0, 8.0, 6.0, Paint::from_rgb8(255, 255, 255, 1.0), 2.0);
        surface.flush();
        assert_eq!(surface_pixel(&surface, 8, 8), (0, 0, 255, 255));
        assert_eq!(surface_pixel(&surface, 8, 2), (255, 255, 255, 255));
        assert_eq!(surface_pixel(&surface, 0, 0).3, 0);
    }

    #[test]
    fn round_cap_line_covers_endpoint_and_middle() {
        let (surface, cr) = Canvas::new_surface(20, 20).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::from_rgb8(0, 0, 0, 0.0));
        canvas.stroke_line(
            Point::new(4.0, 10.0),
            Point::new(16.0, 10.0),
            Paint::from_rgb8(255, 0, 0, 1.0),
            2.0,
            LineCapStyle::Round,
        );
        surface.flush();
        assert_eq!(surface_pixel(&surface, 10, 10), (255, 0, 0, 255));
        assert!(surface_pixel(&surface, 3, 10).3 > 0);
        assert_eq!(surface_pixel(&surface, 10, 14).3, 0);
    }

    #[test]
    fn linear_gradient_hits_endpoint_colours() {
        let (surface, cr) = Canvas::new_surface(4, 1).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::from_rgb8(0, 0, 0, 0.0));
        canvas.fill_rect_linear_gradient(
            Rect::new(0.0, 0.0, 4.0, 1.0),
            Point::new(0.5, 0.0),
            Point::new(3.5, 0.0),
            &[
                GradientStop::new(0.0, Paint::from_rgb8(255, 0, 0, 1.0)),
                GradientStop::new(1.0, Paint::from_rgb8(0, 0, 255, 1.0)),
            ],
        );
        surface.flush();
        assert_eq!(surface_pixel(&surface, 0, 0), (255, 0, 0, 255));
        assert_eq!(surface_pixel(&surface, 3, 0), (0, 0, 255, 255));
    }

    #[test]
    fn opacity_group_composites_at_half_alpha() {
        let (surface, cr) = Canvas::new_surface(2, 2).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::from_rgb8(0, 0, 0, 1.0));
        canvas.paint_group(0.5, |group| {
            group.fill_rect(
                Rect::new(0.0, 0.0, 2.0, 2.0),
                Paint::from_rgb8(255, 255, 255, 1.0),
            );
        });
        surface.flush();
        let (r, g, b, a) = surface_pixel(&surface, 1, 1);
        assert_eq!((r, g, b, a), (128, 128, 128, 255));
    }

    #[test]
    fn frost_fill_paints_colour_and_returns_request() {
        let (surface, cr) = Canvas::new_surface(2, 2).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::from_rgb8(0, 0, 0, 0.0));
        let frost = Frost {
            colour: Paint::from_rgb8(10, 12, 17, 1.0),
            radius: 20.0,
            ignore_alpha: 0.2,
        };
        let request = canvas.fill_frost(Rect::new(0.0, 0.0, 2.0, 2.0), CornerRadii::zero(), &frost);
        assert_eq!(request, frost);
        surface.flush();
        assert_eq!(surface_pixel(&surface, 1, 1), (10, 12, 17, 255));
    }

    #[test]
    fn pango_layout_metrics_and_ink_offset_work_for_body_text() {
        let (_surface, cr) = Canvas::new_surface(50, 20).unwrap();
        let canvas = Canvas::new(&cr);
        let style = TextStyle::new(12.0, Paint::from_rgb8(230, 230, 230, 1.0));
        let layout = canvas.pango_layout("hello", &style);
        let metrics = canvas.layout_metrics(&layout);
        assert!(metrics.logical_width > 0.0);
        assert!(metrics.logical_height > 0.0);
        assert!(metrics.ink_width > 0.0);
        assert!(metrics.ink_center_offset_x().is_finite());
        assert!(canvas.draw_text(0.0, 0.0, "hello", &style).logical_width > 0.0);
    }

    #[test]
    fn attributed_layout_merges_spans_over_base_style_and_changes_metrics() {
        let (_surface, cr) = Canvas::new_surface(200, 40).unwrap();
        let canvas = Canvas::new(&cr);
        let base = TextStyle::new(12.0, Paint::from_rgb8(230, 230, 230, 1.0));
        let plain = canvas.pango_layout_attributed_logical("hello world", &base, &[]);
        let plain_metrics = canvas.layout_metrics(&plain);
        let mut bold = TextSpan::new(0, 5);
        bold.weight = Some(TextStyleWeight::Bold);
        let mut italic = TextSpan::new(6, 11);
        italic.italic = true;
        italic.underline = true;
        italic.strikethrough = true;
        italic.family = Some("monospace".to_string());
        italic.colour = Some(Paint::from_rgb8(138, 181, 247, 1.0));
        let mut scaled = TextSpan::new(6, 11);
        scaled.size_scale = Some(1.4);
        let spanned =
            canvas.pango_layout_attributed_logical("hello world", &base, &[bold, italic, scaled]);
        let spanned_metrics = canvas.layout_metrics(&spanned);
        assert!(spanned_metrics.logical_width > plain_metrics.logical_width);
        assert!(spanned_metrics.logical_height >= plain_metrics.logical_height);
        let clipped: Vec<TextSpan> = vec![TextSpan::new(500, 600)];
        let _ = canvas.pango_layout_attributed_logical("hi", &base, &clipped);
    }

    #[test]
    fn round_rect_path_is_used_by_stroke_without_panicking() {
        let (surface, cr) = Canvas::new_surface(10, 10).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::from_rgb8(0, 0, 0, 0.0));
        canvas.stroke_rounded_rect(
            Rect::new(1.0, 1.0, 8.0, 8.0),
            CornerRadii::uniform(2.0),
            Paint::from_rgb8(255, 0, 255, 1.0),
            1.0,
        );
        surface.flush();
        assert_eq!(surface_pixel(&surface, 0, 0).3, 0);
        assert!(surface_pixel(&surface, 5, 1).3 > 0);
    }
}
