//! Breadcrumb sibling popup layout, paint and interaction.
use super::*;

/// One sibling directory listed in a breadcrumb level popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreadcrumbSiblingEntry {
    pub label: String,
    pub path: String,
    pub current: bool,
}

/// Open sibling-directory popup for one breadcrumb separator arrow.
#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbPopupMenu {
    pub arrow_index: usize,
    pub parent: String,
    pub entries: Vec<BreadcrumbSiblingEntry>,
    pub scroll_offset: f64,
    pub horizontal_scroll_offset: f64,
}

/// Visible sibling-directory row in a breadcrumb popup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BreadcrumbPopupRowLayout {
    pub index: usize,
    pub rect: Rect,
    pub active: bool,
}

/// Geometry of an open breadcrumb sibling-directory popup.
#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbPopupLayout {
    pub rect: Rect,
    pub inner: Rect,
    pub content_clip: Rect,
    pub rows: Vec<BreadcrumbPopupRowLayout>,
    pub content_height: f64,
    pub viewport_height: f64,
    pub max_scroll: f64,
    pub scroll_offset: f64,
    pub content_width: f64,
    pub label_viewport_width: f64,
    pub max_horizontal_scroll: f64,
    pub horizontal_scroll_offset: f64,
    pub horizontal_scrollbar: Option<Rect>,
}

/// Breadcrumb popup retained while its close fade finishes.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosingBreadcrumbPopup {
    pub menu: BreadcrumbPopupMenu,
    pub layout: BreadcrumbPopupLayout,
    pub fade: PopupFade,
}

/// Open the sibling-directory popup for one breadcrumb separator arrow.
pub fn open_breadcrumb_popup(
    items: &[PathBarItem],
    arrow_index: usize,
) -> Option<BreadcrumbPopupMenu> {
    let Some(PathBarItem::Segment(segment)) = items.get(arrow_index + 1) else {
        return None;
    };
    let target = segment.target.clone();
    let parent = std::path::Path::new(&target)
        .parent()
        .map(|path| path.to_string_lossy().into_owned())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "/".to_string());
    let mut entries = Vec::new();
    if let Ok(read) = std::fs::read_dir(&parent) {
        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let label = entry.file_name().to_string_lossy().into_owned();
            let path = path.to_string_lossy().into_owned();
            entries.push(BreadcrumbSiblingEntry {
                current: path == target,
                label,
                path,
            });
        }
    }
    entries.sort_by(|left, right| {
        left.label
            .to_lowercase()
            .cmp(&right.label.to_lowercase())
            .then_with(|| left.label.cmp(&right.label))
    });
    Some(BreadcrumbPopupMenu {
        arrow_index,
        parent,
        entries,
        scroll_offset: 0.0,
        horizontal_scroll_offset: 0.0,
    })
}

/// Open the sibling popup for a path's separator arrow.
pub fn open_breadcrumb_popup_for_path(
    path: &str,
    arrow_index: usize,
) -> Option<BreadcrumbPopupMenu> {
    open_breadcrumb_popup(&path_bar_items(path), arrow_index)
}

/// Build a closing popup copy for the shared close fade timeline.
pub fn closing_breadcrumb_popup(
    menu: BreadcrumbPopupMenu,
    layout: BreadcrumbPopupLayout,
    now_ms: u64,
) -> ClosingBreadcrumbPopup {
    ClosingBreadcrumbPopup {
        menu,
        layout,
        fade: PopupFade::closing(now_ms),
    }
}

/// True while the popup accepts input.
pub fn breadcrumb_popup_interactive(
    menu: Option<&BreadcrumbPopupMenu>,
    fade: Option<&PopupFade>,
) -> bool {
    menu.is_some()
        && fade.is_none_or(|fade| {
            !matches!(
                fade.phase,
                popup_surface::PopupFadePhase::Closing | popup_surface::PopupFadePhase::Closed
            )
        })
}

/// Advance open and closing fade timelines; returns true when the closing copy
/// reached its deadline and should be dismissed.
pub fn tick_breadcrumb_popup_fade(
    fade: &mut Option<PopupFade>,
    closing: &mut Option<ClosingBreadcrumbPopup>,
    now_ms: u64,
) -> bool {
    if let Some(fade) = fade.as_mut() {
        fade.tick(now_ms);
    }
    let mut dismiss = false;
    if let Some(closing) = closing.as_mut() {
        closing.fade.tick(now_ms);
        dismiss = closing.fade.phase == popup_surface::PopupFadePhase::Closed;
    }
    if dismiss {
        *closing = None;
    }
    dismiss
}

/// Next frame deadline for an opening or closing popup.
pub fn breadcrumb_popup_deadline_ms(
    fade: Option<&PopupFade>,
    closing: Option<&ClosingBreadcrumbPopup>,
    now_ms: u64,
) -> Option<u64> {
    [
        fade.and_then(|fade| fade.next_deadline_ms(now_ms)),
        closing.and_then(|closing| closing.fade.next_deadline_ms(now_ms)),
    ]
    .into_iter()
    .flatten()
    .min()
}

/// Lay out the sibling popup beside `arrow` inside `surface`.
pub fn layout_breadcrumb_popup(
    menu: &BreadcrumbPopupMenu,
    arrow: Rect,
    surface: Rect,
    style: &UiStyle,
) -> BreadcrumbPopupLayout {
    let max_label_width = menu
        .entries
        .iter()
        .map(|entry| {
            measure_text(
                &style.font_family,
                &entry.label,
                BREADCRUMB_MENU_FONT_SIZE,
                TextStyleWeight::Normal,
            )
        })
        .fold(0.0_f64, f64::max);
    let available_width = (surface.width - 8.0).max(0.0);
    let max_width = BREADCRUMB_MENU_MAX_WIDTH.min(available_width);
    let min_width = BREADCRUMB_MENU_MIN_WIDTH.min(max_width);
    let width = (max_label_width + 2.0 * BREADCRUMB_MENU_PAD_X + 4.0)
        .clamp(min_width, max_width.max(min_width));
    let content_height = menu.entries.len() as f64 * BREADCRUMB_MENU_ROW_HEIGHT;
    let max_inner = (BREADCRUMB_MENU_MAX_HEIGHT
        - 2.0 * BREADCRUMB_MENU_OUTER_PAD
        - 2.0 * BREADCRUMB_MENU_GLOW_PAD_Y)
        .max(BREADCRUMB_MENU_ROW_HEIGHT);
    let viewport_height = content_height
        .min(max_inner)
        .max(if menu.entries.is_empty() {
            0.0
        } else {
            BREADCRUMB_MENU_ROW_HEIGHT
        });
    let inner_width = (width - 2.0 * BREADCRUMB_MENU_OUTER_PAD).max(0.0);
    let label_viewport_width = (inner_width - 2.0 * BREADCRUMB_MENU_PAD_X).max(0.0);
    let content_width = max_label_width.max(0.0);
    let max_horizontal_scroll = (content_width - label_viewport_width).max(0.0);
    let horizontal_scrollbar_band = if max_horizontal_scroll > 0.0 {
        BREADCRUMB_H_SCROLLBAR_BAND
    } else {
        0.0
    };
    let panel_height = viewport_height
        + 2.0 * BREADCRUMB_MENU_OUTER_PAD
        + 2.0 * BREADCRUMB_MENU_GLOW_PAD_Y
        + horizontal_scrollbar_band;
    let mut x = arrow.x.floor();
    let mut y = (arrow.bottom() + BREADCRUMB_MENU_GAP).round();
    if y + panel_height > surface.bottom() - 4.0 {
        y = (surface.bottom() - 4.0 - panel_height).round();
    }
    let max_x = (surface.right() - 4.0 - width).max(4.0);
    let max_y = (surface.bottom() - 4.0 - panel_height).max(4.0);
    x = x.clamp(4.0, max_x);
    y = y.clamp(4.0, max_y);
    let rect = Rect::new(x, y, width, panel_height);
    let content_clip = Rect::new(
        rect.x + BREADCRUMB_MENU_OUTER_PAD,
        rect.y + BREADCRUMB_MENU_OUTER_PAD,
        inner_width,
        viewport_height + 2.0 * BREADCRUMB_MENU_GLOW_PAD_Y,
    );
    let inner = Rect::new(
        rect.x + BREADCRUMB_MENU_OUTER_PAD,
        rect.y + BREADCRUMB_MENU_OUTER_PAD + BREADCRUMB_MENU_GLOW_PAD_Y,
        inner_width,
        viewport_height,
    );
    let max_scroll = (content_height - viewport_height).max(0.0);
    let scroll_offset = menu.scroll_offset.clamp(0.0, max_scroll);
    let horizontal_scroll_offset = menu
        .horizontal_scroll_offset
        .clamp(0.0, max_horizontal_scroll);
    let horizontal_scrollbar = if max_horizontal_scroll > 0.0 {
        Scrollbar::new(BREADCRUMB_H_SCROLLBAR_SPEC)
            .layout(
                rect,
                &ScrollState {
                    offset: horizontal_scroll_offset,
                    content: content_width,
                    viewport: label_viewport_width,
                },
            )
            .map(|layout| layout.thumb)
    } else {
        None
    };
    let start = (scroll_offset / BREADCRUMB_MENU_ROW_HEIGHT)
        .floor()
        .max(0.0) as usize;
    let end = (((scroll_offset + viewport_height) / BREADCRUMB_MENU_ROW_HEIGHT).ceil() as usize)
        .min(menu.entries.len())
        .max(start);
    let mut rows = Vec::new();
    for index in start..end {
        let y = inner.y + index as f64 * BREADCRUMB_MENU_ROW_HEIGHT - scroll_offset;
        rows.push(BreadcrumbPopupRowLayout {
            index,
            rect: Rect::new(inner.x, y, inner.width, BREADCRUMB_MENU_ROW_HEIGHT),
            active: menu.entries[index].current,
        });
    }
    BreadcrumbPopupLayout {
        rect,
        inner,
        content_clip,
        rows,
        content_height,
        viewport_height,
        max_scroll,
        scroll_offset,
        content_width,
        label_viewport_width,
        max_horizontal_scroll,
        horizontal_scroll_offset,
        horizontal_scrollbar,
    }
}

/// Scroll the sibling popup current row into view when it opens.
pub fn reveal_breadcrumb_popup_current(
    menu: &mut BreadcrumbPopupMenu,
    layout: &BreadcrumbPopupLayout,
) {
    if let Some(current_index) = menu.entries.iter().position(|entry| entry.current) {
        let top = current_index as f64 * BREADCRUMB_MENU_ROW_HEIGHT;
        let bottom = top + BREADCRUMB_MENU_ROW_HEIGHT;
        let offset = menu.scroll_offset;
        let desired = if top < offset {
            top
        } else if bottom > offset + layout.viewport_height {
            bottom - layout.viewport_height
        } else {
            offset
        };
        menu.scroll_offset = desired.clamp(0.0, layout.max_scroll);
    }
}

/// Clipped row boxes in the same order as `layout.rows`.
pub fn breadcrumb_popup_hit_rows(layout: &BreadcrumbPopupLayout) -> Vec<(Rect, usize)> {
    let mut hits = Vec::new();
    for row in &layout.rows {
        let top = row.rect.y.max(layout.inner.y);
        let bottom = row.rect.bottom().min(layout.inner.bottom());
        if bottom > top {
            hits.push((
                Rect::new(row.rect.x, top, row.rect.width, bottom - top),
                row.index,
            ));
        }
    }
    hits
}

/// Interactive horizontal scrollbar hit rectangle in the popup.
pub fn breadcrumb_popup_scrollbar_hit(layout: &BreadcrumbPopupLayout) -> Option<Rect> {
    if layout.max_horizontal_scroll <= 0.0 {
        return None;
    }
    let state = ScrollState {
        offset: layout.horizontal_scroll_offset,
        content: layout.content_width,
        viewport: layout.label_viewport_width,
    };
    Scrollbar::new(BREADCRUMB_H_SCROLLBAR_SPEC).hit_rect(layout.rect, &state)
}

/// True when `(x, y)` lies inside the popup panel.
pub fn breadcrumb_popup_contains(layout: &BreadcrumbPopupLayout, x: f64, y: f64) -> bool {
    x >= layout.rect.x && x < layout.rect.right() && y >= layout.rect.y && y < layout.rect.bottom()
}

/// Row index under `(x, y)` within the clipped row viewport.
pub fn breadcrumb_popup_row_at(layout: &BreadcrumbPopupLayout, x: f64, y: f64) -> Option<usize> {
    breadcrumb_popup_hit_rows(layout)
        .into_iter()
        .find_map(|(rect, index)| {
            (x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()).then_some(index)
        })
}

/// Apply one wheel or touchpad delta to the sibling popup's clamped offsets.
pub fn scroll_breadcrumb_popup(
    menu: &mut BreadcrumbPopupMenu,
    layout: &BreadcrumbPopupLayout,
    dx: f64,
    dy: f64,
) -> bool {
    let mut changed = false;
    if dx != 0.0 && layout.max_horizontal_scroll > 0.0 {
        let next = (menu.horizontal_scroll_offset + dx).clamp(0.0, layout.max_horizontal_scroll);
        changed |= (next - menu.horizontal_scroll_offset).abs() > f64::EPSILON;
        menu.horizontal_scroll_offset = next;
    }
    if dy != 0.0 {
        let next = (menu.scroll_offset + dy).clamp(0.0, layout.max_scroll);
        changed |= (next - menu.scroll_offset).abs() > f64::EPSILON;
        menu.scroll_offset = next;
    }
    changed
}

/// Offset from dragging the popup horizontal scrollbar thumb.
pub fn drag_breadcrumb_popup_scrollbar(
    layout: &BreadcrumbPopupLayout,
    point: tinshell_draw::Point,
    grab_offset: f64,
) -> Option<f64> {
    let state = ScrollState {
        offset: layout.horizontal_scroll_offset,
        content: layout.content_width,
        viewport: layout.label_viewport_width,
    };
    Scrollbar::new(BREADCRUMB_H_SCROLLBAR_SPEC)
        .drag_offset(layout.rect, &state, point, grab_offset)
        .map(|offset| offset.clamp(0.0, layout.max_horizontal_scroll))
}

/// Result of routing one key press in the sibling popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreadcrumbPopupKeyOutcome {
    None,
    Close,
    Activate(usize),
}

/// Shared pointer-independent keyboard routing for the sibling popup: Escape
/// closes, arrows move the hovered row, Enter activates it.
pub fn route_breadcrumb_popup_key(
    key: crate::Key,
    modifiers: crate::Modifiers,
    menu: &mut BreadcrumbPopupMenu,
    layout: &BreadcrumbPopupLayout,
    hover_row: &mut Option<usize>,
) -> BreadcrumbPopupKeyOutcome {
    if key == crate::Key::Escape {
        return BreadcrumbPopupKeyOutcome::Close;
    }
    if modifiers.ctrl || modifiers.alt || modifiers.super_key {
        return BreadcrumbPopupKeyOutcome::None;
    }
    match key {
        crate::Key::Down | crate::Key::Up => {
            if menu.entries.is_empty() {
                return BreadcrumbPopupKeyOutcome::None;
            }
            let last = menu.entries.len() - 1;
            let current = hover_row
                .or_else(|| menu.entries.iter().position(|entry| entry.current))
                .unwrap_or(0);
            let next = if key == crate::Key::Down {
                (current + 1).min(last)
            } else {
                current.saturating_sub(1)
            };
            *hover_row = Some(next);
            let row_top = next as f64 * BREADCRUMB_MENU_ROW_HEIGHT;
            let row_bottom = row_top + BREADCRUMB_MENU_ROW_HEIGHT;
            let offset = menu.scroll_offset;
            if row_top < offset {
                menu.scroll_offset = row_top.clamp(0.0, layout.max_scroll);
            } else if row_bottom > offset + layout.viewport_height {
                menu.scroll_offset =
                    (row_bottom - layout.viewport_height).clamp(0.0, layout.max_scroll);
            }
            BreadcrumbPopupKeyOutcome::None
        }
        crate::Key::Enter => {
            let index = hover_row.or_else(|| menu.entries.iter().position(|entry| entry.current));
            match index {
                Some(index) if index < menu.entries.len() => {
                    BreadcrumbPopupKeyOutcome::Activate(index)
                }
                _ => BreadcrumbPopupKeyOutcome::None,
            }
        }
        _ => BreadcrumbPopupKeyOutcome::None,
    }
}

/// Per-frame hover and drop state for painting the shared sibling popup.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BreadcrumbPopupState {
    pub hover_row: Option<usize>,
    pub drop_row: Option<usize>,
    pub drop_pulse: f64,
}

const POPUP_GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;

fn draw_popup_text_shadow(
    canvas: &Canvas,
    layout: &Layout,
    x: f64,
    y: f64,
    metrics: &tinshell_draw::LayoutMetrics,
    shadow: Paint,
    blur: f64,
) {
    if shadow.a <= 0.0 {
        return;
    }
    let cr = canvas.context();
    let radius = blur as i32;
    let clip_radius = (0.5 * blur * POPUP_GAUSSIAN_SCALE * 1.5 + 0.5).floor();
    let child_x = x + metrics.ink_x;
    let child_y = y + metrics.ink_y;
    let child_w = metrics.ink_width;
    let child_h = metrics.ink_height;
    let origin_x = child_x - clip_radius;
    let origin_y = child_y - clip_radius;
    let bounds_w = child_w + clip_radius * 2.0;
    let bounds_h = child_h + clip_radius * 2.0;
    let width = bounds_w.ceil().max(1.0) as i32;
    let height = bounds_h.ceil().max(1.0) as i32;
    let mut surface = match cairo::ImageSurface::create(cairo::Format::ARgb32, width, height) {
        Ok(surface) => surface,
        Err(_) => return,
    };
    surface.set_device_offset(-origin_x, -origin_y);
    {
        let Ok(mask_cr) = cairo::Context::new(&surface) else {
            return;
        };
        mask_cr.translate(x, y);
        crate::pangocairo::functions::show_layout(&mask_cr, layout);
    }
    surface.flush();
    if radius > 1 {
        let width_px = width as usize;
        let height_px = height as usize;
        let blur_radius = ((0.5 * radius as f64).ceil().max(1.0)) as usize;
        if let Ok(mut data) = surface.data() {
            glow::blur_argb32(&mut data, width_px, height_px, blur_radius, 3);
        }
        surface.mark_dirty();
    }
    let _ = cr.save();
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    cr.new_path();
    cr.rectangle(origin_x, origin_y, bounds_w, bounds_h);
    let _ = cr.fill();
    let _ = cr.restore();
}

/// Colours, content and fade state for the shared breadcrumb sibling popup.
pub struct BreadcrumbPopupPaint<'a> {
    pub ink: Paint,
    pub accent: Paint,
    pub menu: &'a BreadcrumbPopupMenu,
    pub layout: &'a BreadcrumbPopupLayout,
    pub state: BreadcrumbPopupState,
    pub underlay: Paint,
    pub key: u64,
    pub cache: &'a mut Option<PopupSurfaceCache>,
    pub opacity: f64,
}

/// Paint a frosted sibling popup with fade opacity, active/hover row glow and
/// overflow scrollbar. Shared by Files and the portal chooser.
pub fn draw_breadcrumb_popup(
    canvas: &Canvas,
    style: &UiStyle,
    paint: &mut BreadcrumbPopupPaint<'_>,
) -> bool {
    let BreadcrumbPopupPaint {
        ink,
        accent,
        menu,
        layout,
        state,
        underlay,
        key,
        opacity,
        ..
    } = *paint;
    let cache = &mut *paint.cache;
    if opacity <= 0.0 {
        return false;
    }
    let spec = frosted_menu_spec(style, underlay);
    popup_surface::paint_frosted_popup(canvas, layout.rect, &spec, key, cache, opacity, |group| {
        let cr = group.context();
        let _ = cr.save();
        cr.rectangle(
            layout.content_clip.x,
            layout.content_clip.y,
            layout.content_clip.width.max(0.0),
            layout.content_clip.height.max(0.0),
        );
        cr.clip();
        for row in &layout.rows {
            let Some(entry) = menu.entries.get(row.index) else {
                continue;
            };
            let hovered = state.hover_row == Some(row.index);
            let drop_hovered = state.drop_row == Some(row.index);
            let glow = row.active || hovered || drop_hovered;
            let glow_alpha = if drop_hovered { state.drop_pulse } else { 1.0 };
            let colour = if row.active { accent } else { ink };
            let label_width = layout.label_viewport_width;
            let horizontal_overflow = layout.max_horizontal_scroll > 0.0;
            let mut label_style = text_style(
                &style.font_family,
                BREADCRUMB_MENU_FONT_SIZE,
                colour,
                TextStyleWeight::Normal,
            );
            if !horizontal_overflow {
                label_style.wrap_width = Some(label_width);
                label_style.ellipsize = true;
            }
            let label_layout = group.pango_layout_logical(&entry.label, &label_style);
            let metrics = group.layout_metrics(&label_layout);
            let viewport = Rect::new(
                row.rect.x + BREADCRUMB_MENU_PAD_X,
                row.rect.y,
                label_width,
                row.rect.height,
            );
            let label = Rect::new(
                viewport.x - layout.horizontal_scroll_offset,
                row.rect.y,
                label_width,
                row.rect.height,
            );
            if glow {
                let (x, y) = aligned_text_xy(label, &metrics, 0.0, 0.5);
                let padding = glow::glow_padding(HOVER_GLOW_BLUR);
                let clip_x = (viewport.x - padding).max(layout.content_clip.x);
                let clip_right = (viewport.right() + padding).min(layout.content_clip.right());
                let glow_clip = Rect::new(
                    clip_x,
                    layout.content_clip.y,
                    (clip_right - clip_x).max(0.0),
                    layout.content_clip.height,
                );
                let _ = cr.save();
                cr.rectangle(glow_clip.x, glow_clip.y, glow_clip.width, glow_clip.height);
                cr.clip();
                let draw_glow = |target: &Canvas| {
                    draw_popup_text_shadow(
                        target,
                        &label_layout,
                        x,
                        y,
                        &metrics,
                        HOVER_GLOW_COLOUR,
                        HOVER_GLOW_BLUR,
                    );
                };
                if glow_alpha < 1.0 {
                    group.paint_group(glow_alpha.clamp(0.0, 1.0), draw_glow);
                } else {
                    draw_glow(group);
                }
                let _ = cr.restore();
            }
            let _ = cr.save();
            cr.rectangle(
                viewport.x,
                viewport.y,
                viewport.width.max(0.0),
                viewport.height.max(0.0),
            );
            cr.clip();
            let (x, y) = aligned_text_xy(label, &metrics, 0.0, 0.5);
            draw_layout_hclip(group, x, y, &label_layout);
            let _ = cr.restore();
        }
        let _ = cr.restore();
        if layout.max_horizontal_scroll > 0.0 {
            let state = ScrollState {
                offset: layout.horizontal_scroll_offset,
                content: layout.content_width,
                viewport: layout.label_viewport_width,
            };
            let _ = Scrollbar::new(BREADCRUMB_H_SCROLLBAR_SPEC).paint(group, layout.rect, &state);
        }
    })
}
