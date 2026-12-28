//! Keyboard layout geometry in logical pixels.

use std::collections::BTreeMap;

use tinshell_draw::{Canvas, Paint, Point, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::{HitMap, HitRegion, WidgetId};

use crate::layout::{KeyAction, KeyDef, LayoutDef, LayoutLayer, RowDef, active_rows, get_layout};

pub const ROW_SPACING: f64 = 10.0;
pub const DEFAULT_GAP_UNITS: f64 = 8.0;
pub const THUMBS_BASE_MARGIN: f64 = 1.0;
pub const THUMBS_STAGGER: [f64; 5] = [0.0, 0.0, 0.5, 0.0, 0.0];
pub const ROOT_PADDING_VERTICAL: f64 = 8.0;
pub const BASE_KEY_SIZE: f64 = 52.0;
pub const MIN_KEY_UNIT: f64 = 24.0;
pub const MONITOR_PADDING: f64 = 24.0;
pub const KEY_RADIUS: f64 = 10.0;
pub const KEY_FONT_SIZE: f64 = 20.0;

/// Interaction target behind one hit region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyTarget {
    Key(usize),
    GapSpace,
}

/// One rendered key with its frame rectangle.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyPlacement {
    pub id: WidgetId,
    pub row: usize,
    pub row_key_index: usize,
    pub rect: Rect,
    pub key: KeyDef,
}

/// The centre gutter of a split thumbs row. Tapping it sends space.
#[derive(Debug, Clone, PartialEq)]
pub struct SpacerPlacement {
    pub id: WidgetId,
    pub row: usize,
    pub rect: Rect,
}

/// One row's vertical placement.
#[derive(Debug, Clone, PartialEq)]
pub struct RowFrame {
    pub y: f64,
    pub height: f64,
    pub split: bool,
    pub key_ids: Vec<WidgetId>,
    pub spacer: Option<WidgetId>,
}

/// Complete frame geometry and hit map for one keyboard frame.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardFrame {
    pub width: f64,
    pub height: f64,
    pub unit_px: f64,
    pub key_height: f64,
    pub panel: Rect,
    pub rows: Vec<RowFrame>,
    pub keys: Vec<KeyPlacement>,
    pub spacers: Vec<SpacerPlacement>,
    pub hits: HitMap,
    pub targets: BTreeMap<WidgetId, KeyTarget>,
}

impl KeyboardFrame {
    /// Interaction target at a logical point.
    pub fn target_at(&self, point: Point) -> Option<(WidgetId, KeyTarget)> {
        let id = self.hits.hit(point)?;
        let target = *self.targets.get(&id)?;
        Some((id, target))
    }

    /// Key placement at a logical point.
    pub fn key_at(&self, point: Point) -> Option<&KeyPlacement> {
        let id = self.hits.hit(point)?;
        self.keys.iter().find(|placement| placement.id == id)
    }

    /// First key carrying `label`.
    pub fn find_label(&self, label: &str) -> Option<&KeyPlacement> {
        self.keys
            .iter()
            .find(|placement| placement.key.display_label() == label)
    }

    /// First key carrying `keysym`.
    pub fn find_keysym(&self, keysym: &str) -> Option<&KeyPlacement> {
        self.keys
            .iter()
            .find(|placement| placement.key.keysym.as_deref() == Some(keysym))
    }
}

/// JavaScript `Math.round` for finite values (half toward positive infinity).
pub fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// Effective logical monitor width after scale and rotation.
pub fn effective_monitor_width(width: f64, height: f64, transform: i64, scale: f64) -> Option<f64> {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let raw = if transform % 2 == 1 { height } else { width };
    let effective = js_round(raw / scale);
    (effective > 0.0).then_some(effective)
}

/// Horizontal grid unit in logical pixels.
pub fn unit_px(layout_name: &str, rows: &[RowDef], key_scale: f64, monitor_width: f64) -> f64 {
    let base = js_round(BASE_KEY_SIZE * key_scale);
    let mut max_units = 1.0;
    let mut widest_key_count = 0usize;
    for row in rows {
        let keys = row.keys.iter().map(KeyDef::width_units).sum::<f64>();
        let marker_w = row
            .keys
            .iter()
            .filter(|key| key.action == Some(KeyAction::Gap))
            .map(|key| key.width.unwrap_or(0.0))
            .sum::<f64>();
        let units = keys - marker_w + row.gap.unwrap_or(0.0);
        if units > max_units {
            max_units = units;
            widest_key_count = row.keys.len();
        }
    }
    if layout_name == "thumbs" && rows.len() > 1 {
        let stagger = THUMBS_STAGGER
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        max_units += 2.0 * (THUMBS_BASE_MARGIN + stagger);
    }
    if monitor_width > 0.0 && max_units > 1.0 {
        let gap_total = (widest_key_count.saturating_sub(1) as f64) * ROW_SPACING;
        let fit = ((monitor_width - MONITOR_PADDING - gap_total) / max_units).floor();
        if fit > 0.0 {
            return (fit * key_scale).floor().max(MIN_KEY_UNIT);
        }
    }
    base
}

/// Key height derived from the horizontal unit.
pub fn key_height_px(unit_px: f64) -> f64 {
    let height = js_round(unit_px * 0.5);
    height.clamp(38.0, 88.0)
}

struct SplitRow<'a> {
    left: &'a [KeyDef],
    right: &'a [KeyDef],
    marker: Option<usize>,
}

fn split_row(row: &RowDef, is_thumbs: bool) -> SplitRow<'_> {
    let marker = row
        .keys
        .iter()
        .position(|key| key.action == Some(KeyAction::Gap));
    if let Some(marker) = marker {
        return SplitRow {
            left: &row.keys[..marker],
            right: &row.keys[marker + 1..],
            marker: Some(marker),
        };
    }
    if is_thumbs && row.gap.unwrap_or(0.0) > 0.0 {
        let total: f64 = row.keys.iter().map(KeyDef::width_units).sum();
        let mut acc = 0.0;
        for (index, key) in row.keys.iter().enumerate() {
            acc += key.width_units();
            if acc >= total / 2.0 {
                return SplitRow {
                    left: &row.keys[..=index],
                    right: &row.keys[index + 1..],
                    marker: None,
                };
            }
        }
        return SplitRow {
            left: &row.keys,
            right: &[],
            marker: None,
        };
    }
    SplitRow {
        left: &row.keys,
        right: &[],
        marker,
    }
}

fn row_inset(row_idx: usize, unit: f64) -> f64 {
    let inset = THUMBS_BASE_MARGIN + THUMBS_STAGGER.get(row_idx).copied().unwrap_or(0.0);
    (inset * unit).trunc()
}

/// GTK label margins for left and right aligned key labels.
pub const LABEL_MARGIN: f64 = 18.0;

fn label_measure(label: &str, align: crate::layout::KeyAlign) -> f64 {
    if label.is_empty() {
        return 0.0;
    }
    let (surface, cr) = match Canvas::new_surface(1, 1) {
        Ok(pair) => pair,
        Err(_) => return 0.0,
    };
    let canvas = Canvas::new(&cr);
    let mut style = TextStyle::new(KEY_FONT_SIZE, Paint::from_rgb8(255, 255, 255, 1.0));
    style.weight = TextStyleWeight::SemiBold;
    let layout = canvas.pango_layout_logical(label, &style);
    let width = canvas.layout_metrics(&layout).logical_width;
    let _ = surface;
    let margin = match align {
        crate::layout::KeyAlign::Left | crate::layout::KeyAlign::Right => LABEL_MARGIN,
        crate::layout::KeyAlign::Center => 0.0,
    };
    (width + margin).ceil()
}

fn key_min_width(key: &KeyDef, unit: f64) -> f64 {
    let requested = js_round(key.width_units() * unit);
    let label = key.display_label();
    requested.max(label_measure(label, key.align))
}

fn expanded_widths(mins: &[f64], extra_width: f64) -> Vec<f64> {
    let count = mins.len();
    if count == 0 || extra_width <= 0.0 {
        return mins.to_vec();
    }
    let share = (extra_width / count as f64).floor();
    let mut remainder = (extra_width - share * count as f64).round() as i64;
    mins.iter()
        .map(|width| {
            let bonus = if remainder > 0 {
                remainder -= 1;
                1.0
            } else {
                0.0
            };
            *width + share + bonus
        })
        .collect()
}

/// Build frame geometry for one keyboard layer at a logical width.
pub fn build_frame(
    layout_name: &str,
    layer: LayoutLayer,
    width: f64,
    monitor_width: f64,
    key_scale: f64,
) -> Option<KeyboardFrame> {
    let layout = get_layout(layout_name)?;
    Some(build_layout_frame(
        layout,
        layout_name,
        layer,
        width,
        monitor_width,
        key_scale,
    ))
}

struct FrameBuilder {
    next_id: u64,
    keys: Vec<KeyPlacement>,
    spacers: Vec<SpacerPlacement>,
    hits: HitMap,
    targets: BTreeMap<WidgetId, KeyTarget>,
}

impl FrameBuilder {
    fn new() -> Self {
        Self {
            next_id: 0,
            keys: Vec::new(),
            spacers: Vec::new(),
            hits: HitMap::new(),
            targets: BTreeMap::new(),
        }
    }

    fn next_id(&mut self) -> WidgetId {
        self.next_id += 1;
        WidgetId(self.next_id)
    }

    fn push_key(
        &mut self,
        row: usize,
        row_key_index: usize,
        rect: Rect,
        key: &KeyDef,
        row_key_ids: &mut Vec<WidgetId>,
    ) {
        let id = self.next_id();
        let placement_index = self.keys.len();
        self.keys.push(KeyPlacement {
            id,
            row,
            row_key_index,
            rect,
            key: key.clone(),
        });
        self.hits.push(HitRegion::new(id, rect));
        self.targets.insert(id, KeyTarget::Key(placement_index));
        row_key_ids.push(id);
    }

    fn push_spacer(&mut self, row: usize, rect: Rect) -> WidgetId {
        let id = self.next_id();
        self.spacers.push(SpacerPlacement { id, row, rect });
        self.hits.push(HitRegion::new(id, rect));
        self.targets.insert(id, KeyTarget::GapSpace);
        id
    }
}

struct RowBuildSpec<'a> {
    row_idx: usize,
    row: &'a RowDef,
    is_thumbs: bool,
    y: f64,
    key_height: f64,
    width: f64,
    unit: f64,
}

fn build_row(builder: &mut FrameBuilder, spec: RowBuildSpec<'_>) -> RowFrame {
    let RowBuildSpec {
        row_idx,
        row,
        is_thumbs,
        y,
        key_height,
        width,
        unit,
    } = spec;
    let split = split_row(row, is_thumbs);
    let row_has_right = !split.right.is_empty();
    let split_layout = is_thumbs && row_has_right;
    let mut row_key_ids = Vec::new();
    let mut spacer_id = None;

    if !split_layout {
        let requested: Vec<f64> = split
            .left
            .iter()
            .map(|key| key_min_width(key, unit))
            .collect();
        let gaps = (requested.len().saturating_sub(1) as f64) * ROW_SPACING;
        let min_width: f64 = requested.iter().sum::<f64>() + gaps;
        let widths = expanded_widths(&requested, width - min_width);
        let mut x = 0.0;
        for (offset, key) in split.left.iter().enumerate() {
            let key_width = widths[offset];
            let rect = Rect::new(x, y, key_width, key_height);
            builder.push_key(row_idx, offset, rect, key, &mut row_key_ids);
            x += key_width + ROW_SPACING;
        }
    } else {
        let margin = row_inset(row_idx, unit);
        let left_widths: Vec<f64> = split
            .left
            .iter()
            .map(|key| key_min_width(key, unit))
            .collect();
        let right_widths: Vec<f64> = split
            .right
            .iter()
            .map(|key| key_min_width(key, unit))
            .collect();
        let left_content = left_widths.iter().sum::<f64>()
            + (left_widths.len().saturating_sub(1) as f64) * ROW_SPACING;
        let right_content = right_widths.iter().sum::<f64>()
            + (right_widths.len().saturating_sub(1) as f64) * ROW_SPACING;

        let mut x = margin;
        for (offset, key) in split.left.iter().enumerate() {
            let key_width = left_widths[offset];
            let rect = Rect::new(x, y, key_width, key_height);
            builder.push_key(row_idx, offset, rect, key, &mut row_key_ids);
            x += key_width + ROW_SPACING;
        }

        let left_end = margin + left_content;
        let right_start = width - margin - right_content;
        let gap_units = row.gap.unwrap_or(DEFAULT_GAP_UNITS);
        let gap_w = js_round(gap_units * unit);
        let spacer_x = left_end + ROW_SPACING;
        let spacer_width = (right_start - ROW_SPACING - spacer_x).max(gap_w);
        let spacer_rect = Rect::new(spacer_x, y, spacer_width, key_height);
        let spacer = builder.push_spacer(row_idx, spacer_rect);
        spacer_id = Some(spacer);
        row_key_ids.push(spacer);

        let mut right_x = right_start;
        let right_offset = split.marker.map_or(split.left.len(), |marker| marker + 1);
        for (offset, key) in split.right.iter().enumerate() {
            let key_width = right_widths[offset];
            let rect = Rect::new(right_x, y, key_width, key_height);
            builder.push_key(row_idx, right_offset + offset, rect, key, &mut row_key_ids);
            right_x += key_width + ROW_SPACING;
        }
    }

    RowFrame {
        y,
        height: key_height,
        split: split_layout,
        key_ids: row_key_ids,
        spacer: spacer_id,
    }
}

/// Build frame geometry for an explicit layout definition.
pub fn build_layout_frame(
    layout: &LayoutDef,
    layout_name: &str,
    layer: LayoutLayer,
    width: f64,
    monitor_width: f64,
    key_scale: f64,
) -> KeyboardFrame {
    let rows = active_rows(layout, layer);
    let unit = unit_px(layout_name, rows, key_scale, monitor_width);
    let key_height = key_height_px(unit);
    let is_thumbs = layout_name == "thumbs";
    let mut builder = FrameBuilder::new();
    let mut row_frames = Vec::new();

    for (row_idx, row) in rows.iter().enumerate() {
        let y = ROOT_PADDING_VERTICAL + row_idx as f64 * (key_height + ROW_SPACING);
        row_frames.push(build_row(
            &mut builder,
            RowBuildSpec {
                row_idx,
                row,
                is_thumbs,
                y,
                key_height,
                width,
                unit,
            },
        ));
    }

    let content_height = rows.len() as f64 * key_height
        + rows.len().saturating_sub(1) as f64 * ROW_SPACING
        + 2.0 * ROOT_PADDING_VERTICAL;
    KeyboardFrame {
        width,
        height: content_height,
        unit_px: unit,
        key_height,
        panel: Rect::new(0.0, 0.0, width, content_height),
        rows: row_frames,
        keys: builder.keys,
        spacers: builder.spacers,
        hits: builder.hits,
        targets: builder.targets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f64 = 1440.0;

    #[test]
    fn js_round_matches_half_up_for_positive_values() {
        assert_eq!(js_round(19.5), 20.0);
        assert_eq!(js_round(15.5), 16.0);
        assert_eq!(js_round(31.4), 31.0);
        assert_eq!(js_round(-1.5), -1.0);
    }

    #[test]
    fn monitor_width_transposes_for_odd_transforms_and_scales() {
        assert_eq!(
            effective_monitor_width(2880.0, 1800.0, 0, 2.0),
            Some(1440.0)
        );
        assert_eq!(
            effective_monitor_width(2880.0, 1800.0, 2, 2.0),
            Some(1440.0)
        );
        assert_eq!(effective_monitor_width(2880.0, 1800.0, 1, 2.0), Some(900.0));
        assert_eq!(effective_monitor_width(2880.0, 1800.0, 3, 2.0), Some(900.0));
        assert_eq!(
            effective_monitor_width(2880.0, 1800.0, 1, 0.0),
            Some(1800.0)
        );
        assert_eq!(effective_monitor_width(0.0, 0.0, 0, 1.0), None);
    }

    #[test]
    fn default_units_fit_the_monitor_width() {
        let standard = get_layout("standard").unwrap();
        let thumbs = get_layout("thumbs").unwrap();
        assert_eq!(unit_px("standard", &standard.rows, 0.375, WIDTH), 31.0);
        assert_eq!(key_height_px(31.0), 38.0);
        assert_eq!(unit_px("standard", &standard.rows, 0.375, 0.0), 20.0);
        assert_eq!(unit_px("standard", &standard.rows, 1.0, WIDTH), 85.0);
        assert_eq!(key_height_px(85.0), 43.0);
        assert_eq!(key_height_px(400.0), 88.0);
        assert_eq!(key_height_px(4.0), 38.0);
        assert_eq!(unit_px("thumbs", &thumbs.rows, 0.375, WIDTH), 28.0);
        assert_eq!(
            unit_px("thumbs", thumbs.symbols.as_ref().unwrap(), 0.375, WIDTH),
            28.0
        );
    }

    #[test]
    fn standard_frame_allocates_full_width_rows_and_natural_height() {
        let frame = build_frame("standard", LayoutLayer::Base, WIDTH, WIDTH, 0.375).unwrap();
        assert_eq!(frame.unit_px, 31.0);
        assert_eq!(frame.key_height, 38.0);
        assert_eq!(frame.height, 16.0 + 5.0 * 38.0 + 4.0 * 10.0);
        assert_eq!(frame.rows.len(), 5);
        assert_eq!(frame.keys.len(), 60);
        assert!(frame.spacers.is_empty());
        for (index, row) in frame.rows.iter().enumerate() {
            assert_eq!(row.y, 8.0 + index as f64 * 48.0);
            assert_eq!(row.height, 38.0);
            assert!(!row.split);
            let row_keys: Vec<&KeyPlacement> =
                frame.keys.iter().filter(|key| key.row == index).collect();
            assert_eq!(row_keys.len(), row.key_ids.len());
            let last = row_keys.last().unwrap();
            assert_eq!(last.rect.right(), WIDTH);
            let min_width = row_keys
                .iter()
                .map(|key| js_round(key.key.width_units() * 31.0))
                .sum::<f64>()
                + (row_keys.len().saturating_sub(1) as f64) * 10.0;
            let allocated = row_keys.iter().map(|key| key.rect.width).sum::<f64>()
                + (row_keys.len().saturating_sub(1) as f64) * 10.0;
            assert_eq!(allocated, WIDTH);
            assert!(allocated >= min_width);
        }
        let esc = frame.find_label("Esc").unwrap();
        assert_eq!(esc.rect.x, 0.0);
        assert_eq!(esc.rect.width, 113.0);
        let backspace = frame
            .keys
            .iter()
            .find(|k| k.key.action == Some(KeyAction::Backspace))
            .unwrap();
        assert_eq!(backspace.rect.width, 120.0);
        let target = frame
            .target_at(Point::new(esc.rect.x + 4.0, esc.rect.y + 4.0))
            .unwrap();
        assert_eq!(target.1, KeyTarget::Key(0));
        assert_eq!(
            frame.key_at(Point::new(esc.rect.x + 4.0, esc.rect.y + 4.0)),
            Some(esc)
        );
    }

    #[test]
    fn thumbs_frame_splits_rows_at_the_centre_gutter() {
        let frame = build_frame("thumbs", LayoutLayer::Base, WIDTH, WIDTH, 0.375).unwrap();
        assert_eq!(frame.unit_px, 28.0);
        assert_eq!(frame.key_height, 38.0);
        assert_eq!(frame.keys.len(), 46);
        for index in 0..4 {
            let row = &frame.rows[index];
            assert!(row.split);
            assert!(row.spacer.is_some());
            let margin = row_inset(index, 28.0);
            let row_keys: Vec<&KeyPlacement> =
                frame.keys.iter().filter(|key| key.row == index).collect();
            let first = row_keys.first().unwrap();
            let last = row_keys.last().unwrap();
            assert_eq!(first.rect.x, margin);
            assert_eq!(last.rect.right(), WIDTH - margin);
            let spacer = frame.spacers.iter().find(|s| s.row == index).unwrap();
            let left_end = row_keys
                .iter()
                .filter(|key| key.rect.right() < spacer.rect.x)
                .map(|key| key.rect.right())
                .fold(0.0_f64, f64::max);
            assert_eq!(spacer.rect.x, left_end + 10.0);
            assert!(spacer.rect.width > 112.0);
            let target = frame
                .target_at(Point::new(spacer.rect.x + 4.0, spacer.rect.y + 4.0))
                .unwrap();
            assert_eq!(target.1, KeyTarget::GapSpace);
        }
        let row2_spacer = &frame.spacers[2];
        assert!(row2_spacer.rect.x > frame.spacers[0].rect.x);
        let last_row = &frame.rows[4];
        assert!(!last_row.split);
        assert!(last_row.spacer.is_none());
        let last_keys: Vec<&KeyPlacement> = frame.keys.iter().filter(|key| key.row == 4).collect();
        assert_eq!(last_keys.len(), 7);
        assert_eq!(last_keys.last().unwrap().rect.right(), WIDTH);
        let symbols = build_frame("thumbs", LayoutLayer::Symbols, WIDTH, WIDTH, 0.375).unwrap();
        assert_eq!(symbols.keys.len(), 47);
        let emoji = build_frame("thumbs", LayoutLayer::Emoji, WIDTH, WIDTH, 0.375).unwrap();
        assert_eq!(emoji.keys.len(), 47);
        assert_eq!(
            emoji.find_label("😀").unwrap().key.text.as_deref(),
            Some("😀")
        );
    }

    #[test]
    fn thumbs_auto_split_splits_rows_without_a_gap_marker() {
        let row = RowDef {
            keys: vec![
                KeyDef {
                    label: Some("a".into()),
                    keysym: Some("a".into()),
                    shift_keysym: None,
                    text: None,
                    swipe_keysym: None,
                    action: None,
                    width: Some(1.0),
                    repeat: false,
                    align: Default::default(),
                },
                KeyDef {
                    label: Some("b".into()),
                    keysym: Some("b".into()),
                    shift_keysym: None,
                    text: None,
                    swipe_keysym: None,
                    action: None,
                    width: Some(1.0),
                    repeat: false,
                    align: Default::default(),
                },
            ],
            gap: Some(4.0),
        };
        let split = split_row(&row, true);
        assert_eq!(split.left.len(), 1);
        assert_eq!(split.right.len(), 1);
        let unsplit = split_row(&row, false);
        assert_eq!(unsplit.left.len(), 2);
        assert!(unsplit.right.is_empty());
    }

    #[test]
    fn frame_handles_odd_widths_and_unknown_layout() {
        assert!(build_frame("missing", LayoutLayer::Base, WIDTH, WIDTH, 1.0).is_none());
        let narrow = build_frame("standard", LayoutLayer::Base, 400.0, 0.0, 0.375).unwrap();
        assert_eq!(narrow.unit_px, 20.0);
        assert!(narrow.keys.iter().all(|key| key.rect.width > 0.0));
    }
}
