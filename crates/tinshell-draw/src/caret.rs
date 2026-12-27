//! Shared caret pulse timing, frame deadlines and painting.

use crate::{Canvas, Paint, Rect};

/// GTK gtk-cursor-blink-time cycle length in milliseconds.
pub const BLINK_CYCLE_MS: u64 = 1200;
/// Half-cycle delay before the initial fade-out begins.
pub const BLINK_HALF_MS: u64 = 600;
/// GTK gtk-cursor-blink-timeout stop threshold in milliseconds.
pub const BLINK_TIMEOUT_MS: u64 = 10_000;

/// Caret pulse alpha for the current time and last interaction origin.
pub fn blink_alpha(now_ms: u64, origin_ms: u64) -> f64 {
    let elapsed = now_ms.saturating_sub(origin_ms);
    if elapsed > BLINK_TIMEOUT_MS {
        return 1.0;
    }
    if elapsed < BLINK_HALF_MS {
        return 1.0;
    }
    let phase = ((elapsed - BLINK_HALF_MS) % BLINK_CYCLE_MS) as f64 / BLINK_CYCLE_MS as f64;
    if phase < 0.25 {
        1.0
    } else if phase < 0.5 {
        1.0 - 4.0 * (phase - 0.25)
    } else if phase < 0.75 {
        0.0
    } else {
        4.0 * (phase - 0.75)
    }
}

/// Next frame deadline for the caret pulse while it can still animate.
pub fn next_deadline(now_ms: u64, origin_ms: u64) -> Option<u64> {
    let end = origin_ms.saturating_add(BLINK_TIMEOUT_MS);
    if now_ms >= end {
        return None;
    }
    let fade_start = origin_ms.saturating_add(BLINK_HALF_MS + 300);
    if now_ms < origin_ms.saturating_add(BLINK_HALF_MS) {
        return Some(fade_start.min(end));
    }
    let since_half = now_ms - origin_ms - BLINK_HALF_MS;
    let cycles = since_half / BLINK_CYCLE_MS;
    let base = origin_ms + BLINK_HALF_MS + cycles * BLINK_CYCLE_MS;
    let phase = (now_ms - base) as f64 / BLINK_CYCLE_MS as f64;
    let next = if phase < 0.25 {
        base + BLINK_CYCLE_MS / 4
    } else if phase < 0.5 {
        now_ms.saturating_add(16)
    } else if phase < 0.75 {
        base + BLINK_CYCLE_MS * 3 / 4
    } else {
        now_ms.saturating_add(16)
    };
    Some(next.min(end))
}

/// Paint one caret rectangle at the shared pulse opacity.
pub fn draw(canvas: &Canvas, rect: Rect, colour: Paint, opacity: f64) {
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    if opacity >= 0.999 {
        canvas.fill_rect(rect, colour);
        return;
    }
    let cr = canvas.context();
    let _ = cr.save();
    cr.push_group();
    canvas.fill_rect(rect, colour);
    let _ = cr.pop_group_to_source();
    let _ = cr.paint_with_alpha(opacity);
    let _ = cr.restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairo::ImageSurface;

    fn pixel(surface: &ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut out = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = (y * stride + x * 4) as usize;
                out = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        out
    }

    #[test]
    fn blink_alpha_follows_gtk_cycle_fade_and_stops_after_timeout() {
        assert_eq!(blink_alpha(0, 0), 1.0);
        assert_eq!(blink_alpha(899, 0), 1.0);
        assert!((blink_alpha(1050, 0) - 0.5).abs() < 1e-6);
        assert_eq!(blink_alpha(1200, 0), 0.0);
        assert_eq!(blink_alpha(1500, 0), 0.0);
        assert!((blink_alpha(1650, 0) - 0.5).abs() < 1e-6);
        assert_eq!(blink_alpha(1800, 0), 1.0);
        assert_eq!(blink_alpha(10_001, 0), 1.0);
    }

    #[test]
    fn next_deadline_steps_fades_and_times_out() {
        assert_eq!(next_deadline(0, 0), Some(900));
        assert_eq!(next_deadline(900, 0), Some(916));
        assert_eq!(next_deadline(1200, 0), Some(1500));
        assert_eq!(next_deadline(10_000, 0), None);
    }

    #[test]
    fn draw_scales_caret_alpha_and_skips_zero_opacity() {
        let (surface, cr) = Canvas::new_surface(2, 2).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw(
            &canvas,
            Rect::new(0.0, 0.0, 2.0, 2.0),
            Paint::new(1.0, 1.0, 1.0, 1.0),
            0.5,
        );
        surface.flush();
        let (_, _, _, alpha) = pixel(&surface, 0, 0);
        assert!((alpha as i32 - 128).abs() <= 1, "alpha {alpha}");

        let (surface, cr) = Canvas::new_surface(2, 2).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw(
            &canvas,
            Rect::new(0.0, 0.0, 2.0, 2.0),
            Paint::new(1.0, 1.0, 1.0, 1.0),
            0.0,
        );
        surface.flush();
        assert_eq!(pixel(&surface, 0, 0).3, 0);
    }
}
