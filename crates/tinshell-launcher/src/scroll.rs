//! Scroll arithmetic shared by the result list and emoji grid.

/// Input unit for one scroll event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollUnit {
    Wheel,
    Surface,
}

impl ScrollUnit {
    pub fn parse(text: &str) -> Self {
        if text == "wheel" {
            Self::Wheel
        } else {
            Self::Surface
        }
    }
}

/// One scroll event's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDecision {
    Ignore,
    Step(i32),
    Continuous,
}

pub const ROW_PITCH_FALLBACK_PX: f64 = 44.0;

pub fn wheel_steps(dy: f64, unit: ScrollUnit) -> i32 {
    if unit == ScrollUnit::Wheel {
        tinshell_ui::scroll::wheel_rows(dy, ROW_PITCH_FALLBACK_PX)
    } else {
        0
    }
}

pub fn viewport_rows(list_height: usize, rows: usize) -> usize {
    list_height.max(1).min(rows.max(1))
}

pub fn clamp_offset(offset: f64, rows: usize, viewport: usize) -> f64 {
    offset
        .max(0.0)
        .min((rows as f64 - viewport as f64).max(0.0))
}

pub fn step_selection(selected: usize, steps: i32, rows: usize) -> usize {
    if rows == 0 {
        return 0;
    }
    let rows_i = rows as i64;
    (((selected as i64 + steps as i64) % rows_i + rows_i) % rows_i) as usize
}

pub fn offset_for_selection(selected: usize, offset: f64, viewport: usize, rows: usize) -> f64 {
    let selected = selected as f64;
    if selected < offset {
        return clamp_offset(selected, rows, viewport);
    }
    if selected > offset + viewport as f64 - 1.0 {
        return clamp_offset(selected - viewport as f64 + 1.0, rows, viewport);
    }
    clamp_offset(offset, rows, viewport)
}

pub fn selection_in_view(selected: usize, offset: f64, viewport: usize, rows: usize) -> usize {
    let last = ((offset.floor() as isize + viewport as isize - 1).max(0) as usize)
        .min(rows.saturating_sub(1));
    selected.max(offset.floor().max(0.0) as usize).min(last)
}

pub fn offset_pixels(offset: f64, row_pitch: f64) -> f64 {
    offset * row_pitch
}

pub fn row_offset(pixels: f64, row_pitch: f64) -> f64 {
    if !pixels.is_finite() || row_pitch <= 0.0 {
        0.0
    } else {
        pixels / row_pitch
    }
}

pub fn scroll_decision(unit: ScrollUnit, dy: f64, grid_active: bool) -> ScrollDecision {
    if grid_active {
        return ScrollDecision::Ignore;
    }
    let steps = wheel_steps(dy, unit);
    if steps != 0 {
        return ScrollDecision::Step(steps);
    }
    if unit == ScrollUnit::Surface {
        ScrollDecision::Continuous
    } else {
        ScrollDecision::Ignore
    }
}

pub fn viewport_pixels(list_height: usize, row_pitch: f64) -> f64 {
    list_height.max(1) as f64 * row_pitch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_steps_scale_from_raw_pixels_and_surface_is_not_a_step() {
        assert_eq!(wheel_steps(1.9, ScrollUnit::Wheel), 1);
        assert_eq!(wheel_steps(-1.9, ScrollUnit::Wheel), -1);
        assert_eq!(wheel_steps(15.0, ScrollUnit::Wheel), 1);
        assert_eq!(wheel_steps(-15.0, ScrollUnit::Wheel), -1);
        assert_eq!(wheel_steps(90.0, ScrollUnit::Wheel), 2);
        assert_eq!(wheel_steps(20.0, ScrollUnit::Surface), 0);
        assert_eq!(
            scroll_decision(ScrollUnit::Surface, 20.0, false),
            ScrollDecision::Continuous
        );
        assert_eq!(
            scroll_decision(ScrollUnit::Wheel, 1.0, true),
            ScrollDecision::Ignore
        );
    }

    #[test]
    fn selection_follow_and_step_wrap() {
        assert_eq!(step_selection(0, -1, 5), 4);
        assert_eq!(step_selection(4, 1, 5), 0);
        assert_eq!(offset_for_selection(2, 0.0, 3, 10), 0.0);
        assert_eq!(offset_for_selection(3, 0.0, 3, 10), 1.0);
        assert_eq!(offset_for_selection(0, 2.0, 3, 10), 0.0);
        assert_eq!(selection_in_view(0, 2.0, 3, 10), 2);
        assert_eq!(selection_in_view(9, 2.0, 3, 10), 4);
        assert_eq!(clamp_offset(100.0, 10, 3), 7.0);
        assert_eq!(viewport_rows(5, 2), 2);
        assert_eq!(viewport_pixels(5, 44.0), 220.0);
        assert_eq!(row_offset(88.0, 44.0), 2.0);
    }
}
