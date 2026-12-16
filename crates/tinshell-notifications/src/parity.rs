//! Deterministic renders of the captured notification scenarios.

use std::path::Path;

use tinshell_ui::{
    Canvas, CornerRadii, HeadlessSurface, Paint, Rect, RenderTarget, TextStyle, TextStyleWeight,
    UiError,
};

use crate::style::NotificationStyle;

const FAMILY: &str = "JetBrainsMono Nerd Font";
const DEFAULT_FONT_SIZE: f64 = 23893.0 / 1024.0;

/// Captured notification window scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationScenario {
    PopupLow,
    PopupNormal,
    PopupCritical,
    PopupImageNormal,
    PopupStackedTwo,
    CentreEmpty,
    CentrePopulated,
    CentreDndOn,
}

impl NotificationScenario {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "notifications-popup-low" => Some(Self::PopupLow),
            "notifications-popup-normal" => Some(Self::PopupNormal),
            "notifications-popup-critical" => Some(Self::PopupCritical),
            "notifications-popup-image-normal" => Some(Self::PopupImageNormal),
            "notifications-popup-stacked-two" => Some(Self::PopupStackedTwo),
            "notifications-centre-empty" => Some(Self::CentreEmpty),
            "notifications-centre-populated" => Some(Self::CentrePopulated),
            "notifications-centre-dnd-on" => Some(Self::CentreDndOn),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::PopupLow => "notifications-popup-low",
            Self::PopupNormal => "notifications-popup-normal",
            Self::PopupCritical => "notifications-popup-critical",
            Self::PopupImageNormal => "notifications-popup-image-normal",
            Self::PopupStackedTwo => "notifications-popup-stacked-two",
            Self::CentreEmpty => "notifications-centre-empty",
            Self::CentrePopulated => "notifications-centre-populated",
            Self::CentreDndOn => "notifications-centre-dnd-on",
        }
    }
}

fn paint(style: &NotificationStyle, colour: crate::style::Rgba) -> Paint {
    let _ = style;
    Paint::new(colour.r, colour.g, colour.b, colour.a)
}

fn text_style(size: f64, colour: Paint, weight: TextStyleWeight) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.family = FAMILY.to_string();
    style.weight = weight;
    style
}

fn draw_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    xalign: f64,
) {
    let style = text_style(size, colour, weight);
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let (pixel_w, pixel_h) = canvas.layout_pixel_size(&layout);
    let pixel_w = f64::from(pixel_w);
    let pixel_h = f64::from(pixel_h);
    let x = if xalign <= 0.0 {
        rect.x
    } else if xalign >= 1.0 {
        rect.x + rect.width - metrics.logical_width
    } else {
        rect.x + ((rect.width - pixel_w) / 2.0).floor()
    };
    let y = rect.y + ((rect.height - pixel_h) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

fn draw_text_group_clipped(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) {
    let style = text_style(size, colour, weight);
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = rect.y + ((rect.height - f64::from(pixel_h)) / 2.0).floor();
    let matrix = canvas.context().matrix();
    let ink_device = matrix.yy() * (y + metrics.ink_y) + matrix.y0();
    if ink_device.fract() > 0.6 {
        let clip_device = ink_device.ceil() + 0.5;
        let clip_y = (clip_device - matrix.y0()) / matrix.yy();
        canvas.draw_layout_clipped(rect.x, y, -1000.0, clip_y, 4000.0, 4000.0, &layout);
        return;
    }
    canvas.draw_layout(rect.x, y, &layout);
}

fn draw_wrapped(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) {
    let mut style = text_style(size, colour, weight);
    style.wrap_width = Some(rect.width);
    let layout = canvas.pango_layout_logical(text, &style);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = rect.y + ((rect.height - f64::from(pixel_h)) / 2.0).floor();
    canvas.draw_layout(rect.x, y, &layout);
}

fn rounded(canvas: &Canvas, rect: Rect, radius: f64, colour: Paint) {
    canvas.fill_rounded_rect(rect, CornerRadii::uniform(radius), colour);
}

fn rounded_masked(canvas: &Canvas, rect: Rect, radius: f64, colour: Paint) {
    canvas.fill_rounded_rect_masked(rect, CornerRadii::uniform(radius), colour);
}

// Gtk paints the backdrop-filter copy layer with a ten-device-pixel rim whose
// partial edge rows composite one step lower than the interior.
fn rounded_backdrop_masked(canvas: &Canvas, rect: Rect, radius: f64, colour: Paint) {
    let cr = canvas.context();
    let matrix = cr.matrix();
    let dx0 = matrix.xx() * rect.x + matrix.x0();
    let dx1 = matrix.xx() * (rect.x + rect.width) + matrix.x0();
    let dy0 = matrix.yy() * rect.y + matrix.y0();
    let dy1 = matrix.yy() * (rect.y + rect.height) + matrix.y0();
    let inner = Rect::new(
        (dx0.round() + 10.0 - matrix.x0()) / matrix.xx(),
        (dy0.round() + 11.0 - matrix.y0()) / matrix.yy(),
        ((dx1.round() - 10.0) - (dx0.round() + 10.0)) / matrix.xx(),
        ((dy1.round() - 9.0) - (dy0.round() + 11.0)) / matrix.yy(),
    );
    let _ = cr.save();
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.new_path();
    canvas.gsk_rounded_rect_path(rect, CornerRadii::uniform(radius));
    canvas.gsk_rounded_rect_path(inner, CornerRadii::uniform(0.0));
    cr.clip();
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a * 0.995);
    let _ = cr.paint();
    let _ = cr.restore();
    let _ = cr.save();
    cr.new_path();
    canvas.gsk_rounded_rect_path(inner, CornerRadii::uniform(0.0));
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    let _ = cr.fill();
    let _ = cr.restore();
}

fn draw_icon_clipped(canvas: &Canvas, rect: Rect, icon: &crate::svg_icon::SvgIcon, radius: f64) {
    let cr = canvas.context();
    let _ = cr.save();
    canvas.gsk_rounded_rect_path(rect, CornerRadii::uniform(radius));
    cr.clip();
    crate::svg_icon::draw_icon(canvas, rect, icon);
    let _ = cr.restore();
}

fn draw_ellipse(canvas: &Canvas, rect: Rect, colour: Paint) {
    let cr = canvas.context();
    let _ = cr.save();
    let (cx, cy, rx, ry) = (
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        rect.width / 2.0,
        rect.height / 2.0,
    );
    cr.translate(cx, cy);
    cr.scale(rx, ry);
    cr.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
    let _ = cr.restore();
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    let _ = cr.fill();
}

struct CardSpec<'a> {
    y: f64,
    width: f64,
    height: f64,
    critical: bool,
    icon: &'a str,
    icon_rect: Rect,
    app_name: Rect,
    summary: &'a str,
    summary_rect: Rect,
    time_rect: Rect,
    close_rect: Rect,
    body: &'a str,
    body_rect: Rect,
    action: Option<(Rect, &'a str)>,
    image: Option<Rect>,
}

fn draw_card_layer(
    canvas: &Canvas,
    style: &NotificationStyle,
    card: &CardSpec<'_>,
    image_path: Option<&Path>,
) {
    let rect = Rect::new(0.0, card.y, card.width, card.height);
    if card.critical {
        crate::shadow::draw_critical_shadow(canvas, rect, 14.0, paint(style, style.accent));
    } else {
        crate::shadow::draw_card_shadow(canvas, rect, 14.0);
    }
    let fill = if card.critical {
        paint(style, style.card_fill(true))
    } else {
        paint(style, style.card_fill(false))
    };
    rounded(canvas, rect, 14.0, fill);
    let ink = paint(style, style.ink);
    let muted = paint(style, style.muted);
    let app_ink = Paint::new(1.0, 1.0, 1.0, 1.0);
    let body_ink = Paint::new(ink.r, ink.g, ink.b, 1.0);
    if let Some(icon) = crate::svg_icon::lookup(card.icon, 18) {
        draw_icon_clipped(canvas, card.icon_rect, &icon, card.icon_rect.width / 2.0);
    }
    canvas.paint_group(0.75, |group| {
        draw_text(
            group,
            card.app_name,
            "Harness",
            12.0,
            app_ink,
            TextStyleWeight::Normal,
            0.0,
        );
    });
    draw_text(
        canvas,
        card.summary_rect,
        card.summary,
        14.0,
        ink,
        TextStyleWeight::Bold,
        0.0,
    );
    draw_text(
        canvas,
        card.time_rect,
        "2 mins ago",
        14.0,
        muted,
        TextStyleWeight::Normal,
        1.0,
    );
    draw_ellipse(canvas, card.close_rect, paint(style, style.close_bg));
    draw_text(
        canvas,
        card.close_rect,
        "✕",
        DEFAULT_FONT_SIZE,
        muted,
        TextStyleWeight::Bold,
        0.5,
    );
    if let Some(image_rect) = card.image {
        rounded(
            canvas,
            image_rect,
            style.body_image_radius,
            Paint::new(1.0, 1.0, 1.0, 0.18),
        );
        if let Some(path) = image_path
            && let Ok(surface) = tinshell_ui::image::load_still_capped(
                path,
                (style.thumbnail_size * 2.0) as i32,
                (style.thumbnail_size * 2.0) as i32,
            )
        {
            let cr = canvas.context();
            let _ = cr.save();
            canvas.rounded_rect_path(image_rect, CornerRadii::uniform(style.body_image_radius));
            cr.clip();
            tinshell_ui::image::paint_image(canvas, &surface, image_rect, 1.0);
            let _ = cr.restore();
        }
    }
    {
        let cr = canvas.context();
        let _ = cr.save();
        cr.new_path();
        cr.rectangle(
            card.body_rect.x,
            card.body_rect.y + 3.0,
            card.body_rect.width,
            card.body_rect.height,
        );
        cr.clip();
        canvas.paint_group(0.92, |group| {
            draw_wrapped(
                group,
                card.body_rect,
                card.body,
                13.0,
                body_ink,
                TextStyleWeight::Normal,
            );
        });
        let _ = cr.restore();
    }
    if let Some((button, label)) = card.action {
        rounded(canvas, button, 12.0, paint(style, style.action_bg));
        draw_text(
            canvas,
            button,
            label,
            DEFAULT_FONT_SIZE,
            ink,
            TextStyleWeight::Bold,
            0.5,
        );
    }
}

fn popup_cards(scenario: NotificationScenario) -> (f64, f64, Vec<CardSpec<'static>>) {
    let normal_card = |y: f64, width: f64| CardSpec {
        y,
        width,
        height: 147.0,
        critical: false,
        icon: "utilities-terminal",
        icon_rect: Rect::new(20.0, y + 12.0, 18.0, 18.0),
        app_name: Rect::new(46.0, y + 6.0, 51.0, 31.0),
        summary: "Build finished",
        summary_rect: Rect::new(105.0, y + 6.0, width - 234.0, 31.0),
        time_rect: Rect::new(width - 122.0, y + 6.0, 85.0, 31.0),
        close_rect: Rect::new(width - 28.0, y + 6.0, 22.0, 31.0),
        body: "The fixture build completed with zero errors.",
        body_rect: Rect::new(24.0, y + 47.0, 329.0, 35.0),
        action: Some((Rect::new(20.0, y + 94.0, 114.0, 39.0), "Dismiss")),
        image: None,
    };
    match scenario {
        NotificationScenario::PopupNormal => (
            360.0,
            155.0,
            vec![CardSpec {
                width: 360.0,
                ..normal_card(0.0, 360.0)
            }],
        ),
        NotificationScenario::PopupLow => (
            377.0,
            87.0,
            vec![CardSpec {
                y: 0.0,
                width: 377.0,
                height: 79.0,
                critical: false,
                icon: "dialog-information",
                icon_rect: Rect::new(20.0, 12.0, 18.0, 18.0),
                app_name: Rect::new(46.0, 6.0, 51.0, 31.0),
                summary: "Background update",
                summary_rect: Rect::new(105.0, 6.0, 143.0, 31.0),
                time_rect: Rect::new(255.0, 6.0, 85.0, 31.0),
                close_rect: Rect::new(349.0, 6.0, 22.0, 31.0),
                body: "A low priority fixture notice.",
                body_rect: Rect::new(24.0, 47.0, 329.0, 18.0),
                action: None,
                image: None,
            }],
        ),
        NotificationScenario::PopupCritical => (
            360.0,
            116.0,
            vec![CardSpec {
                y: 0.0,
                width: 360.0,
                height: 108.0,
                critical: true,
                icon: "dialog-warning",
                icon_rect: Rect::new(20.0, 12.0, 18.0, 18.0),
                app_name: Rect::new(46.0, 6.0, 51.0, 31.0),
                summary: "Battery low",
                summary_rect: Rect::new(105.0, 6.0, 126.0, 31.0),
                time_rect: Rect::new(238.0, 6.0, 85.0, 31.0),
                close_rect: Rect::new(332.0, 6.0, 22.0, 31.0),
                body: "A critical fixture notice that stays until dismissed.",
                body_rect: Rect::new(24.0, 47.0, 312.0, 35.0),
                action: None,
                image: None,
            }],
        ),
        NotificationScenario::PopupImageNormal => (
            445.0,
            155.0,
            vec![CardSpec {
                y: 0.0,
                width: 445.0,
                height: 147.0,
                critical: false,
                icon: "utilities-terminal",
                icon_rect: Rect::new(113.0, 12.0, 18.0, 18.0),
                app_name: Rect::new(139.0, 6.0, 51.0, 31.0),
                summary: "Build finished",
                summary_rect: Rect::new(198.0, 6.0, 118.0, 31.0),
                time_rect: Rect::new(323.0, 6.0, 85.0, 31.0),
                close_rect: Rect::new(417.0, 6.0, 22.0, 31.0),
                body: "The fixture build completed with zero errors.",
                body_rect: Rect::new(117.0, 47.0, 304.0, 35.0),
                action: Some((Rect::new(113.0, 94.0, 114.0, 39.0), "Dismiss")),
                image: Some(Rect::new(12.0, 6.0, 81.0, 54.0)),
            }],
        ),
        NotificationScenario::PopupStackedTwo => (
            377.0,
            242.0,
            vec![
                CardSpec {
                    width: 377.0,
                    ..normal_card(0.0, 377.0)
                },
                CardSpec {
                    y: 155.0,
                    width: 377.0,
                    height: 79.0,
                    critical: false,
                    icon: "dialog-information",
                    icon_rect: Rect::new(20.0, 167.0, 18.0, 18.0),
                    app_name: Rect::new(46.0, 161.0, 51.0, 31.0),
                    summary: "Background update",
                    summary_rect: Rect::new(105.0, 161.0, 143.0, 31.0),
                    time_rect: Rect::new(255.0, 161.0, 85.0, 31.0),
                    close_rect: Rect::new(349.0, 161.0, 22.0, 31.0),
                    body: "A low priority fixture notice.",
                    body_rect: Rect::new(24.0, 202.0, 329.0, 18.0),
                    action: None,
                    image: None,
                },
            ],
        ),
        _ => (0.0, 0.0, Vec::new()),
    }
}

fn draw_centre_glyph(canvas: &Canvas, rect: Rect, glyph: &str, colour: Paint, size: f64) {
    let _ = canvas.draw_glyph_untransformed(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        glyph,
        FAMILY,
        size,
        colour,
        TextStyleWeight::Normal,
    );
}

#[allow(clippy::too_many_arguments)]
fn centre_card(
    canvas: &Canvas,
    style: &NotificationStyle,
    y: f64,
    height: f64,
    critical: bool,
    icon: &str,
    summary: &str,
    body: &str,
    action: bool,
) {
    let fill = if critical {
        paint(style, style.card_fill(true).with_alpha(0.62))
    } else {
        Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5)
    };
    let card = Rect::new(16.0, y, 468.0, height);
    let backdrop = Paint::new(10.0 / 255.0, 12.0 / 255.0, 16.0 / 255.0, 0.5);
    rounded_backdrop_masked(canvas, card, 14.0, backdrop);
    if critical {
        crate::shadow::draw_critical_shadow(canvas, card, 14.0, paint(style, style.accent));
    } else {
        crate::shadow::draw_card_shadow(canvas, card, 14.0);
    }
    rounded_masked(canvas, card, 14.0, fill);
    let ink = paint(style, style.ink);
    let muted = paint(style, style.muted);
    let app_ink = Paint::new(1.0, 1.0, 1.0, 1.0);
    let body_ink = Paint::new(ink.r, ink.g, ink.b, 1.0);
    let head_y = y + 6.0;
    let icon_y = y + 12.0;
    if let Some(icon) = crate::svg_icon::lookup(icon, 18) {
        let rect = Rect::new(36.0, icon_y, 18.0, 18.0);
        draw_icon_clipped(canvas, rect, &icon, 9.0);
    }
    canvas.paint_group(0.75, |group| {
        draw_text(
            group,
            Rect::new(62.0, head_y, 51.0, 31.0),
            "Harness",
            12.0,
            app_ink,
            TextStyleWeight::Normal,
            0.0,
        );
    });
    draw_text(
        canvas,
        Rect::new(121.0, head_y, 234.0, 31.0),
        summary,
        14.0,
        ink,
        TextStyleWeight::Bold,
        0.0,
    );
    draw_text(
        canvas,
        Rect::new(362.0, head_y, 85.0, 31.0),
        "2 mins ago",
        14.0,
        muted,
        TextStyleWeight::Normal,
        1.0,
    );
    draw_ellipse(
        canvas,
        Rect::new(456.0, head_y, 22.0, 31.0),
        paint(style, style.close_bg),
    );
    draw_text(
        canvas,
        Rect::new(456.0, head_y, 22.0, 31.0),
        "✕",
        DEFAULT_FONT_SIZE,
        muted,
        TextStyleWeight::Bold,
        0.5,
    );
    canvas.paint_group(0.92, |group| {
        draw_text_group_clipped(
            group,
            Rect::new(40.0, y + 47.0, 420.0, 16.0),
            body,
            12.0,
            body_ink,
            TextStyleWeight::Normal,
        );
    });
    if action {
        let button = Rect::new(36.0, y + 75.0, 114.0, 39.0);
        rounded(canvas, button, 12.0, paint(style, style.action_bg));
        draw_text(
            canvas,
            button,
            "Dismiss",
            DEFAULT_FONT_SIZE,
            ink,
            TextStyleWeight::Bold,
            0.5,
        );
    }
}

/// Render one captured notification scenario at scale 2.
pub fn render_scenario(
    scenario: NotificationScenario,
    style: &NotificationStyle,
    image_path: Option<&Path>,
) -> Result<Vec<u8>, UiError> {
    let (width, height) = match scenario {
        NotificationScenario::PopupLow => (377.0, 87.0),
        NotificationScenario::PopupNormal => (360.0, 155.0),
        NotificationScenario::PopupCritical => (360.0, 116.0),
        NotificationScenario::PopupImageNormal => (445.0, 155.0),
        NotificationScenario::PopupStackedTwo => (377.0, 242.0),
        NotificationScenario::CentreEmpty => (484.0, 204.0),
        NotificationScenario::CentrePopulated | NotificationScenario::CentreDndOn => (484.0, 430.0),
    };
    let target = RenderTarget::new(width, height, 2.0);
    HeadlessSurface::render_png(target, |canvas| {
        let cr = canvas.context();
        let _ = cr.save();
        match scenario {
            NotificationScenario::CentreEmpty
            | NotificationScenario::CentrePopulated
            | NotificationScenario::CentreDndOn => {
                let scene_w = 500.0;
                let scene_h = height + 16.0;
                cr.scale(width / scene_w, height / scene_h);
                let panel = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
                canvas.fill_rounded_rect_masked(
                    Rect::new(0.0, 0.0, scene_w, scene_h),
                    CornerRadii::uniform(14.0),
                    panel,
                );
                let _ = cr.save();
                cr.rectangle(8.0, 0.0, scene_w - 16.0, scene_h);
                cr.clip();
                let ink = paint(style, style.ink);
                let muted = paint(style, style.muted);
                draw_text(
                    canvas,
                    Rect::new(24.0, 20.0, 110.0, 28.0),
                    "Notifications",
                    14.0,
                    ink,
                    TextStyleWeight::Normal,
                    0.0,
                );
                let dnd_glyph = if scenario == NotificationScenario::CentreDndOn {
                    "\u{f009b}"
                } else {
                    "\u{f009c}"
                };
                let dnd_colour = if scenario == NotificationScenario::CentreDndOn {
                    paint(style, style.accent)
                } else {
                    muted
                };
                draw_centre_glyph(
                    canvas,
                    Rect::new(420.0, 20.0, 28.0, 28.0),
                    dnd_glyph,
                    dnd_colour,
                    16.0,
                );
                draw_centre_glyph(
                    canvas,
                    Rect::new(448.0, 20.0, 28.0, 28.0),
                    "\u{f039f}",
                    muted,
                    16.0,
                );
                if scenario == NotificationScenario::CentreEmpty {
                    canvas.paint_group(0.5, |group| {
                        draw_text(
                            group,
                            Rect::new(138.0, 116.0, 224.0, 31.0),
                            "No Notifications",
                            DEFAULT_FONT_SIZE,
                            muted,
                            TextStyleWeight::Normal,
                            0.5,
                        );
                    });
                } else {
                    // Group header.
                    fill_group_icon(canvas, Rect::new(28.0, 66.0, 36.0, 36.0));
                    draw_text(
                        canvas,
                        Rect::new(72.0, 66.0, 320.0, 36.0),
                        "Harness",
                        DEFAULT_FONT_SIZE,
                        ink,
                        TextStyleWeight::Normal,
                        0.0,
                    );
                    draw_text(
                        canvas,
                        Rect::new(400.0, 66.0, 14.0, 36.0),
                        "3",
                        DEFAULT_FONT_SIZE,
                        muted,
                        TextStyleWeight::Normal,
                        0.5,
                    );
                    draw_text(
                        canvas,
                        Rect::new(422.0, 66.0, 14.0, 36.0),
                        "▾",
                        DEFAULT_FONT_SIZE,
                        muted,
                        TextStyleWeight::Normal,
                        0.5,
                    );
                    draw_centre_glyph(
                        canvas,
                        Rect::new(444.0, 66.0, 28.0, 36.0),
                        "\u{f039f}",
                        muted,
                        16.0,
                    );
                    centre_card(
                        canvas,
                        style,
                        108.0,
                        128.0,
                        false,
                        "utilities-terminal",
                        "Build finished",
                        "The fixture build completed with zero errors.",
                        true,
                    );
                    centre_card(
                        canvas,
                        style,
                        244.0,
                        77.0,
                        false,
                        "dialog-information",
                        "Background update",
                        "A low priority fixture notice.",
                        false,
                    );
                    centre_card(
                        canvas,
                        style,
                        329.0,
                        89.0,
                        true,
                        "dialog-warning",
                        "Battery low",
                        "A critical fixture notice that stays until dismissed.",
                        false,
                    );
                }
            }
            _ => {
                let (_, _, cards) = popup_cards(scenario);
                for card in &cards {
                    draw_card_layer(canvas, style, card, image_path);
                }
            }
        }
        let _ = cr.restore();
    })
}

fn fill_group_icon(canvas: &Canvas, rect: Rect) {
    let icon = crate::svg_icon::lookup("Harness", 28)
        .or_else(|| crate::svg_icon::lookup("image-missing", 28));
    if let Some(icon) = icon {
        draw_icon_clipped(canvas, rect, &icon, rect.width / 2.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> NotificationStyle {
        NotificationStyle::from_config(&tinshell_config::ConfigStore::new(
            "/tmp/tinshell-notifications-parity-test.json",
            crate::config::schema(),
            crate::config::defaults(),
        ))
    }

    #[test]
    fn captured_scenarios_render_deterministic_pngs_with_manifest_sizes() {
        let style = style();
        let scenarios = [
            (NotificationScenario::PopupLow, 754, 174),
            (NotificationScenario::PopupNormal, 720, 310),
            (NotificationScenario::PopupCritical, 720, 232),
            (NotificationScenario::PopupImageNormal, 890, 310),
            (NotificationScenario::PopupStackedTwo, 754, 484),
            (NotificationScenario::CentreEmpty, 968, 408),
            (NotificationScenario::CentrePopulated, 968, 860),
            (NotificationScenario::CentreDndOn, 968, 860),
        ];
        for (scenario, width, height) in scenarios {
            let first = render_scenario(scenario, &style, None).unwrap();
            let second = render_scenario(scenario, &style, None).unwrap();
            assert_eq!(first, second, "{} render is deterministic", scenario.name());
            assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
            let surface = tinshell_ui::image::decode_still(&first).unwrap();
            assert_eq!((surface.width(), surface.height()), (width, height));
        }
    }

    #[test]
    fn scenario_names_parse_and_round_trip() {
        for name in [
            "notifications-popup-low",
            "notifications-popup-normal",
            "notifications-popup-critical",
            "notifications-popup-image-normal",
            "notifications-popup-stacked-two",
            "notifications-centre-empty",
            "notifications-centre-populated",
            "notifications-centre-dnd-on",
        ] {
            let scenario = NotificationScenario::parse(name).unwrap();
            assert_eq!(scenario.name(), name);
        }
        assert!(NotificationScenario::parse("notifications-centre-scrolled").is_none());
    }
}
