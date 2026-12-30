//! Live icon painting for step applets and the overflow clock.
use super::*;

/// Icon, placement and fill state for one step applet disc.
pub struct StepIconSpec<'a> {
    pub key: &'a str,
    pub icon: &'a crate::live::StepIcon,
    pub centre: Point,
    pub size: f64,
    pub ring_fill: f64,
    pub glyph_fill: f64,
    pub skip_disc: bool,
}

/// Paint the disc and applet content for one icon-sized square.
pub fn draw_step_icon(canvas: &Canvas, config: &DockConfig, spec: &StepIconSpec<'_>) {
    let StepIconSpec {
        key,
        icon,
        centre,
        size,
        ring_fill,
        glyph_fill,
        skip_disc,
    } = *spec;
    let (cx, cy) = (centre.x, centre.y);
    let rf = ring_fill.clamp(0.0, 1.0);
    let gf = glyph_fill.clamp(0.0, 1.0);
    let thickness = config.appearance.ring_thickness;
    let radius = (size - thickness) / 2.0;
    if !skip_disc {
        disc(canvas, config, cx, cy, size);
    }
    let p = StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        size,
        radius,
        thickness,
        rf,
        gf,
    };
    match icon {
        crate::live::StepIcon::Performance {
            cpu,
            ram,
            gpu_usage,
            vram_usage,
            gpu_spinner,
            temp,
            gpu_colour: _,
        } => draw_performance_icon(
            &p,
            &PerformanceIconSpec {
                cpu,
                ram,
                gpu_usage,
                vram_usage,
                gpu_spinner,
                temp,
            },
        ),
        crate::live::StepIcon::Media {
            progress,
            player,
            playing,
        } => draw_media_icon(&p, progress, player, playing),
        crate::live::StepIcon::Wifi {
            glyph,
            down_ring,
            up_ring,
        } => draw_wifi_icon(&p, glyph, down_ring, up_ring),
        crate::live::StepIcon::Bluetooth {
            glyph,
            down_ring,
            up_ring,
        } => draw_bluetooth_icon(&p, glyph, down_ring, up_ring),
        crate::live::StepIcon::Screengrab {
            recording,
            blink_ms,
            elapsed,
        } => draw_screengrab_icon(&p, recording, blink_ms, elapsed),
        crate::live::StepIcon::Keyboard => draw_keyboard_icon(&p),
        crate::live::StepIcon::LockSession {
            inhibit,
            dnd_enabled,
        } => draw_lock_session_icon(&p, inhibit, dnd_enabled),
        crate::live::StepIcon::Power { uptime } => draw_power_icon(&p, uptime),
        crate::live::StepIcon::Overflow {
            clock_fade,
            caret_angle,
            clock,
            recording_pulse,
            move_glyph_fade,
        } => {
            draw_overflow_icon(
                canvas,
                config,
                &OverflowIconSpec {
                    centre: Point::new(cx, cy),
                    size,
                    ring_fill: rf,
                    clock_fade: *clock_fade,
                    caret_angle: *caret_angle,
                    clock,
                    recording_pulse: *recording_pulse,
                    move_glyph_fade: *move_glyph_fade,
                },
            );
        }
        crate::live::StepIcon::None => {
            let _ = key;
        }
    }
}

struct StepIconPaint<'a, 'c> {
    canvas: &'a Canvas<'c>,
    config: &'a DockConfig,
    cx: f64,
    cy: f64,
    size: f64,
    radius: f64,
    thickness: f64,
    rf: f64,
    gf: f64,
}

struct PerformanceIconSpec<'a> {
    cpu: &'a f64,
    ram: &'a f64,
    gpu_usage: &'a Option<f64>,
    vram_usage: &'a Option<f64>,
    gpu_spinner: &'a Option<tinshell_applets::ring_spinner::ChaseSpinnerFrame>,
    temp: &'a Option<f64>,
}

fn draw_performance_icon(p: &StepIconPaint, spec: &PerformanceIconSpec<'_>) {
    let &PerformanceIconSpec {
        cpu,
        ram,
        gpu_usage,
        vram_usage,
        gpu_spinner,
        temp,
    } = spec;
    let &StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        radius,
        thickness,
        rf,
        gf,
        ..
    } = p;
    if rf > 0.001 {
        let centre = Point::new(cx, cy);
        let base_angle = -std::f64::consts::FRAC_PI_2;
        let cpu_colour = config.cpu_ring_colour(*cpu);
        let ram_colour = config.appearance.ring_colours.ram;
        let cpu = OverlapRing {
            value: *cpu,
            colour: paint_of(cpu_colour),
            radius_offset: 0.0,
            thickness: None,
        };
        let ram = OverlapRing {
            value: *ram,
            colour: paint_of(ram_colour),
            radius_offset: 0.0,
            thickness: None,
        };
        let outer =
            tinshell_applets::applets::performance::performance_outer_layer(thickness, cpu, ram);
        canvas.draw_ring_layers(centre, radius, thickness, &[outer], rf, base_angle);
        if let Some(frame) = gpu_spinner {
            let yellow = config
                .appearance
                .performance_temp_colours
                .get("yellow")
                .copied()
                .map(paint_of)
                .unwrap_or(Paint::new(0.9, 0.85, 0.2, 0.9));
            let inner = tinshell_applets::applets::performance::performance_spinner_layer(
                thickness, *frame, yellow,
            );
            canvas.draw_ring_layers(centre, radius, thickness, &[inner], rf, frame.base_angle);
        } else {
            let mut inner = Vec::new();
            if let Some(value) = gpu_usage {
                inner.push(OverlapRing {
                    value: *value,
                    colour: paint_of(config.appearance.ring_colours.gpu),
                    radius_offset: 0.0,
                    thickness: None,
                });
            }
            if let Some(value) = vram_usage {
                inner.push(OverlapRing {
                    value: *value,
                    colour: paint_of(config.appearance.ring_colours.vram),
                    radius_offset: 0.0,
                    thickness: None,
                });
            }
            if !inner.is_empty() {
                let layer = tinshell_applets::applets::performance::performance_inner_layer(
                    thickness, inner,
                );
                canvas.draw_ring_layers(centre, radius, thickness, &[layer], rf, base_angle);
            }
        }
    }
    draw_performance_temp(canvas, config, *temp, cx, cy, gf);
}

fn draw_media_icon(p: &StepIconPaint, progress: &f64, player: &str, playing: &bool) {
    let &StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        radius,
        thickness,
        rf,
        gf,
        ..
    } = p;
    if rf > 0.001 && *progress > 0.001 {
        let mc = config
            .appearance
            .ring_colours
            .media_by_player
            .get(player)
            .copied()
            .unwrap_or(config.appearance.ring_colours.media);
        draw_rings_at(
            canvas,
            cx,
            cy,
            radius,
            thickness,
            &[(0.0, progress * 100.0, paint_of(mc))],
            rf,
        );
    }
    let glyph = if *playing {
        &config.appearance.icons.media_paused
    } else {
        &config.appearance.icons.media_playing
    };
    draw_glyph_centered(
        config,
        canvas,
        &CenteredGlyph {
            text: glyph,
            centre: Point::new(cx, cy),
            font_size: config.fonts.icon_size,
            colour: [0.9, 0.9, 0.9, gf],
            shadow_alpha: config.appearance.text_shadow.alpha * gf,
            bold: false,
        },
    );
}

fn draw_rate_rings(
    p: &StepIconPaint,
    down_ring: f64,
    up_ring: f64,
    down: ConfigColour,
    up: ConfigColour,
) {
    let &StepIconPaint {
        canvas,
        cx,
        cy,
        radius,
        thickness,
        rf,
        ..
    } = p;
    let rings = [
        OverlapRing {
            value: down_ring,
            colour: paint_of(down),
            radius_offset: 0.0,
            thickness: None,
        },
        OverlapRing {
            value: up_ring,
            colour: paint_of(up),
            radius_offset: 0.0,
            thickness: None,
        },
    ];
    canvas.draw_overlap_rings(
        Point::new(cx, cy),
        radius,
        thickness,
        &rings,
        rf,
        -std::f64::consts::FRAC_PI_2,
    );
}

fn draw_wifi_icon(p: &StepIconPaint, glyph: &str, down_ring: &f64, up_ring: &f64) {
    let &StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        rf,
        gf,
        ..
    } = p;
    if rf > 0.001 && (*down_ring > 0.0 || *up_ring > 0.0) {
        let down = config
            .appearance
            .ring_colours
            .wifi_rate
            .get("down")
            .copied()
            .unwrap_or(ConfigColour {
                rgb: [0.38, 0.82, 0.42],
                alpha: 1.0,
            });
        let up = config
            .appearance
            .ring_colours
            .wifi_rate
            .get("up")
            .copied()
            .unwrap_or(ConfigColour {
                rgb: [0.98, 0.67, 0.35],
                alpha: 1.0,
            });
        draw_rate_rings(p, *down_ring, *up_ring, down, up);
    }
    let gc = config.appearance.glyph_colour;
    draw_glyph_centered(
        config,
        canvas,
        &CenteredGlyph {
            text: &wifi_glyph(config, glyph),
            centre: Point::new(cx, cy),
            font_size: config.fonts.icon_size,
            colour: [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
            shadow_alpha: config.appearance.text_shadow.alpha * gf,
            bold: false,
        },
    );
}

fn draw_bluetooth_icon(p: &StepIconPaint, glyph: &str, down_ring: &f64, up_ring: &f64) {
    let &StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        rf,
        gf,
        ..
    } = p;
    let connected = glyph == "bluetoothConnected";
    if rf > 0.001 && connected && (*down_ring > 0.0 || *up_ring > 0.0) {
        let down = config
            .appearance
            .ring_colours
            .bluetooth_rate
            .get("down")
            .copied()
            .unwrap_or(ConfigColour {
                rgb: [0.54, 0.71, 0.97],
                alpha: 1.0,
            });
        let up = config
            .appearance
            .ring_colours
            .bluetooth_rate
            .get("up")
            .copied()
            .unwrap_or(ConfigColour {
                rgb: [0.72, 0.55, 0.95],
                alpha: 1.0,
            });
        draw_rate_rings(p, *down_ring, *up_ring, down, up);
    }
    let gc = if connected {
        config
            .appearance
            .ring_colours
            .volume_by_type
            .get(APPLET_BLUETOOTH)
            .copied()
            .unwrap_or(ConfigColour {
                rgb: [0.54, 0.71, 0.97],
                alpha: 1.0,
            })
    } else {
        config.appearance.glyph_colour
    };
    draw_glyph_centered(
        config,
        canvas,
        &CenteredGlyph {
            text: &bluetooth_glyph(config, glyph),
            centre: Point::new(cx, cy),
            font_size: config.fonts.icon_size,
            colour: [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
            shadow_alpha: config.appearance.text_shadow.alpha * gf,
            bold: false,
        },
    );
}

fn draw_screengrab_icon(p: &StepIconPaint, recording: &bool, blink_ms: &f64, elapsed: &str) {
    let &StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        gf,
        size,
        ..
    } = p;
    if *recording {
        let rc = config.appearance.recording_colour;
        let attention = 0.5
            + 0.5
                * (std::f64::consts::TAU * blink_ms / config.timing.recording_blink.max(1.0)).sin();
        let gc = config.appearance.glyph_colour;
        let pulse = gc.alpha * gf * (0.3 + 0.7 * attention);
        draw_glyph_centered(
            config,
            canvas,
            &CenteredGlyph {
                text: &config.appearance.icons.screengrab_recording,
                centre: Point::new(cx, cy),
                font_size: config.fonts.icon_size,
                colour: [rc.rgb[0], rc.rgb[1], rc.rgb[2], pulse],
                shadow_alpha: config.appearance.text_shadow.alpha * gf,
                bold: false,
            },
        );
        let pt = config.appearance.pct_text_colour;
        let cr = canvas.context();
        cr.select_font_face(&config.fonts.family, FontSlant::Normal, FontWeight::Normal);
        cr.set_font_size(config.fonts.label_size);
        if let Ok(ext) = cr.text_extents(elapsed) {
            cr.set_source_rgba(pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * gf);
            cr.move_to(
                cx - ext.width() / 2.0 - ext.x_bearing(),
                cy + size / 2.0 - 5.0 - ext.height() / 2.0 - ext.y_bearing(),
            );
            let _ = cr.show_text(elapsed);
        }
    } else {
        let gc = config.appearance.glyph_colour;
        draw_glyph_centered(
            config,
            canvas,
            &CenteredGlyph {
                text: &config.appearance.icons.screengrab_idle,
                centre: Point::new(cx, cy),
                font_size: config.fonts.icon_size,
                colour: [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
                shadow_alpha: config.appearance.text_shadow.alpha * gf,
                bold: false,
            },
        );
    }
}

fn draw_keyboard_icon(p: &StepIconPaint) {
    let &StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        gf,
        ..
    } = p;
    let gc = config.appearance.glyph_colour;
    draw_glyph_centered(
        config,
        canvas,
        &CenteredGlyph {
            text: &config.appearance.icons.keyboard_show,
            centre: Point::new(cx, cy),
            font_size: config.fonts.icon_size,
            colour: [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
            shadow_alpha: config.appearance.text_shadow.alpha * gf,
            bold: false,
        },
    );
}

fn draw_lock_session_icon(p: &StepIconPaint, inhibit: &bool, dnd_enabled: &bool) {
    let &StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        gf,
        ..
    } = p;
    let glyph = config
        .appearance
        .icons
        .lock_session_disc_glyph(*inhibit, *dnd_enabled);
    let colour = config.lock_session_disc_colour(*inhibit, *dnd_enabled);
    draw_glyph_centered(
        config,
        canvas,
        &CenteredGlyph {
            text: glyph,
            centre: Point::new(cx, cy),
            font_size: config.fonts.icon_size,
            colour: [
                colour.rgb[0],
                colour.rgb[1],
                colour.rgb[2],
                colour.alpha * gf,
            ],
            shadow_alpha: config.appearance.text_shadow.alpha * gf,
            bold: false,
        },
    );
}

fn draw_power_icon(p: &StepIconPaint, uptime: &Option<String>) {
    let &StepIconPaint {
        canvas,
        config,
        cx,
        cy,
        gf,
        ..
    } = p;
    let sh = config.appearance.text_shadow;
    if let Some(text) = uptime {
        let ut = config.appearance.uptime_text_colour;
        draw_glyph_centered(
            config,
            canvas,
            &CenteredGlyph {
                text,
                centre: Point::new(cx, cy),
                font_size: config.fonts.label_size,
                colour: [ut.rgb[0], ut.rgb[1], ut.rgb[2], ut.alpha * gf],
                shadow_alpha: sh.alpha * gf,
                bold: false,
            },
        );
    } else {
        let gc = config.appearance.glyph_colour;
        draw_glyph_centered(
            config,
            canvas,
            &CenteredGlyph {
                text: &config.appearance.icons.shutdown,
                centre: Point::new(cx, cy),
                font_size: config.fonts.icon_size,
                colour: [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
                shadow_alpha: sh.alpha * gf,
                bold: false,
            },
        );
    }
}

fn draw_performance_temp(
    canvas: &Canvas,
    config: &DockConfig,
    temp: Option<f64>,
    cx: f64,
    cy: f64,
    alpha: f64,
) {
    if alpha < 0.001 {
        return;
    }
    let cr = canvas.context();
    let sh = config.appearance.text_shadow;
    let colour = tinshell_applets::applets::performance::temperature_text_colour(temp);
    let a = colour.a * alpha;
    let num = match temp {
        Some(value) => format!("{}", value.round()),
        None => "0".to_string(),
    };
    let deg = "°";
    cr.select_font_face(&config.fonts.family, FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(config.fonts.label_size);
    let Ok(num_ext) = cr.text_extents(&num) else {
        return;
    };
    let num_x = cx - num_ext.width() / 2.0 - num_ext.x_bearing() - 1.0;
    let num_y = cy - num_ext.height() / 2.0 - num_ext.y_bearing();
    cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], a * sh.alpha);
    cr.move_to(num_x + sh.offset, num_y + sh.offset);
    let _ = cr.show_text(&num);
    cr.set_source_rgba(colour.r, colour.g, colour.b, a);
    cr.move_to(num_x, num_y);
    let _ = cr.show_text(&num);
    cr.set_font_size(config.fonts.degree_size);
    cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], a * sh.alpha);
    cr.move_to(num_x + num_ext.width() + 1.0, num_y - 1.0);
    let _ = cr.show_text(deg);
    cr.set_source_rgba(colour.r, colour.g, colour.b, a);
    cr.move_to(num_x + num_ext.width(), num_y - 2.0);
    let _ = cr.show_text(deg);
}

/// Clock and caret state for the overflow icon.
pub struct OverflowIconSpec<'a> {
    pub centre: Point,
    pub size: f64,
    pub ring_fill: f64,
    pub clock_fade: f64,
    pub caret_angle: f64,
    pub clock: &'a ClockState,
    pub recording_pulse: Option<f64>,
    pub move_glyph_fade: f64,
}

pub fn draw_overflow_icon(canvas: &Canvas, config: &DockConfig, spec: &OverflowIconSpec<'_>) {
    let OverflowIconSpec {
        centre,
        size,
        ring_fill,
        clock_fade,
        caret_angle,
        clock,
        recording_pulse,
        move_glyph_fade,
    } = *spec;
    let (cx, cy) = (centre.x, centre.y);
    let rf = ring_fill.clamp(0.0, 1.0);
    let move_fade = move_glyph_fade.clamp(0.0, 1.0);
    let normal_fade = 1.0 - move_fade;
    let clock_on =
        config.appearance.clock.enabled && clock_fade > 0.001 && rf > 0.001 && normal_fade > 0.001;
    let caret_fade = if clock_on { 1.0 - clock_fade } else { 1.0 };
    crate::clock::draw_caret_glyph_pulse(
        config,
        canvas,
        cx,
        cy,
        caret_angle,
        rf * caret_fade * normal_fade,
        recording_pulse,
    );
    if clock_on {
        let mut state = clock.clone();
        state.fade = clock_fade * rf * normal_fade;
        state.recording_pulse = recording_pulse;
        draw_clock_face(config, canvas, cx, cy, size / 2.0, &state);
    }
    let move_alpha = rf * move_fade;
    if move_alpha > 0.001 {
        let gc = crate::render::step_colour_list(config, crate::config::APPLET_OVERFLOW)
            .get(3)
            .copied()
            .unwrap_or(config.appearance.glyph_colour);
        draw_glyph_centered(
            config,
            canvas,
            &CenteredGlyph {
                text: &config.appearance.icons.overflow_move,
                centre: Point::new(cx, cy),
                font_size: config.fonts.icon_size,
                colour: [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * move_alpha],
                shadow_alpha: config.appearance.text_shadow.alpha * move_alpha,
                bold: false,
            },
        );
    }
}
