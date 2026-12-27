//! Rendered files frames for the shared frosted popup surfaces.

use tinshell_draw::Paint;
use tinshell_files::browser::{
    BreadcrumbEntry, BreadcrumbMenu, PendingConfirmation, PendingConfirmationKind,
};
use tinshell_files::render::{compute_layout, render_browser_surface, row_rect, sample_window};
use tinshell_ui::UiStyle;
use tinshell_ui::confirm_popup::ConfirmPopup;
use tinshell_ui::popup_surface::glass_scale;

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

fn glass_base() -> [u8; 4] {
    let fill = UiStyle::builtin().panel;
    let card = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
    let pass = 1.0 - fill.a;
    [
        (fill.b * fill.a * 255.0 + card.b * card.a * 255.0 * pass).round() as u8,
        (fill.g * fill.a * 255.0 + card.g * card.a * 255.0 * pass).round() as u8,
        (fill.r * fill.a * 255.0 + card.r * card.a * 255.0 * pass).round() as u8,
        (glass_scale(fill, card) * 255.0).round() as u8,
    ]
}

fn assert_glass_tone(surface: &cairo::ImageSurface, rect: tinshell_draw::Rect, inset: i32) {
    let base = glass_base();
    assert_eq!(base, [13, 9, 8, 191]);
    for y in (rect.y as i32 + inset)..(rect.bottom() as i32 - inset) {
        for x in (rect.x as i32 + inset)..(rect.right() as i32 - inset) {
            let sample = pixel(surface, x, y);
            assert!(
                sample[3] >= base[3],
                "glass alpha never drops below the shared panel-over-card alpha at ({x}, {y}): {sample:?}"
            );
            for channel in 0..3 {
                assert!(
                    sample[channel] >= base[channel],
                    "glass channel stays at or above the shared panel tint at ({x}, {y}): {sample:?} vs {base:?}"
                );
            }
        }
    }
}

fn open_breadcrumb(window: &mut tinshell_files::BrowserWindow) {
    let layout = compute_layout(window);
    let arrow_index = layout
        .segments
        .iter()
        .position(|segment| segment.target.is_empty())
        .unwrap();
    window.breadcrumb_menu = Some(BreadcrumbMenu {
        arrow_index,
        parent: "/".into(),
        entries: vec![BreadcrumbEntry {
            label: "demo".into(),
            path: "/tmp/demo".into(),
            current: true,
        }],
        scroll_offset: 0.0,
        horizontal_scroll_offset: 0.0,
    });
}

fn open_confirm(window: &mut tinshell_files::BrowserWindow) {
    window.pending_confirmation = Some(PendingConfirmation {
        popup: ConfirmPopup::new("Move to trash?", Some("alpha".into())),
        kind: PendingConfirmationKind::Trash {
            paths: vec!["/tmp/demo/alpha".into()],
            use_trash: true,
        },
    });
}

fn row_under_panel(window: &tinshell_files::BrowserWindow) -> usize {
    let layout = compute_layout(window);
    let panel = layout.confirm_popup.unwrap().panel;
    let list = layout.list.unwrap();
    let center_y = panel.y + panel.height / 2.0;
    (0..window.rows.len())
        .find(|index| {
            let rect = row_rect(list, *index, window.scroll.offset);
            center_y >= rect.y && center_y < rect.bottom()
        })
        .unwrap_or(0)
}

fn popup_interior_differs(
    left: &cairo::ImageSurface,
    right: &cairo::ImageSurface,
    rect: tinshell_draw::Rect,
    inset: i32,
) -> bool {
    let x0 = rect.x as i32 + inset;
    let y0 = rect.y as i32 + inset;
    let x1 = rect.right() as i32 - inset;
    let y1 = rect.bottom() as i32 - inset;
    for y in y0..y1 {
        for x in x0..x1 {
            if pixel(left, x, y) != pixel(right, x, y) {
                return true;
            }
        }
    }
    false
}

#[test]
fn breadcrumb_popup_frostes_rendered_listing_rows_at_panel_alpha() {
    let mut window = sample_window(false, 620.0, 390.0);
    open_breadcrumb(&mut window);
    let base = glass_base();
    let layout = compute_layout(&window);
    let menu = layout.breadcrumb_menu.unwrap();
    let sample_x = (menu.rect.right() - 6.0) as i32;
    let sample_y = (menu.inner.bottom() - 2.0) as i32;
    let list = layout.list.unwrap();

    let selected_index = (0..window.rows.len())
        .find(|index| {
            let rect = row_rect(list, *index, window.scroll.offset);
            rect.y < menu.inner.bottom() && rect.bottom() > menu.inner.y
        })
        .unwrap();
    window.rows[selected_index].display_name =
        "alpha-row-name-long-enough-to-glow-under-the-breadcrumb-menu".into();

    window.selection = None;
    let plain = render_browser_surface(&window, 1.0).unwrap();
    let plain_sample = pixel(&plain, sample_x, sample_y);
    assert_glass_tone(&plain, menu.rect, 6);

    window.selection = Some(selected_index);
    let selected = render_browser_surface(&window, 1.0).unwrap();
    let selected_sample = pixel(&selected, sample_x, sample_y);
    assert_glass_tone(&selected, menu.rect, 6);

    assert_eq!(
        plain_sample[3], base[3],
        "breadcrumb glass paints the shared panel token over the card surface"
    );
    assert_eq!(
        selected_sample[3], base[3],
        "selected row underlay never changes glass alpha"
    );
    assert!(
        popup_interior_differs(&plain, &selected, menu.rect, 6),
        "blurred selected row glow bleeds through the breadcrumb glass"
    );
}

#[test]
fn confirm_popup_frostes_rendered_rows_at_panel_alpha() {
    let mut window = sample_window(false, 620.0, 390.0);
    open_confirm(&mut window);
    let base = glass_base();
    let layout = compute_layout(&window);
    let panel = layout.confirm_popup.unwrap().panel;
    let row_index = row_under_panel(&window);
    let sample_x = (panel.right() - 6.0) as i32;
    let sample_y = (panel.y + panel.height / 2.0) as i32;
    window.rows[row_index].display_name =
        "alpha-row-name-long-enough-to-glow-under-the-confirm-popup-panel".into();

    window.selection = None;
    let plain = render_browser_surface(&window, 1.0).unwrap();
    let plain_sample = pixel(&plain, sample_x, sample_y);
    assert_glass_tone(&plain, panel, 6);

    window.selection = Some(row_index);
    let selected = render_browser_surface(&window, 1.0).unwrap();
    let selected_sample = pixel(&selected, sample_x, sample_y);
    assert_glass_tone(&selected, panel, 6);

    assert_eq!(
        plain_sample[3], base[3],
        "confirm glass paints the shared panel token over the card surface"
    );
    assert_eq!(
        selected_sample[3], base[3],
        "selected row underlay never changes glass alpha"
    );
    assert!(
        popup_interior_differs(&plain, &selected, panel, 6),
        "blurred selected row glow bleeds through the confirm glass"
    );
}
