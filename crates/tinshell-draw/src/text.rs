//! Glyph and Pango text painting on the draw canvas.
use super::*;

/// Font, colour and shadow for one toy-text glyph.
pub struct GlyphStyle<'a> {
    pub family: &'a str,
    pub size_px: f64,
    pub colour: Paint,
    pub weight: TextStyleWeight,
    pub shadow: Option<(Paint, f64)>,
}

impl<'a> GlyphStyle<'a> {
    pub fn new(
        family: &'a str,
        size_px: f64,
        colour: impl Into<Paint>,
        weight: TextStyleWeight,
    ) -> Self {
        Self {
            family,
            size_px,
            colour: colour.into(),
            weight,
            shadow: None,
        }
    }

    pub fn with_shadow(mut self, shadow: Option<(Paint, f64)>) -> Self {
        self.shadow = shadow;
        self
    }
}

/// One toy-text run placed at a centre in surface coordinates.
pub struct GlyphRun<'a> {
    pub centre: Point,
    pub text: &'a str,
    pub family: &'a str,
    pub size_px: f64,
    pub colour: Paint,
    pub weight: TextStyleWeight,
    pub shadow: Option<(Paint, f64)>,
}

impl<'a> Canvas<'a> {
    pub(super) fn apply_toy_font(&self, family: &str, size_px: f64, weight: TextStyleWeight) {
        let cairo_weight = match weight {
            TextStyleWeight::Normal => cairo::FontWeight::Normal,
            TextStyleWeight::SemiBold | TextStyleWeight::Bold => cairo::FontWeight::Bold,
        };
        self.cr
            .select_font_face(family, cairo::FontSlant::Normal, cairo_weight);
        self.cr.set_font_size(size_px);
    }

    pub(super) fn digit_origin_x(&self, cx: f64, text: &str) -> Result<f64, CairoError> {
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
    /// Returns the text extents used for centring; the shadow draws first at the
    /// same offset as the suite text shadow.
    pub fn draw_glyph(
        &self,
        cx: f64,
        cy: f64,
        text: &str,
        style: &GlyphStyle<'_>,
    ) -> Result<GlyphExtents, CairoError> {
        self.apply_toy_font(style.family, style.size_px, style.weight);
        let extents: GlyphExtents = self.cr.text_extents(text)?.into();
        let tx = cx - extents.width / 2.0 - extents.x_bearing;
        let ty = cy - extents.height / 2.0 - extents.y_bearing;
        self.paint_glyph_run(tx, ty, text, style.colour, style.shadow)?;
        Ok(extents)
    }

    /// Draw a numeric readout centred on a fixed tabular cell.
    /// The horizontal origin comes from a reference zero string of equal length;
    /// non-digit text falls back to ink centring.
    pub fn draw_digits(&self, glyph: &GlyphRun<'_>) -> Result<GlyphExtents, CairoError> {
        let GlyphRun {
            centre,
            text,
            family,
            size_px,
            colour,
            weight,
            shadow,
        } = *glyph;
        self.apply_toy_font(family, size_px, weight);
        let extents: GlyphExtents = self.cr.text_extents(text)?.into();
        let tx = self.digit_origin_x(centre.x, text)?;
        let ty = centre.y - extents.height / 2.0 - extents.y_bearing;
        self.paint_glyph_run(tx, ty, text, colour, shadow)?;
        Ok(extents)
    }

    /// Draw a glyph centred in `bounds`, recorded into a surface sized to the
    /// widget box before compositing. The box clips the glyph and keeps its
    /// rasterisation identical to a Cairo node drawn under the scene scale.
    pub fn draw_glyph_boxed(
        &self,
        bounds: Rect,
        text: &str,
        style: &GlyphStyle<'_>,
    ) -> Result<GlyphExtents, CairoError> {
        let family = style.family;
        let size_px = style.size_px;
        let colour = style.colour;
        let cairo_weight = match style.weight {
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
            colour.apply(&cr);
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
    /// The origin goes through the context matrix so the glyph baseline is
    /// quantized once, as Gsk's Cairo renderer does.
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
    pub fn draw_layout_clipped(&self, x: f64, y: f64, clip: Rect, layout: &Layout) {
        let _ = self.cr.save();
        self.cr
            .rectangle(clip.x, clip.y, clip.width.max(0.0), clip.height.max(0.0));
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
    if !style.ligatures {
        let attr: pango::Attribute =
            pango::AttrFontFeatures::new("liga=0,clig=0,dlig=0,calt=0").into();
        apply_span_attribute(&attrs, attr, 0, text.len());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Canvas;

    fn font_features(layout: &pango::Layout) -> Vec<String> {
        layout
            .attributes()
            .map(|attrs| {
                attrs
                    .attributes()
                    .iter()
                    .filter(|attr| attr.type_() == pango::AttrType::FontFeatures)
                    .map(|attr| {
                        attr.clone()
                            .downcast::<pango::AttrFontFeatures>()
                            .expect("font features attribute")
                            .features()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn ligatures_are_off_by_default_and_prose_opts_in() {
        let (_surface, cr) = Canvas::new_surface(1, 1).unwrap();
        let canvas = Canvas::new(&cr);
        let off = TextStyle::new(14.0, Paint::new(1.0, 1.0, 1.0, 1.0));
        assert!(!off.ligatures);
        let layout = canvas.pango_layout_logical("office", &off);
        assert_eq!(font_features(&layout), vec!["liga=0,clig=0,dlig=0,calt=0"]);
        let still_off = off.clone().with_ligatures().without_ligatures();
        assert!(!still_off.ligatures);
        let layout = canvas.pango_layout_logical("office", &still_off);
        assert_eq!(font_features(&layout), vec!["liga=0,clig=0,dlig=0,calt=0"]);
        let prose = off.with_ligatures();
        assert!(prose.ligatures);
        let layout = canvas.pango_layout_logical("office", &prose);
        assert!(font_features(&layout).is_empty());
    }

    #[test]
    fn font_features_disable_fi_ligature_glyphs() {
        let (_surface, cr) = Canvas::new_surface(1, 1).unwrap();
        let canvas = Canvas::new(&cr);
        let glyphs = |layout: &pango::Layout| {
            layout
                .lines()
                .iter()
                .flat_map(|line| line.runs())
                .flat_map(|run| {
                    run.glyph_string()
                        .glyph_info()
                        .iter()
                        .map(|info| info.glyph())
                        .collect::<Vec<u32>>()
                })
                .collect::<Vec<u32>>()
        };
        let mut dejavu = TextStyle::new(14.0, Paint::new(1.0, 1.0, 1.0, 1.0));
        dejavu.family = "DejaVu Sans".to_string();
        let off_layout = canvas.pango_layout_logical("fi", &dejavu);
        let on_layout = canvas.pango_layout_logical("fi", &dejavu.with_ligatures());
        assert_eq!(glyphs(&off_layout).len(), 2);
        assert_eq!(glyphs(&on_layout).len(), 1);
        let mut jetbrains = TextStyle::new(14.0, Paint::new(1.0, 1.0, 1.0, 1.0));
        jetbrains.family = "JetBrainsMono Nerd Font".to_string();
        for text in ["->", "=="] {
            let off = glyphs(&canvas.pango_layout_logical(text, &jetbrains));
            let on =
                glyphs(&canvas.pango_layout_logical(text, &jetbrains.clone().with_ligatures()));
            assert_eq!(off.len(), text.chars().count(), "{text:?}");
            assert_ne!(
                off, on,
                "contextual ligature feature stays enabled for {text:?}"
            );
        }
    }
}
