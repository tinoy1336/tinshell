//! Shared frosted popup surface: backdrop blur snapshot, glass fill and fade.

use std::rc::Rc;

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect};

use crate::glow::blur_argb32;

/// Fade duration for popup open and close transitions.
pub const POPUP_FADE_MS: u64 = 140;

/// Logical blur size matching the compositor window blur the notes and
/// promptd glass use.
const POPUP_BLUR_SIZE: f64 = 4.0;
/// Pass count matching the compositor window blur passes.
const POPUP_BLUR_PASSES: usize = 2;

/// Blur radius token shared by frosted menus and popups.
pub const POPUP_MENU_BLUR_RADIUS: f64 = 20.0;

/// Glass tokens for a frosted popup surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupSurfaceSpec {
    pub fill: Paint,
    pub underlay: Paint,
    pub border: Paint,
    pub radius: f64,
    pub blur: f64,
}

/// Shared frosted menu surface tokens from the card style.
pub fn frosted_menu_spec(style: &crate::UiStyle, underlay: Paint) -> PopupSurfaceSpec {
    PopupSurfaceSpec {
        fill: style.panel,
        underlay,
        border: style.hairline,
        radius: style.panel_radius,
        blur: POPUP_MENU_BLUR_RADIUS,
    }
}

/// Shared frosted popup surface tokens with explicit radius and blur.
pub fn frosted_popup_spec(
    style: &crate::UiStyle,
    underlay: Paint,
    radius: f64,
    blur: f64,
) -> PopupSurfaceSpec {
    PopupSurfaceSpec {
        fill: style.panel,
        underlay,
        border: style.hairline,
        radius,
        blur,
    }
}

/// Clamp a popup panel below its anchor, flipping above when it would cross
/// the bottom edge and keeping a 4 px margin inside the surface.
pub fn place_popup_panel(anchor: Rect, surface: Rect, width: f64, height: f64, gap: f64) -> Rect {
    let mut x = (anchor.x + (anchor.width - width) / 2.0).floor();
    let mut y = (anchor.bottom() + gap).round();
    if y + height > surface.bottom() - 4.0 {
        y = (anchor.y - gap - height).round();
    }
    let max_x = (surface.right() - 4.0 - width).max(4.0);
    let max_y = (surface.bottom() - 4.0 - height).max(4.0);
    x = x.clamp(4.0, max_x);
    y = y.clamp(4.0, max_y);
    Rect::new(x, y, width, height)
}

/// Cache key for a frosted popup snapshot from its rect, canvas scale and
/// caller-owned content fingerprint.
pub fn frosted_popup_cache_key(
    rect: Rect,
    surface: Rect,
    scale_x: f64,
    scale_y: f64,
    fingerprint: u64,
) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    rect.x.to_bits().hash(&mut hasher);
    rect.y.to_bits().hash(&mut hasher);
    rect.width.to_bits().hash(&mut hasher);
    rect.height.to_bits().hash(&mut hasher);
    surface.width.to_bits().hash(&mut hasher);
    surface.height.to_bits().hash(&mut hasher);
    scale_x.to_bits().hash(&mut hasher);
    scale_y.to_bits().hash(&mut hasher);
    fingerprint.hash(&mut hasher);
    hasher.finish()
}

/// Reusable frosted popup that owns its blur cache and fade opacity input.
/// Annotate colour pickers, Files menus and popover surfaces call this one
/// type instead of carrying a private snapshot cache.
pub struct FrostedPopup {
    pub spec: PopupSurfaceSpec,
    pub cache: Option<PopupSurfaceCache>,
    pub key: u64,
}

impl FrostedPopup {
    /// Build a frosted menu popup using the shared panel tokens.
    pub fn menu(style: &crate::UiStyle, underlay: Paint) -> Self {
        Self {
            spec: frosted_menu_spec(style, underlay),
            cache: None,
            key: 0,
        }
    }

    /// Build a frosted popup with an explicit radius and blur.
    pub fn new(style: &crate::UiStyle, underlay: Paint, radius: f64, blur: f64) -> Self {
        Self {
            spec: frosted_popup_spec(style, underlay, radius, blur),
            cache: None,
            key: 0,
        }
    }

    /// Set the cache key from rect, canvas scale and content fingerprint.
    pub fn with_key(
        mut self,
        rect: Rect,
        surface: Rect,
        scale: (f64, f64),
        fingerprint: u64,
    ) -> Self {
        self.key = frosted_popup_cache_key(rect, surface, scale.0, scale.1, fingerprint);
        self
    }

    /// Paint the frosted panel and its content at `opacity`; zero opacity
    /// skips painting entirely.
    pub fn paint(
        &mut self,
        canvas: &Canvas,
        rect: Rect,
        opacity: f64,
        content: impl FnOnce(&Canvas),
    ) -> bool {
        paint_frosted_popup(
            canvas,
            rect,
            &self.spec,
            self.key,
            &mut self.cache,
            opacity,
            content,
        )
    }
}

/// Style and cache identity for a frosted menu panel.
pub struct FrostedMenuSpec<'a> {
    pub style: &'a crate::UiStyle,
    pub underlay: Paint,
    pub key: u64,
    pub opacity: f64,
}

/// Paint a frosted menu panel with shared tokens, returning whether the blur
/// snapshot path was used. Zero opacity skips painting.
pub fn paint_frosted_menu(
    canvas: &Canvas,
    rect: Rect,
    menu: &FrostedMenuSpec<'_>,
    cache: &mut Option<PopupSurfaceCache>,
    content: impl FnOnce(&Canvas),
) -> bool {
    let spec = frosted_menu_spec(menu.style, menu.underlay);
    paint_frosted_popup(canvas, rect, &spec, menu.key, cache, menu.opacity, content)
}

/// Cached blurred backdrop snapshot for one popup surface.
pub struct PopupSurfaceCache {
    pub key: u64,
    pub surface: Rc<cairo::ImageSurface>,
    pub left: i32,
    pub top: i32,
}

/// Fade phase of a popup open/close transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupFadePhase {
    Opening,
    Open,
    Closing,
    Closed,
}

/// Shared popup fade state with deterministic frame deadlines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupFade {
    pub phase: PopupFadePhase,
    pub start_ms: u64,
    pub duration_ms: u64,
}

impl Default for PopupFade {
    fn default() -> Self {
        Self::open()
    }
}

impl PopupFade {
    pub fn open() -> Self {
        Self {
            phase: PopupFadePhase::Open,
            start_ms: 0,
            duration_ms: POPUP_FADE_MS,
        }
    }

    pub fn opening(now_ms: u64) -> Self {
        Self {
            phase: PopupFadePhase::Opening,
            start_ms: now_ms,
            duration_ms: POPUP_FADE_MS,
        }
    }

    pub fn closing(now_ms: u64) -> Self {
        Self {
            phase: PopupFadePhase::Closing,
            start_ms: now_ms,
            duration_ms: POPUP_FADE_MS,
        }
    }

    fn progress(&self, now_ms: u64) -> f64 {
        if self.duration_ms == 0 {
            return 1.0;
        }
        ((now_ms.saturating_sub(self.start_ms)) as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
    }

    pub fn opacity(&self, now_ms: u64) -> f64 {
        let t = self.progress(now_ms);
        let eased = t * t * (3.0 - 2.0 * t);
        match self.phase {
            PopupFadePhase::Opening => eased,
            PopupFadePhase::Open => 1.0,
            PopupFadePhase::Closing => 1.0 - eased,
            PopupFadePhase::Closed => 0.0,
        }
    }

    pub fn is_visible(&self, now_ms: u64) -> bool {
        self.phase != PopupFadePhase::Closed && self.opacity(now_ms) > 0.0
    }

    pub fn is_interactive(&self, now_ms: u64) -> bool {
        matches!(self.phase, PopupFadePhase::Opening | PopupFadePhase::Open)
            && self.opacity(now_ms) > 0.0
    }

    pub fn tick(&mut self, now_ms: u64) -> bool {
        match self.phase {
            PopupFadePhase::Opening if self.progress(now_ms) >= 1.0 => {
                self.phase = PopupFadePhase::Open;
                true
            }
            PopupFadePhase::Closing if self.progress(now_ms) >= 1.0 => {
                self.phase = PopupFadePhase::Closed;
                true
            }
            _ => false,
        }
    }

    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        match self.phase {
            PopupFadePhase::Opening | PopupFadePhase::Closing => {
                let deadline = self.start_ms.saturating_add(self.duration_ms);
                (deadline > now_ms).then_some(deadline)
            }
            PopupFadePhase::Open | PopupFadePhase::Closed => None,
        }
    }
}

/// Build a blurred underlay snapshot at the current canvas scale.
pub fn build_backdrop_blur(
    canvas: &Canvas,
    rect: Rect,
    blur: f64,
    fill: Paint,
    underlay: Paint,
) -> Option<(Rc<cairo::ImageSurface>, i32, i32)> {
    let cr = canvas.context();
    let target = cr.target();
    target.flush();
    let mapped = target.map_to_image(None).ok()?;
    let surface_width = mapped.width();
    let surface_height = mapped.height();
    let stride = mapped.stride();
    if surface_width <= 0 || surface_height <= 0 || stride <= 0 {
        return None;
    }
    let (x0, y0) = cr.user_to_device(rect.x, rect.y);
    let (x1, y1) = cr.user_to_device(rect.right(), rect.bottom());
    let left = (x0.floor() as i32).clamp(0, surface_width);
    let top = (y0.floor() as i32).clamp(0, surface_height);
    let right = (x1.ceil() as i32).clamp(left, surface_width);
    let bottom = (y1.ceil() as i32).clamp(top, surface_height);
    let width = right - left;
    let height = bottom - top;
    if width <= 1 || height <= 1 {
        return None;
    }
    let stride_usize = stride as usize;
    let row_bytes = width as usize * 4;
    let mut region = vec![0u8; row_bytes * height as usize];
    let read = mapped
        .with_data(|data| {
            for row in 0..height as usize {
                let source = (top as usize + row) * stride_usize + left as usize * 4;
                let destination = row * row_bytes;
                region[destination..destination + row_bytes]
                    .copy_from_slice(&data[source..source + row_bytes]);
            }
        })
        .is_ok();
    drop(mapped);
    if !read {
        return None;
    }
    let scale = cr
        .user_to_device_distance(1.0, 0.0)
        .map(|(sx, _)| sx.abs())
        .unwrap_or(1.0);
    // Manual snapshots use the compositor window blur kernel rather than the
    // larger layer frost token so row shapes stay discernible through the glass.
    let radius = ((blur.min(POPUP_BLUR_SIZE) * scale).round() as usize)
        .max(1)
        .min((width.min(height) / 2).max(1) as usize);
    blur_argb32(
        &mut region,
        width as usize,
        height as usize,
        radius,
        POPUP_BLUR_PASSES,
    );
    let fill_alpha = fill.a.clamp(0.0, 1.0);
    let underlay_alpha = underlay.a.clamp(0.0, 1.0);
    // The popup paints the shared panel token over the captured card surface,
    // matching a promptd glass sheet over the files card. Blurred content only
    // adds positive delta above the card baseline, so a dark underlay never darkens it.
    let glass_alpha = glass_scale(fill, underlay);
    let out_alpha = (glass_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
    let max_channel = f64::from(out_alpha);
    let pass = 1.0 - fill_alpha;
    let fill_premul = [
        fill.b * fill_alpha * 255.0,
        fill.g * fill_alpha * 255.0,
        fill.r * fill_alpha * 255.0,
    ];
    let base_premul = [
        underlay.b * underlay_alpha * 255.0,
        underlay.g * underlay_alpha * 255.0,
        underlay.r * underlay_alpha * 255.0,
    ];
    let mut tint_base = [0.0; 3];
    for channel in 0..3 {
        tint_base[channel] = fill_premul[channel] + base_premul[channel] * pass;
    }
    for pixel in region.chunks_exact_mut(4) {
        for channel in 0..3 {
            let delta = (f64::from(pixel[channel]) - base_premul[channel]).max(0.0) * pass;
            pixel[channel] = (tint_base[channel] + delta).clamp(0.0, max_channel).round() as u8;
        }
        pixel[3] = out_alpha;
    }
    let blurred = cairo::ImageSurface::create_for_data(
        region,
        cairo::Format::ARgb32,
        width,
        height,
        width * 4,
    )
    .ok()?;
    Some((Rc::new(blurred), left, top))
}

/// Alpha of the shared panel fill drawn over the captured card surface.
pub fn glass_scale(fill: Paint, underlay: Paint) -> f64 {
    let fill_alpha = fill.a.clamp(0.0, 1.0);
    let underlay_alpha = underlay.a.clamp(0.0, 1.0);
    fill_alpha + underlay_alpha * (1.0 - fill_alpha)
}

/// Shared panel colour at the composited glass scale for a flat fallback fill.
pub fn glass_fill(fill: Paint, underlay: Paint) -> Paint {
    Paint {
        a: glass_scale(fill, underlay),
        ..fill
    }
}

fn paint_blurred_backdrop(
    canvas: &Canvas,
    rect: Rect,
    radii: CornerRadii,
    surface: &cairo::ImageSurface,
    left: i32,
    top: i32,
) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    canvas.rounded_rect_path(rect, radii);
    cr.clip();
    let _ = cr.save();
    cr.identity_matrix();
    cr.set_operator(cairo::Operator::Source);
    let _ = cr.set_source_surface(surface, left as f64, top as f64);
    let _ = cr.paint();
    let _ = cr.restore();
    let _ = cr.restore();
}

/// Paint one frosted popup surface with a cached blur snapshot and fade opacity.
/// Returns true when the snapshot blur path was used, false when the glass fill
/// fallback was painted instead.
pub fn paint_frosted_popup(
    canvas: &Canvas,
    rect: Rect,
    spec: &PopupSurfaceSpec,
    key: u64,
    cache: &mut Option<PopupSurfaceCache>,
    opacity: f64,
    content: impl FnOnce(&Canvas),
) -> bool {
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return false;
    }
    let radii = CornerRadii::uniform(spec.radius);
    let cached = cache
        .as_ref()
        .filter(|entry| entry.key == key)
        .map(|entry| (entry.surface.clone(), entry.left, entry.top));
    let (surface, left, top) = if let Some(cached) = cached {
        (Some(cached.0), cached.1, cached.2)
    } else if let Some((surface, left, top)) =
        build_backdrop_blur(canvas, rect, spec.blur, spec.fill, spec.underlay)
    {
        *cache = Some(PopupSurfaceCache {
            key,
            surface: surface.clone(),
            left,
            top,
        });
        (Some(surface), left, top)
    } else {
        (None, 0, 0)
    };
    let used_blur = surface.is_some();
    let cr = canvas.context();
    let _ = cr.save();
    cr.push_group();
    {
        let group = Canvas::new(cr);
        if let Some(surface) = surface {
            paint_blurred_backdrop(&group, rect, radii, surface.as_ref(), left, top);
        } else {
            group.fill_rounded_rect_masked(rect, radii, glass_fill(spec.fill, spec.underlay));
        }
        group.stroke_rounded_rect(rect, radii, spec.border, 1.0);
        content(&group);
    }
    let _ = cr.pop_group_to_source();
    let pattern = cr.source();
    // Cross-fade the glass layer over the content it covers: an Over composite
    // would keep the destination's opaque rows and raise the panel alpha past
    // the promptd glass opacity.
    let _ = cr.save();
    cr.new_path();
    canvas.rounded_rect_path(rect, radii);
    cr.clip();
    cr.set_operator(cairo::Operator::DestOut);
    cr.set_source_rgba(0.0, 0.0, 0.0, opacity);
    let _ = cr.paint();
    let _ = cr.restore();
    let _ = cr.save();
    cr.set_operator(cairo::Operator::Add);
    let _ = cr.set_source(&pattern);
    let _ = cr.paint_with_alpha(opacity);
    let _ = cr.restore();
    let _ = cr.restore();
    used_blur
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HeadlessSurface, RenderTarget, UiStyle};
    use tinshell_draw::Rect;

    #[test]
    fn fade_timeline_opens_holds_closes_and_exposes_deadlines() {
        let mut fade = PopupFade::opening(100);
        assert_eq!(fade.opacity(100), 0.0);
        assert!(!fade.is_interactive(100));
        assert_eq!(fade.next_deadline_ms(100), Some(100 + POPUP_FADE_MS));
        assert!((fade.opacity(100 + POPUP_FADE_MS / 2) - 0.5).abs() < 1e-9);
        assert!(fade.is_interactive(100 + POPUP_FADE_MS / 2));
        assert!(fade.tick(100 + POPUP_FADE_MS));
        assert_eq!(fade.phase, PopupFadePhase::Open);
        assert_eq!(fade.opacity(100 + POPUP_FADE_MS), 1.0);
        assert_eq!(fade.next_deadline_ms(100 + POPUP_FADE_MS), None);
        let mut closing = PopupFade::closing(300);
        assert_eq!(closing.opacity(300), 1.0);
        assert!(!closing.is_interactive(300));
        assert!((closing.opacity(300 + POPUP_FADE_MS / 2) - 0.5).abs() < 1e-9);
        assert_eq!(closing.next_deadline_ms(300), Some(300 + POPUP_FADE_MS));
        assert!(closing.tick(300 + POPUP_FADE_MS));
        assert_eq!(closing.phase, PopupFadePhase::Closed);
        assert!(!closing.is_visible(300 + POPUP_FADE_MS));
    }

    fn pixel(surface: &cairo::ImageSurface, x: i32, y: i32) -> [u8; 4] {
        let mut out = [0u8; 4];
        surface
            .with_data(|data| {
                let index = y as usize * surface.stride() as usize + x as usize * 4;
                out.copy_from_slice(&data[index..index + 4]);
            })
            .unwrap();
        out
    }

    fn panel_spec(style: &UiStyle) -> PopupSurfaceSpec {
        PopupSurfaceSpec {
            fill: style.panel,
            underlay: Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5),
            border: style.hairline,
            radius: style.panel_radius,
            blur: 20.0,
        }
    }

    fn expected_glass(fill: Paint, underlay: Paint) -> [u8; 4] {
        let fill_alpha = fill.a;
        let underlay_alpha = underlay.a;
        let pass = 1.0 - fill_alpha;
        [
            (fill.b * fill_alpha * 255.0 + underlay.b * underlay_alpha * 255.0 * pass).round()
                as u8,
            (fill.g * fill_alpha * 255.0 + underlay.g * underlay_alpha * 255.0 * pass).round()
                as u8,
            (fill.r * fill_alpha * 255.0 + underlay.r * underlay_alpha * 255.0 * pass).round()
                as u8,
            ((fill_alpha + underlay_alpha * pass) * 255.0).round() as u8,
        ]
    }

    #[test]
    fn frosted_popup_base_matches_shared_panel_token() {
        let style = UiStyle::builtin();
        let spec = panel_spec(&style);
        let rect = Rect::new(20.0, 20.0, 200.0, 80.0);
        let surface = HeadlessSurface::render(RenderTarget::new(240.0, 120.0, 1.0), |canvas| {
            canvas.fill_rect(Rect::new(0.0, 0.0, 240.0, 120.0), spec.underlay);
            let mut cache = None;
            paint_frosted_popup(canvas, rect, &spec, 7, &mut cache, 1.0, |_| {});
        })
        .unwrap();
        let expected = expected_glass(spec.fill, spec.underlay);
        assert_eq!(spec.fill, style.panel);
        assert_eq!(expected, [13, 9, 8, 191]);
        for y in 28..92 {
            for x in 28..212 {
                assert_eq!(
                    pixel(&surface, x, y),
                    expected,
                    "glass base equals shared panel token over the card surface at ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn frosted_popup_adds_positive_underlay_delta_without_darkening() {
        let style = UiStyle::builtin();
        let spec = panel_spec(&style);
        let rect = Rect::new(20.0, 20.0, 200.0, 80.0);
        let surface = HeadlessSurface::render(RenderTarget::new(240.0, 120.0, 1.0), |canvas| {
            canvas.fill_rect(Rect::new(0.0, 0.0, 240.0, 120.0), spec.underlay);
            canvas.fill_rect(
                Rect::new(45.0, 35.0, 50.0, 50.0),
                Paint::new(0.0, 0.0, 0.0, 1.0),
            );
            canvas.fill_rect(
                Rect::new(145.0, 35.0, 50.0, 50.0),
                Paint::new(0.9, 0.1, 0.1, 1.0),
            );
            let mut cache = None;
            paint_frosted_popup(canvas, rect, &spec, 8, &mut cache, 1.0, |_| {});
        })
        .unwrap();
        let base = expected_glass(spec.fill, spec.underlay);
        let dark = pixel(&surface, 70, 60);
        assert_eq!(dark, base, "dark underlay never darkens the glass tint");
        let coloured = pixel(&surface, 170, 60);
        assert_eq!(coloured[3], base[3]);
        assert!(coloured.iter().zip(base.iter()).all(|(c, b)| c >= b));
        assert!(
            coloured[2] > base[2] + 20,
            "bright red content adds positive red delta: {coloured:?} vs {base:?}"
        );
        for y in 28..92 {
            for x in 28..212 {
                let sample = pixel(&surface, x, y);
                assert_eq!(sample[3], base[3], "glass alpha stays uniform");
                for channel in 0..3 {
                    assert!(
                        sample[channel] >= base[channel],
                        "underlay delta is additive only at ({x}, {y}): {sample:?} vs {base:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn frosted_popup_fades_from_dest_to_glass_with_positive_delta() {
        let style = UiStyle::builtin();
        let spec = panel_spec(&style);
        let rect = Rect::new(20.0, 20.0, 200.0, 80.0);
        let render = |opacity: f64| {
            HeadlessSurface::render(RenderTarget::new(240.0, 120.0, 1.0), |canvas| {
                canvas.fill_rect(Rect::new(0.0, 0.0, 240.0, 120.0), spec.underlay);
                canvas.fill_rect(
                    Rect::new(145.0, 35.0, 50.0, 50.0),
                    Paint::new(0.9, 0.1, 0.1, 1.0),
                );
                let mut cache = None;
                paint_frosted_popup(canvas, rect, &spec, 9, &mut cache, opacity, |_| {});
            })
            .unwrap()
        };
        let full = render(1.0);
        let half = render(0.5);
        let zero = render(0.0);
        let full_pixel = pixel(&full, 170, 60);
        let half_pixel = pixel(&half, 170, 60);
        let zero_pixel = pixel(&zero, 170, 60);
        assert_eq!(full_pixel[3], expected_glass(spec.fill, spec.underlay)[3]);
        assert!(
            zero_pixel[3] > half_pixel[3] && half_pixel[3] > full_pixel[3],
            "fade alpha interpolates from dest to glass"
        );
        for channel in 0..3 {
            let low = zero_pixel[channel].min(full_pixel[channel]);
            let high = zero_pixel[channel].max(full_pixel[channel]);
            assert!(half_pixel[channel] >= low && half_pixel[channel] <= high);
        }
    }

    #[test]
    fn translucent_card_underlay_bleeds_bright_rows_without_darkening() {
        let style = UiStyle::builtin();
        let card = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
        let spec = PopupSurfaceSpec {
            fill: style.panel,
            underlay: card,
            border: style.hairline,
            radius: style.panel_radius,
            blur: 10.0,
        };
        let rect = Rect::new(20.0, 20.0, 160.0, 70.0);
        let render = |content: bool| {
            HeadlessSurface::render(RenderTarget::new(220.0, 110.0, 1.0), |canvas| {
                canvas.fill_rect(Rect::new(0.0, 0.0, 220.0, 110.0), card);
                if content {
                    canvas.fill_rect(
                        Rect::new(80.0, 25.0, 50.0, 50.0),
                        Paint::new(1.0, 1.0, 1.0, 1.0),
                    );
                }
                let mut cache = None;
                paint_frosted_popup(canvas, rect, &spec, 11, &mut cache, 1.0, |_| {});
            })
            .unwrap()
        };
        let empty = render(false);
        let rows = render(true);
        let base = expected_glass(style.panel, card);
        let blank = pixel(&empty, 40, 80);
        assert_eq!(blank, base);
        let lit = pixel(&rows, 100, 50);
        let unlit = pixel(&empty, 100, 50);
        assert_eq!(lit[3], base[3], "blurred row keeps the uniform glass alpha");
        assert!(
            lit[0] > unlit[0] + 20 && lit[1] > unlit[1] + 20 && lit[2] > unlit[2] + 20,
            "blurred bright content adds positive delta: {lit:?} vs {unlit:?}"
        );
    }

    #[test]
    fn frosted_popup_keeps_small_text_row_pattern_discernible_at_1x_and_2x() {
        let style = UiStyle::builtin();
        let spec = panel_spec(&style);
        let rect = Rect::new(20.0, 20.0, 200.0, 80.0);
        for scale in [1.0, 2.0] {
            let surface =
                HeadlessSurface::render(RenderTarget::new(240.0, 120.0, scale), |canvas| {
                    canvas.fill_rect(Rect::new(0.0, 0.0, 240.0, 120.0), spec.underlay);
                    for row in 0..5 {
                        let y = 26.0 + 14.0 * row as f64;
                        for col in 0..12 {
                            canvas.fill_rect(
                                Rect::new(28.0 + 15.0 * col as f64, y, 10.0, 6.0),
                                Paint::new(1.0, 1.0, 1.0, 1.0),
                            );
                        }
                    }
                    let mut cache = None;
                    paint_frosted_popup(canvas, rect, &spec, 12, &mut cache, 1.0, |_| {});
                })
                .unwrap();
            let base = expected_glass(spec.fill, spec.underlay);
            let base_lum = (usize::from(base[0]) + usize::from(base[1]) + usize::from(base[2])) / 3;
            let inset = (6.0 * scale) as i32;
            let mut min_lum = usize::MAX;
            let mut max_lum = 0usize;
            for y in (rect.y * scale) as i32 + inset..(rect.bottom() * scale) as i32 - inset {
                for x in (rect.x * scale) as i32 + inset..(rect.right() * scale) as i32 - inset {
                    let sample = pixel(&surface, x, y);
                    assert_eq!(sample[3], base[3], "{scale}x glass alpha stays uniform");
                    assert!(
                        sample.iter().zip(base.iter()).all(|(c, b)| c >= b),
                        "{scale}x glass only adds positive delta at ({x}, {y})"
                    );
                    let lum =
                        (usize::from(sample[0]) + usize::from(sample[1]) + usize::from(sample[2]))
                            / 3;
                    min_lum = min_lum.min(lum);
                    max_lum = max_lum.max(lum);
                }
            }
            assert!(
                max_lum >= base_lum + 15,
                "{scale}x blurred rows remain visible: max={max_lum} base={base_lum}"
            );
            assert!(
                max_lum - min_lum >= 20,
                "{scale}x small text rows stay distinguishable, contrast={} max={max_lum} min={min_lum}",
                max_lum - min_lum
            );
        }
    }

    #[test]
    fn frosted_popup_places_device_rect_at_scaled_offsets() {
        let style = UiStyle::builtin();
        let spec = panel_spec(&style);
        let rect = Rect::new(20.0, 20.0, 100.0, 40.0);
        let surface = HeadlessSurface::render(RenderTarget::new(200.0, 90.0, 2.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 200.0, 90.0),
                Paint::new(0.3, 0.3, 0.3, 1.0),
            );
            let mut cache = None;
            paint_frosted_popup(canvas, rect, &spec, 3, &mut cache, 1.0, |_| {});
        })
        .unwrap();
        let glass_alpha = expected_glass(spec.fill, spec.underlay)[3];
        assert_eq!(pixel(&surface, 100, 80)[3], glass_alpha);
        assert_eq!(pixel(&surface, 20, 20)[3], 255);
        assert_eq!(pixel(&surface, 250, 130)[3], 255);
    }
    #[test]
    fn shared_menu_api_clips_panel_inside_surface_and_skips_zero_opacity() {
        let surface = Rect::new(0.0, 0.0, 300.0, 200.0);
        let anchor = Rect::new(280.0, 170.0, 32.0, 20.0);
        let rect = place_popup_panel(anchor, surface, 120.0, 90.0, 4.0);
        assert!(rect.right() <= surface.right() - 4.0 + 0.001);
        assert!(rect.bottom() <= surface.bottom() - 4.0 + 0.001);
        assert!(rect.y < anchor.y, "flips above when below overflows");
        let style = UiStyle::builtin();
        let mut popup = FrostedPopup::menu(
            &style,
            Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5),
        );
        let mut painted = false;
        let _ =
            crate::HeadlessSurface::render(crate::RenderTarget::new(300.0, 200.0, 1.0), |canvas| {
                painted = popup.paint(canvas, Rect::new(20.0, 20.0, 120.0, 80.0), 0.0, |_| {});
            });
        assert!(!painted, "zero opacity skips painting");
    }
}
