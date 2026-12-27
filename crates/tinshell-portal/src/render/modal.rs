use super::*;

/// Geometry of one alert or overwrite dialog, derived from the shared
/// confirmation popup layout.
#[derive(Debug, Clone, PartialEq)]
pub struct ModalGeometry {
    pub panel: Rect,
    pub message: Rect,
    pub detail: Option<Rect>,
    pub primary: Rect,
    pub secondary: Option<Rect>,
}

/// Build the shared house confirmation popup for one portal modal.
pub fn modal_confirm_popup(modal: &Modal) -> ConfirmPopup {
    ConfirmPopup::new(modal.message(), modal.detail().map(str::to_string))
}

/// Compute the shared content-sized alert/confirm panel geometry.
pub fn modal_geometry(layout: &ChooserLayout, modal: &Modal) -> ModalGeometry {
    let popup = modal_confirm_popup(modal).layout(layout.surface);
    ModalGeometry {
        panel: popup.panel,
        message: popup.title,
        detail: popup.body,
        primary: popup.confirm,
        secondary: Some(popup.cancel),
    }
}

pub(crate) fn modal_cache_key(
    modal: &Modal,
    layout: &ChooserLayout,
    popup_layout: &ConfirmPopupLayout,
    scale_x: f64,
    scale_y: f64,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    modal.message().hash(&mut hasher);
    modal.detail().hash(&mut hasher);
    frosted_popup_cache_key(
        popup_layout.panel,
        layout.surface,
        scale_x,
        scale_y,
        hasher.finish(),
    )
}

pub(crate) fn draw_chooser_modal(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    _style: &UiStyle,
    _palette: ChooserPalette,
    hover: &ChooserHover,
) {
    let (scale_x, scale_y) = canvas
        .context()
        .user_to_device_distance(1.0, 1.0)
        .map(|(sx, sy)| (sx.abs(), sy.abs()))
        .unwrap_or((1.0, 1.0));
    if let (Some(modal), Some(popup_layout)) = (&window.modal, &layout.modal_popup) {
        let mut popup = modal_confirm_popup(modal);
        popup.set_hover(if hover.modal_primary {
            Some(ConfirmAction::Confirm)
        } else if hover.modal_secondary {
            Some(ConfirmAction::Cancel)
        } else {
            window.modal_hover
        });
        let opacity = window
            .modal_fade
            .as_ref()
            .map(|fade| fade.opacity(window.now_ms))
            .unwrap_or(1.0);
        let key = modal_cache_key(modal, layout, popup_layout, scale_x, scale_y);
        let mut cache = window.modal_frost_cache.borrow_mut();
        popup.paint_frosted(canvas, popup_layout, key, &mut cache, opacity);
    }
    if let Some(closing) = &window.closing_modal {
        let opacity = closing.fade.opacity(window.now_ms);
        if closing.fade.phase != PopupFadePhase::Closed {
            let popup = modal_confirm_popup(&closing.modal);
            let key = modal_cache_key(&closing.modal, layout, &closing.layout, scale_x, scale_y);
            let mut cache = window.modal_frost_cache.borrow_mut();
            popup.paint_frosted(canvas, &closing.layout, key, &mut cache, opacity);
        }
    }
}

/// Button rectangles for the active modal, matching the shared popup.
pub fn modal_button_boxes(layout: &ChooserLayout, modal: &Modal) -> (Rect, Option<Rect>) {
    let geometry = modal_geometry(layout, modal);
    (geometry.primary, geometry.secondary)
}
