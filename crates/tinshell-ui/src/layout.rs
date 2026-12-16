//! Minimal row and column layout cursors.

use tinshell_draw::Rect;

/// Vertical layout cursor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    x: f64,
    y: f64,
    width: f64,
    gap: f64,
}

impl Column {
    pub const fn new(x: f64, y: f64, width: f64, gap: f64) -> Self {
        Self { x, y, width, gap }
    }

    /// Reserve the next vertical slot and advance the cursor.
    pub fn next(&mut self, height: f64) -> Rect {
        let rect = Rect::new(self.x, self.y, self.width, height);
        self.y += height + self.gap;
        rect
    }

    /// Rectangle filling the remaining height below the cursor.
    pub fn remaining(&self, bottom: f64) -> Rect {
        Rect::new(self.x, self.y, self.width, (bottom - self.y).max(0.0))
    }

    pub fn y(&self) -> f64 {
        self.y
    }
}

/// Horizontal layout cursor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    x: f64,
    y: f64,
    height: f64,
    gap: f64,
}

impl Row {
    pub const fn new(x: f64, y: f64, height: f64, gap: f64) -> Self {
        Self { x, y, height, gap }
    }

    /// Reserve the next horizontal slot and advance the cursor.
    pub fn next(&mut self, width: f64) -> Rect {
        let rect = Rect::new(self.x, self.y, width, self.height);
        self.x += width + self.gap;
        rect
    }

    /// Rectangle filling the remaining width to `right`.
    pub fn remaining(&self, right: f64) -> Rect {
        Rect::new(self.x, self.y, (right - self.x).max(0.0), self.height)
    }

    pub fn x(&self) -> f64 {
        self.x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_and_row_accumulate_gaps() {
        let mut column = Column::new(10.0, 20.0, 100.0, 4.0);
        assert_eq!(column.next(30.0), Rect::new(10.0, 20.0, 100.0, 30.0));
        assert_eq!(column.next(20.0), Rect::new(10.0, 54.0, 100.0, 20.0));
        assert_eq!(column.y(), 78.0);
        assert_eq!(column.remaining(100.0), Rect::new(10.0, 78.0, 100.0, 22.0));

        let mut row = Row::new(0.0, 0.0, 40.0, 6.0);
        assert_eq!(row.next(34.0), Rect::new(0.0, 0.0, 34.0, 40.0));
        assert_eq!(row.next(34.0), Rect::new(40.0, 0.0, 34.0, 40.0));
        assert_eq!(row.remaining(100.0), Rect::new(80.0, 0.0, 20.0, 40.0));
    }
}
