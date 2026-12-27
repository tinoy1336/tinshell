use super::*;

impl ChooserWindow {
    pub fn set_modal(&mut self, modal: Modal) {
        self.closing_modal = None;
        self.modal_frost_cache.borrow_mut().take();
        self.modal_fade = Some(PopupFade::opening(self.now_ms));
        self.modal_hover = None;
        self.modal = Some(modal);
    }

    pub(super) fn dismiss_modal(&mut self) {
        let layout = crate::render::ChooserLayout::compute(self).modal_popup;
        let Some(modal) = self.modal.take() else {
            self.modal_fade = None;
            self.modal_hover = None;
            return;
        };
        if let Some(layout) = layout {
            self.closing_modal = Some(ClosingPortalModal {
                modal,
                layout,
                fade: PopupFade::closing(self.now_ms),
            });
        }
        self.modal_fade = None;
        self.modal_hover = None;
    }

    pub fn modal_ok(&mut self) {
        let Some(Modal::ConfirmOverwrite { pending, .. }) = self.modal.take() else {
            return;
        };
        self.modal_fade = None;
        self.modal_hover = None;
        match pending {
            PendingAccept::Save | PendingAccept::SaveMany => {
                let uris = self.collect_uris();
                self.respond(0, uris);
            }
        }
    }

    pub fn modal_cancel(&mut self) {
        self.dismiss_modal();
    }

    pub(super) fn modal_cause_alive(&self) -> bool {
        match &self.modal {
            Some(Modal::ConfirmOverwrite { target, .. }) => {
                let target_path = Path::new(target);
                let parent_ok = target_path.parent().is_some_and(|parent| {
                    parent.to_string_lossy().trim_end_matches('/')
                        == self.path.trim_end_matches('/')
                });
                parent_ok && target_path.exists()
            }
            None => false,
        }
    }

    pub fn tick_modal(&mut self, now_ms: u64) -> bool {
        if self.modal.is_some() && !self.modal_cause_alive() {
            self.dismiss_modal();
        }
        if let Some(fade) = self.modal_fade.as_mut() {
            fade.tick(now_ms);
        }
        let mut dismiss = false;
        if let Some(closing) = self.closing_modal.as_mut() {
            closing.fade.tick(now_ms);
            dismiss = closing.fade.phase == tinshell_ui::popup_surface::PopupFadePhase::Closed;
        }
        if dismiss {
            self.closing_modal = None;
            if self.modal.is_none() {
                self.modal_frost_cache.borrow_mut().take();
            }
        }
        dismiss
    }
}

impl Modal {
    /// Main prompt text shown for this modal.
    pub fn message(&self) -> String {
        match self {
            Modal::ConfirmOverwrite { target, .. } => {
                format!("a file named \"{}\" already exists", basename(target))
            }
        }
    }

    /// Secondary detail sentence shown below the prompt.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Modal::ConfirmOverwrite { detail, .. } => Some(detail),
        }
    }
}
