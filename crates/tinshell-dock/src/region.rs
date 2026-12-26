//! Capture region shapes for the dock layer surface.

use tinshell_window::{InputRegion, RectI};

use crate::layout::Axis;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureAxes {
    pub row: Axis,
    pub grow: Axis,
}

impl CaptureAxes {
    pub fn from_geometry(geometry: &crate::layout::DockGeometry) -> Self {
        Self {
            row: geometry.row_axis,
            grow: geometry.grow_axis,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StadiumAxis {
    Row,
    Grow,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CaptureShape {
    Disc {
        x: f64,
        y: f64,
        d: f64,
    },
    Stadium {
        axis: StadiumAxis,
        x: f64,
        y: f64,
        length: f64,
        thickness: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl CaptureRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// Compiled rect union shared by the input region and the point test.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CaptureRegion {
    rects: Vec<CaptureRect>,
}

impl CaptureRegion {
    pub fn rects(&self) -> &[CaptureRect] {
        &self.rects
    }

    pub fn rect_count(&self) -> usize {
        self.rects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn union_into(&self, region: &mut InputRegion) {
        for rect in &self.rects {
            region.add(RectI::new(rect.x, rect.y, rect.width, rect.height));
        }
    }

    pub fn input_region(&self) -> InputRegion {
        let mut region = InputRegion::new();
        self.union_into(&mut region);
        region
    }

    /// Half-open point test against the integer rects, flooring fractional
    /// coordinates the way the layer surface region does.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        let ix = x.floor() as i32;
        let iy = y.floor() as i32;
        self.rects.iter().any(|rect| rect.contains(ix, iy))
    }

    pub fn extents(&self) -> Option<CaptureRect> {
        let mut iter = self.rects.iter();
        let first = *iter.next()?;
        let mut min_x = first.x;
        let mut min_y = first.y;
        let mut max_x = first.x + first.width;
        let mut max_y = first.y + first.height;
        for rect in iter {
            min_x = min_x.min(rect.x);
            min_y = min_y.min(rect.y);
            max_x = max_x.max(rect.x + rect.width);
            max_y = max_y.max(rect.y + rect.height);
        }
        Some(CaptureRect::new(min_x, min_y, max_x - min_x, max_y - min_y))
    }
}

fn disc_rects(d: f64, x0: f64, y0: f64, out: &mut Vec<CaptureRect>) {
    let r = d / 2.0;
    let mut dy = 0;
    while (dy as f64) < d {
        let yc = dy as f64 - r + 0.5;
        let hw = (r * r - yc * yc).max(0.0).sqrt();
        let width = (hw * 2.0).round() as i32;
        if width > 0 {
            out.push(CaptureRect::new(
                (x0 + r - hw).round() as i32,
                y0.round() as i32 + dy,
                width,
                1,
            ));
        }
        dy += 1;
    }
}

fn stadium_rects(
    axis: StadiumAxis,
    x_off: f64,
    y_off: f64,
    length: f64,
    thickness: f64,
    out: &mut Vec<CaptureRect>,
) {
    let r = thickness / 2.0;
    match axis {
        StadiumAxis::Grow => {
            let mut dy = 0;
            while (dy as f64) < r {
                let yc = dy as f64 - r + 0.5;
                let hw = (r * r - yc * yc).max(0.0).sqrt();
                let width = (hw * 2.0).round() as i32;
                if width > 0 {
                    let x = x_off.round() as i32 + (r - hw).round() as i32;
                    out.push(CaptureRect::new(x, y_off.round() as i32 + dy, width, 1));
                    out.push(CaptureRect::new(
                        x,
                        (y_off + length - 1.0 - dy as f64).round() as i32,
                        width,
                        1,
                    ));
                }
                dy += 1;
            }
            let mid_start = y_off + r;
            let mid_end = y_off + length - r;
            if mid_end > mid_start {
                out.push(CaptureRect::new(
                    x_off.round() as i32,
                    mid_start.round() as i32,
                    thickness.round() as i32,
                    (mid_end - mid_start).round() as i32,
                ));
            }
        }
        StadiumAxis::Row => {
            let mut dx = 0;
            while (dx as f64) < r {
                let xc = dx as f64 - r + 0.5;
                let hw = (r * r - xc * xc).max(0.0).sqrt();
                let height = (hw * 2.0).round() as i32;
                if height > 0 {
                    let y = y_off.round() as i32 + (r - hw).round() as i32;
                    out.push(CaptureRect::new(x_off.round() as i32 + dx, y, 1, height));
                    out.push(CaptureRect::new(
                        (x_off + length - 1.0 - dx as f64).round() as i32,
                        y,
                        1,
                        height,
                    ));
                }
                dx += 1;
            }
            let mid_start = x_off + r;
            let mid_end = x_off + length - r;
            if mid_end > mid_start {
                out.push(CaptureRect::new(
                    mid_start.round() as i32,
                    y_off.round() as i32,
                    (mid_end - mid_start).round() as i32,
                    thickness.round() as i32,
                ));
            }
        }
    }
}

/// Compile shapes into the capture region used for input regions and hit tests.
pub fn compile_capture_region(shapes: &[CaptureShape], axes: CaptureAxes) -> CaptureRegion {
    let mut rects = Vec::new();
    for shape in shapes {
        match *shape {
            CaptureShape::Disc { x, y, d } => disc_rects(d, x, y, &mut rects),
            CaptureShape::Stadium {
                axis,
                x,
                y,
                length,
                thickness,
            } => {
                let resolved = match axis {
                    StadiumAxis::Row => match axes.row {
                        Axis::X => StadiumAxis::Row,
                        Axis::Y => StadiumAxis::Grow,
                    },
                    StadiumAxis::Grow => match axes.grow {
                        Axis::X => StadiumAxis::Row,
                        Axis::Y => StadiumAxis::Grow,
                    },
                };
                stadium_rects(resolved, x, y, length, thickness, &mut rects);
            }
        }
    }
    CaptureRegion { rects }
}

/// Row band shape absorbing pointer input across the bar.
pub fn band_capture_shape(
    axes: CaptureAxes,
    grow_dir: i8,
    grow_dim: f64,
    row_offset: f64,
    band_len: f64,
    thickness: f64,
) -> CaptureShape {
    let flush = if grow_dir < 0 {
        grow_dim - thickness
    } else {
        0.0
    };
    let (x, y) = match axes.grow {
        Axis::Y => (row_offset, flush),
        Axis::X => (flush, row_offset),
    };
    CaptureShape::Stadium {
        axis: StadiumAxis::Row,
        x,
        y,
        length: band_len.round(),
        thickness,
    }
}

/// Open panel stadium hugging the grow edge at the applet's row offset.
pub fn panel_capture_shape(
    axes: CaptureAxes,
    grow_dir: i8,
    grow_dim: f64,
    row_offset: f64,
    oh: f64,
    thickness: f64,
) -> CaptureShape {
    let flush = if grow_dir < 0 { grow_dim - oh } else { 0.0 };
    let (x, y) = match axes.grow {
        Axis::Y => (row_offset, flush),
        Axis::X => (flush, row_offset),
    };
    CaptureShape::Stadium {
        axis: StadiumAxis::Grow,
        x,
        y,
        length: oh.round(),
        thickness,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axes(y_vertical: bool) -> CaptureAxes {
        if y_vertical {
            CaptureAxes {
                row: Axis::X,
                grow: Axis::Y,
            }
        } else {
            CaptureAxes {
                row: Axis::Y,
                grow: Axis::X,
            }
        }
    }

    #[test]
    fn disc_region_covers_circle_and_leaves_corners_click_through() {
        let region = compile_capture_region(
            &[CaptureShape::Disc {
                x: 0.0,
                y: 106.0,
                d: 34.0,
            }],
            axes(true),
        );
        assert!(region.contains(17.5, 123.5));
        assert!(!region.contains(0.5, 106.5));
        assert!(!region.contains(33.5, 139.5));
        let extents = region.extents().unwrap();
        assert!(extents.x >= 0 && extents.x <= 1);
        assert!(extents.y >= 106 && extents.y <= 107);
        assert_eq!(extents.width, 34);
        let input = region.input_region();
        assert!(input.contains(17, 123));
        assert!(!input.contains(0, 106));
    }

    #[test]
    fn horizontal_band_stadium_absorbs_the_row_and_clips_corners() {
        let shape = band_capture_shape(axes(true), -1, 140.0, 0.0, 114.0, 34.0);
        let region = compile_capture_region(&[shape], axes(true));
        assert!(region.contains(57.0, 123.0));
        assert!(!region.contains(0.0, 106.0));
        assert!(!region.contains(57.0, 20.0));
        let extents = region.extents().unwrap();
        assert_eq!(extents.x, 0);
        assert_eq!(extents.y, 106);
        assert_eq!(extents.width, 114);
        assert_eq!(extents.height, 34);
    }

    #[test]
    fn vertical_band_and_grow_panel_orient_to_the_axes() {
        let band = band_capture_shape(axes(false), 1, 140.0, 0.0, 200.0, 34.0);
        let region = compile_capture_region(&[band], axes(false));
        assert!(region.contains(17.0, 100.0));
        assert!(!region.contains(0.5, 0.5));
        assert!(!region.contains(17.0, 201.0));

        let panel = panel_capture_shape(axes(true), -1, 140.0, 40.0, 140.0, 34.0);
        let region = compile_capture_region(&[panel], axes(true));
        assert!(region.contains(57.0, 10.0));
        assert!(region.contains(57.0, 70.0));
        assert!(!region.contains(57.0, 141.0));
        assert!(!region.contains(20.0, 70.0));
    }

    #[test]
    fn floating_floors_probe_the_same_rect_the_region_installs() {
        let region = compile_capture_region(
            &[CaptureShape::Stadium {
                axis: StadiumAxis::Row,
                x: 0.0,
                y: 0.0,
                length: 100.0,
                thickness: 20.0,
            }],
            axes(true),
        );
        let input = region.input_region();
        for (x, y) in [(0.0, 0.0), (0.9, 10.4), (99.9, 19.9), (50.5, 10.5)] {
            assert_eq!(
                region.contains(x, y),
                input.contains(x.floor() as i32, y.floor() as i32),
                "probe {x},{y}"
            );
        }
    }
}
