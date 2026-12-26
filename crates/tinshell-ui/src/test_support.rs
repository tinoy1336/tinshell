use tinshell_draw::{Canvas, Rect, TextStyle};

pub(crate) fn surface_bytes(surface: &mut cairo::ImageSurface) -> Vec<u8> {
    surface.flush();
    let data = surface.data().unwrap();
    data.to_vec()
}

pub(crate) fn render_scaled(
    scale: f64,
    size: Rect,
    clip: Option<Rect>,
    draw: impl FnOnce(&Canvas),
) -> Vec<u8> {
    let (mut surface, cr) =
        Canvas::new_surface((size.width * scale) as i32, (size.height * scale) as i32).unwrap();
    {
        let canvas = Canvas::new(&cr);
        cr.scale(scale, scale);
        if let Some(rect) = clip {
            let _ = cr.save();
            cr.rectangle(rect.x, rect.y, rect.width.max(0.0), rect.height.max(0.0));
            cr.clip();
        }
        draw(&canvas);
        if clip.is_some() {
            let _ = cr.restore();
        }
    }
    drop(cr);
    surface_bytes(&mut surface)
}

fn fitted_style(style: &TextStyle, rect: Rect) -> TextStyle {
    let mut fitted = style.clone();
    fitted.wrap_width = Some(rect.width.max(0.0));
    fitted.ellipsize = true;
    fitted
}

pub(crate) fn vertical_ink_clip(
    scale: f64,
    text: &str,
    style: &TextStyle,
    rect: Rect,
    logical: bool,
) -> Rect {
    let (surface, cr) = Canvas::new_surface(1, 1).unwrap();
    let canvas = Canvas::new(&cr);
    cr.scale(scale, scale);
    let fitted = fitted_style(style, rect);
    let layout = if logical {
        canvas.pango_layout_logical(text, &fitted)
    } else {
        canvas.pango_layout(text, &fitted)
    };
    let metrics = canvas.layout_metrics(&layout);
    let y = rect.y + (rect.height - metrics.logical_height) / 2.0;
    let clip = Rect::new(0.0, y + metrics.ink_y, 600.0, metrics.ink_height);
    drop(cr);
    drop(surface);
    clip
}

pub(crate) fn assert_vertical_ink_clip_keeps_pixels(
    label: &str,
    scale: f64,
    text: &str,
    style: &TextStyle,
    rect: Rect,
    logical: bool,
    draw: impl Fn(&Canvas),
) {
    let clip = vertical_ink_clip(scale, text, style, rect, logical);
    let size = Rect::new(0.0, 0.0, 220.0, 80.0);
    let unclipped = render_scaled(scale, size, None, |canvas| draw(canvas));
    let clipped = render_scaled(scale, size, Some(clip), |canvas| draw(canvas));
    assert_eq!(
        clipped, unclipped,
        "{label}: {text:?} at scale {scale} was clipped by vertical ink bounds {clip:?}"
    );
}

pub(crate) fn builtin_style() -> crate::style::UiStyle {
    crate::style::UiStyle::builtin()
}
