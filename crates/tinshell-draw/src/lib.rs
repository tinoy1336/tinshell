//! Cairo and Pango drawing primitives.
//! Rings sweep clockwise from the top and overlapping rings split into
//! screen-blended bands; ring readings ease through optional values and retract
//! to zero before hiding. Frost blur is compositor side.

use std::f64::consts::{PI, TAU};

use cairo::{
    Context, Error as CairoError, Format, ImageSurface, LineCap, LinearGradient, Operator,
};
use pango::{AttrColor, AttrList, EllipsizeMode, FontDescription, Layout, Weight};
use pangocairo::functions::{create_context, show_layout};
use tinshell_theme::{Colour, FONT_FAMILY};

pub mod caret;
mod shadow;
mod text;
pub use text::{GlyphRun, GlyphStyle};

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

/// Hash a paint's channel bit patterns into a cache fingerprint.
pub fn hash_paint<H: std::hash::Hasher>(hasher: &mut H, paint: Paint) {
    use std::hash::Hash;
    paint.r.to_bits().hash(hasher);
    paint.g.to_bits().hash(hasher);
    paint.b.to_bits().hash(hasher);
    paint.a.to_bits().hash(hasher);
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

/// One circular arc segment in surface coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArcSpec {
    pub centre: Point,
    pub radius: f64,
    pub angle_start: f64,
    pub angle_end: f64,
    pub line_width: f64,
    pub cap: LineCapStyle,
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

/// One concentric layer of overlapping rings sharing a radius offset and
/// default thickness.
#[derive(Debug, Clone, PartialEq)]
pub struct RingLayer {
    pub rings: Vec<OverlapRing>,
    pub radius_offset: f64,
    pub thickness: Option<f64>,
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
    pub ligatures: bool,
}

impl TextStyle {
    /// Body text style using the suite face and token.
    ///
    /// OpenType ligatures stay off by default for UI text and editable
    /// fields; prose surfaces opt in with [`TextStyle::with_ligatures`].
    pub fn new(size_px: f64, colour: impl Into<Paint>) -> Self {
        Self {
            family: FONT_FAMILY.to_string(),
            size_px,
            colour: colour.into(),
            weight: TextStyleWeight::Normal,
            ellipsize: false,
            wrap_width: None,
            letter_spacing: 0.0,
            ligatures: false,
        }
    }

    /// Keep OpenType ligature features off for editable fields.
    pub fn without_ligatures(mut self) -> Self {
        self.ligatures = false;
        self
    }

    /// Enable OpenType ligatures for prose surfaces such as the Notes body.
    pub fn with_ligatures(mut self) -> Self {
        self.ligatures = true;
        self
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
/// Horizontal fields are ink and logical metrics; vertical ink covers the line
/// box and overflow, rounded outward so clipping keeps ascenders and descenders.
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
/// Groups keep first-seen radius order; within a radius, rings sort by sweep and
/// each band carries the blend of rings reaching it.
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

/// Resolve concentric ring layers into per-radius groups. Layer offsets and
/// thickness apply to every ring in the layer; a ring's own values take
/// precedence for thickness.
pub fn ring_layer_groups(
    layers: &[RingLayer],
    radius: f64,
    default_thickness: f64,
) -> Vec<RingGroup> {
    let mut rings = Vec::new();
    for layer in layers {
        for ring in &layer.rings {
            let mut resolved = *ring;
            resolved.radius_offset += layer.radius_offset;
            resolved.thickness = ring.thickness.or(layer.thickness);
            rings.push(resolved);
        }
    }
    overlap_ring_groups(&rings, radius, default_thickness)
}

/// Poll-duration ring value smoother. Optional readings default to
/// ease-to-zero on value loss: an unavailable reading keeps the current angle,
/// eases to zero on frame deadlines, then hides the ring until a reading
/// returns from zero.
#[derive(Debug, Clone, PartialEq)]
pub struct RingSmoother {
    target: f64,
    current: f64,
    seeded: bool,
    running: bool,
    next_ms: Option<f64>,
    available: bool,
    shown: bool,
}

impl RingSmoother {
    pub fn new() -> Self {
        Self {
            target: 0.0,
            current: 0.0,
            seeded: false,
            running: false,
            next_ms: None,
            available: false,
            shown: false,
        }
    }

    pub fn value(&self) -> f64 {
        if self.seeded {
            self.current
        } else {
            self.target
        }
    }

    /// Drawn ring value, or None while no ring should be painted.
    pub fn display_value(&self) -> Option<f64> {
        self.shown.then(|| self.value())
    }

    /// Last available reading, or None while unavailable.
    pub fn reading(&self) -> Option<f64> {
        self.available.then_some(self.target)
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn next_deadline_ms(&self) -> Option<f64> {
        if self.running { self.next_ms } else { None }
    }

    /// Stop easing until a later visible change starts it again.
    pub fn stop(&mut self) {
        self.running = false;
        self.next_ms = None;
    }

    fn hide_lost(&mut self) {
        self.target = 0.0;
        self.current = 0.0;
        self.seeded = true;
        self.available = false;
        self.shown = false;
        self.running = false;
        self.next_ms = None;
    }

    fn mark_unavailable(&mut self, now_ms: f64, framerate: f64, visible: bool) {
        self.available = false;
        if !self.shown || !self.seeded {
            self.hide_lost();
            return;
        }
        if self.current <= f64::EPSILON {
            self.hide_lost();
            return;
        }
        self.target = 0.0;
        if !visible {
            self.running = false;
            self.next_ms = None;
            return;
        }
        if !self.running {
            self.running = true;
            self.next_ms = ring_frame_interval_ms(framerate).map(|interval| now_ms + interval);
            if self.next_ms.is_none() {
                self.hide_lost();
            }
        }
    }

    /// Feed one optional ring reading. `None` fades the ring to zero before
    /// hiding it; a returning reading grows back from zero.
    pub fn kick(
        &mut self,
        reading: Option<f64>,
        now_ms: f64,
        framerate: f64,
        deadband: f64,
        visible: bool,
    ) {
        let Some(target) = reading
            .filter(|value| value.is_finite())
            .map(|value| value.max(0.0))
        else {
            self.mark_unavailable(now_ms, framerate, visible);
            return;
        };
        self.available = true;
        if !self.shown {
            self.shown = true;
            self.target = target;
            self.running = false;
            self.next_ms = None;
            if !self.seeded {
                self.current = target;
                if visible {
                    self.seeded = true;
                }
                return;
            }
            self.current = 0.0;
            if !visible {
                return;
            }
            if target > 0.0 {
                self.running = true;
                self.next_ms = ring_frame_interval_ms(framerate).map(|interval| now_ms + interval);
                if self.next_ms.is_none() {
                    self.current = target;
                    self.running = false;
                }
            }
            return;
        }
        self.target = target;
        if !visible {
            self.running = false;
            self.next_ms = None;
            return;
        }
        if !self.seeded {
            self.seeded = true;
            self.current = target;
            self.running = false;
            self.next_ms = None;
            return;
        }
        let crossing_zero =
            (self.current <= 0.0 && target > 0.0) || (self.current > 0.0 && target <= 0.0);
        if (crossing_zero || (target - self.current).abs() > deadband) && !self.running {
            self.running = true;
            self.next_ms = ring_frame_interval_ms(framerate).map(|interval| now_ms + interval);
            if self.next_ms.is_none() {
                self.current = target;
                self.running = false;
            }
        }
    }

    pub fn tick(&mut self, now_ms: f64, framerate: f64, duration_ms: f64, visible: bool) -> bool {
        if !self.running {
            if visible && self.shown && !self.available && self.current > f64::EPSILON {
                if let Some(interval) = ring_frame_interval_ms(framerate) {
                    self.running = true;
                    self.next_ms = Some(now_ms + interval);
                } else {
                    self.hide_lost();
                    return true;
                }
            } else {
                self.next_ms = None;
            }
            return false;
        }
        if !visible {
            self.running = false;
            self.next_ms = None;
            return false;
        }
        let Some(interval) = ring_frame_interval_ms(framerate) else {
            self.current = self.target;
            self.running = false;
            self.next_ms = None;
            if !self.available && self.current <= f64::EPSILON {
                self.hide_lost();
            }
            return true;
        };
        let factor = ring_smoother_factor(duration_ms, framerate).clamp(0.0, 1.0);
        let due = self.next_ms.unwrap_or(now_ms + interval);
        if now_ms + 1e-6 < due {
            return false;
        }
        let diff = self.target - self.current;
        if diff.abs() < 0.8 {
            self.current = self.target;
            self.running = false;
            self.next_ms = None;
            if !self.available && self.current <= f64::EPSILON {
                self.hide_lost();
            }
            return true;
        }
        self.current += diff * factor;
        let next = due + interval;
        self.next_ms = Some(if now_ms + 1e-6 >= next {
            now_ms + interval
        } else {
            next
        });
        true
    }
}

impl Default for RingSmoother {
    fn default() -> Self {
        Self::new()
    }
}

fn ring_frame_interval_ms(framerate: f64) -> Option<f64> {
    if framerate.is_finite() && framerate > 0.0 {
        Some(1000.0 / framerate)
    } else {
        None
    }
}

fn ring_smoother_factor(duration_ms: f64, framerate: f64) -> f64 {
    if !duration_ms.is_finite() || duration_ms <= 0.0 {
        return 0.3;
    }
    if duration_ms > 1.0 {
        if !framerate.is_finite() || framerate <= 0.0 {
            return 0.3;
        }
        return 1.0 - 0.01_f64.powf(1.0 / ((duration_ms * framerate) / 1000.0));
    }
    duration_ms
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

    /// Fill a rounded rectangle.
    pub fn fill_rounded_rect(&self, rect: Rect, radii: CornerRadii, colour: impl Into<Paint>) {
        colour.into().apply(self.cr);
        self.cr.new_path();
        self.rounded_rect_path(rect, radii);
        let _ = self.cr.fill();
    }

    /// Fill a rounded rectangle through an 8-bit coverage mask.
    /// Gsk rounds clip coverage before multiplying by colour alpha; direct Cairo
    /// clipping keeps fractional coverage and drops faint corner fringe to zero.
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
    pub fn stroke_arc(&self, arc: &ArcSpec, colour: impl Into<Paint>) {
        colour.into().apply(self.cr);
        self.cr.set_line_width(arc.line_width);
        self.cr.set_line_cap(arc.cap.to_cairo());
        self.cr.new_path();
        self.cr.arc(
            arc.centre.x,
            arc.centre.y,
            arc.radius,
            arc.angle_start,
            arc.angle_end,
        );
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
    pub fn draw_rings(
        &self,
        centre: Point,
        radius: f64,
        thickness: f64,
        rings: &[RingSpec],
        ring_fill: f64,
    ) {
        if clamp01(ring_fill) < 0.001 {
            return;
        }
        self.cr.set_line_width(thickness);
        self.cr.set_line_cap(LineCap::Butt);
        for ring in rings {
            if let Some((a1, a2)) = ring_angles(ring.start, ring.end, ring_fill, -PI / 2.0) {
                ring.colour.apply(self.cr);
                self.cr.new_path();
                self.cr.arc(centre.x, centre.y, radius, a1, a2);
                let _ = self.cr.stroke();
            }
        }
    }

    /// Draw overlapping rings sharing a start angle.
    pub fn draw_overlap_rings(
        &self,
        centre: Point,
        radius: f64,
        thickness: f64,
        rings: &[OverlapRing],
        ring_fill: f64,
        base_angle: f64,
    ) {
        if clamp01(ring_fill) < 0.001 {
            return;
        }
        self.draw_ring_groups(
            centre,
            &overlap_ring_groups(rings, radius, thickness),
            ring_fill,
            base_angle,
        );
    }

    /// Draw concentric layers of overlapping rings sharing a start angle.
    pub fn draw_ring_layers(
        &self,
        centre: Point,
        radius: f64,
        thickness: f64,
        layers: &[RingLayer],
        ring_fill: f64,
        base_angle: f64,
    ) {
        if clamp01(ring_fill) < 0.001 {
            return;
        }
        self.draw_ring_groups(
            centre,
            &ring_layer_groups(layers, radius, thickness),
            ring_fill,
            base_angle,
        );
    }

    fn draw_ring_groups(
        &self,
        centre: Point,
        groups: &[RingGroup],
        ring_fill: f64,
        base_angle: f64,
    ) {
        for group in groups {
            self.cr.set_line_width(group.thickness);
            self.cr.set_line_cap(LineCap::Butt);
            for segment in &group.segments {
                if let Some((a1, a2)) =
                    ring_angles(segment.start, segment.end, ring_fill, base_angle)
                {
                    segment.colour.apply(self.cr);
                    self.cr.new_path();
                    self.cr.arc(centre.x, centre.y, group.radius, a1, a2);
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
                    Rect::new(0.0, origin.1 + metrics.ink_y, 320.0, metrics.ink_height),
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
                    let _ = canvas.draw_digits(&text::GlyphRun {
                        centre: Point::new(60.0, 23.0),
                        text: "3.7 MP",
                        family: "JetBrainsMono Nerd Font",
                        size_px: 12.0,
                        colour: Paint::new(1.0, 1.0, 1.0, 1.0),
                        weight: TextStyleWeight::Normal,
                        shadow: None,
                    });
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
    fn ring_layers_resolve_offsets_thicknesses_and_inactive_rings() {
        let red = Paint::new(1.0, 0.0, 0.0, 1.0);
        let blue = Paint::new(0.0, 0.0, 1.0, 1.0);
        let green = Paint::new(0.0, 1.0, 0.0, 1.0);
        let layers = [
            RingLayer {
                rings: vec![
                    OverlapRing {
                        value: 75.0,
                        colour: red,
                        radius_offset: 0.0,
                        thickness: Some(3.0),
                    },
                    OverlapRing {
                        value: 25.0,
                        colour: blue,
                        radius_offset: 0.0,
                        thickness: None,
                    },
                ],
                radius_offset: 0.0,
                thickness: Some(2.5),
            },
            RingLayer {
                rings: vec![
                    OverlapRing {
                        value: 0.0,
                        colour: blue,
                        radius_offset: 0.0,
                        thickness: None,
                    },
                    OverlapRing {
                        value: 50.0,
                        colour: green,
                        radius_offset: 0.0,
                        thickness: None,
                    },
                ],
                radius_offset: -6.0,
                thickness: Some(1.5),
            },
        ];
        let groups = ring_layer_groups(&layers, 16.0, 2.0);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].radius, 16.0);
        assert_eq!(groups[0].thickness, 3.0);
        assert_eq!(groups[0].segments.len(), 2);
        assert_eq!(groups[1].radius, 10.0);
        assert_eq!(groups[1].thickness, 1.5);
        assert_eq!(groups[1].segments.len(), 1);
        assert_eq!(groups[1].segments[0].colour, green);
    }

    #[test]
    fn ring_smoother_eases_to_zero_and_hides_on_unavailable_reading() {
        let mut smoother = RingSmoother::new();
        smoother.kick(Some(60.0), 0.0, 60.0, 2.0, true);
        assert_eq!(smoother.reading(), Some(60.0));
        assert_eq!(smoother.display_value(), Some(60.0));
        assert!(!smoother.is_running());
        smoother.kick(None, 100.0, 60.0, 2.0, true);
        assert_eq!(smoother.reading(), None);
        assert_eq!(smoother.display_value(), Some(60.0));
        assert!(smoother.is_running());
        let factor = 1.0 - 0.01_f64.powf(1.0 / ((3000.0 * 60.0) / 1000.0));
        let first = smoother.next_deadline_ms().unwrap();
        assert!((first - (100.0 + 1000.0 / 60.0)).abs() < 1e-6);
        assert!(smoother.tick(first, 60.0, 3000.0, true));
        assert!((smoother.value() - 60.0 * (1.0 - factor)).abs() < 1e-9);
        let mut frames = 0usize;
        let mut intermediate = 0usize;
        while let Some(next) = smoother.next_deadline_ms() {
            smoother.tick(next, 60.0, 3000.0, true);
            let value = smoother.value();
            assert!((0.0..=60.0).contains(&value));
            if value > 0.0 && value < 60.0 {
                intermediate += 1;
            }
            frames += 1;
            assert!(frames < 1000);
        }
        assert!(intermediate >= 3, "fade had only {intermediate} frames");
        assert_eq!(smoother.value(), 0.0);
        assert_eq!(smoother.display_value(), None);
        assert_eq!(smoother.reading(), None);
        assert!(!smoother.is_running());
        assert!(smoother.next_deadline_ms().is_none());
    }

    #[test]
    fn ring_smoother_available_zero_stays_visible_after_retraction() {
        let mut smoother = RingSmoother::new();
        smoother.kick(Some(0.0), 0.0, 60.0, 2.0, true);
        assert_eq!(smoother.display_value(), Some(0.0));
        assert!(!smoother.is_running());
        smoother.kick(Some(60.0), 100.0, 60.0, 2.0, true);
        assert!(smoother.tick(200.0, 60.0, 3000.0, true));
        smoother.kick(Some(0.0), 200.0, 60.0, 2.0, true);
        while let Some(next) = smoother.next_deadline_ms() {
            smoother.tick(next, 60.0, 3000.0, true);
        }
        assert_eq!(smoother.value(), 0.0);
        assert_eq!(smoother.reading(), Some(0.0));
        assert_eq!(smoother.display_value(), Some(0.0));
        assert!(!smoother.is_running());
    }

    #[test]
    fn ring_smoother_grows_back_from_zero_when_reading_returns() {
        let mut smoother = RingSmoother::new();
        smoother.kick(Some(60.0), 0.0, 60.0, 2.0, true);
        smoother.kick(None, 100.0, 60.0, 2.0, true);
        while let Some(next) = smoother.next_deadline_ms() {
            smoother.tick(next, 60.0, 3000.0, true);
        }
        assert_eq!(smoother.display_value(), None);
        smoother.kick(Some(40.0), 2000.0, 60.0, 2.0, true);
        assert_eq!(smoother.display_value(), Some(0.0));
        assert_eq!(smoother.reading(), Some(40.0));
        assert!(smoother.is_running());
        let first = smoother.next_deadline_ms().unwrap();
        smoother.tick(first, 60.0, 3000.0, true);
        assert!(smoother.value() > 0.0 && smoother.value() < 40.0);
        let mut frames = 0usize;
        while let Some(next) = smoother.next_deadline_ms() {
            smoother.tick(next, 60.0, 3000.0, true);
            frames += 1;
            assert!(frames < 1000);
        }
        assert_eq!(smoother.value(), 40.0);
        assert_eq!(smoother.display_value(), Some(40.0));
        assert!(!smoother.is_running());
    }

    #[test]
    fn ring_smoother_pauses_fade_while_hidden_and_resumes_when_visible() {
        let mut smoother = RingSmoother::new();
        smoother.kick(Some(80.0), 0.0, 60.0, 2.0, true);
        smoother.kick(None, 100.0, 60.0, 2.0, true);
        let first = smoother.next_deadline_ms().unwrap();
        smoother.tick(first, 60.0, 3000.0, true);
        let held = smoother.value();
        assert!(held > 0.0 && held < 80.0);
        let hidden_tick = first + 1000.0 / 60.0;
        smoother.tick(hidden_tick, 60.0, 3000.0, false);
        assert!(!smoother.is_running());
        assert_eq!(smoother.display_value(), Some(held));
        assert_eq!(smoother.value(), held);
        assert!(!smoother.tick(hidden_tick + 1000.0, 60.0, 3000.0, false));
        assert_eq!(smoother.value(), held);
        assert!(!smoother.tick(hidden_tick + 1016.0, 60.0, 3000.0, true));
        assert!(smoother.is_running());
        for _ in 0..500 {
            let Some(next) = smoother.next_deadline_ms() else {
                break;
            };
            smoother.tick(next, 60.0, 3000.0, true);
        }
        assert_eq!(smoother.display_value(), None);
        assert_eq!(smoother.value(), 0.0);
    }

    #[test]
    fn canvas_draws_outer_and_inner_ring_layers_at_their_radii() {
        let (surface, cr) = Canvas::new_surface(40, 40).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        let layers = [
            RingLayer {
                rings: vec![OverlapRing {
                    value: 100.0,
                    colour: Paint::new(1.0, 0.0, 0.0, 1.0),
                    radius_offset: 0.0,
                    thickness: None,
                }],
                radius_offset: 0.0,
                thickness: Some(2.0),
            },
            RingLayer {
                rings: vec![OverlapRing {
                    value: 100.0,
                    colour: Paint::new(0.0, 0.0, 1.0, 1.0),
                    radius_offset: 0.0,
                    thickness: None,
                }],
                radius_offset: -6.0,
                thickness: Some(2.0),
            },
        ];
        canvas.draw_ring_layers(Point::new(20.0, 20.0), 15.0, 2.0, &layers, 1.0, -PI / 2.0);
        surface.flush();
        let mut outer = 0usize;
        let mut inner = 0usize;
        for y in 0..40 {
            for x in 0..40 {
                let pixel = surface_pixel(&surface, x, y);
                if pixel.3 == 0 {
                    continue;
                }
                let dx = x as f64 + 0.5 - 20.0;
                let dy = y as f64 + 0.5 - 20.0;
                let distance = (dx * dx + dy * dy).sqrt();
                if pixel.0 > pixel.2 && (14.0..=16.0).contains(&distance) {
                    outer += 1;
                }
                if pixel.2 > pixel.0 && (8.0..=10.0).contains(&distance) {
                    inner += 1;
                }
            }
        }
        assert!(outer > 20, "outer ring missing: {outer}px");
        assert!(inner > 20, "inner ring missing: {inner}px");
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
