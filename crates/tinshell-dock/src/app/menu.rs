use super::*;
use crate::config::{APPLET_BLUETOOTH, APPLET_SCREENGRAB, APPLET_WIFI};

impl DockApp {
    /// Rows for the centred menu window from live state.
    /// Production menu model for the open menu, or none for the capture
    /// overlay and closed shell.
    pub(crate) fn live_menu_model(&self) -> Option<crate::menu::MenuModel> {
        self.menu_model_for(self.menus.open?)
    }
    pub(crate) fn menu_model_for(&self, kind: MenuKind) -> Option<crate::menu::MenuModel> {
        match kind {
            MenuKind::Wifi => Some(crate::menu::wifi_menu_model_at(
                &self.typed_config,
                &self.models.wifi.menu_view(),
                self.menus.hovered_row,
                self.menu_spinner.angle(),
                self.menus.hovered_eye_row,
            )),
            MenuKind::Bluetooth => Some(crate::menu::bluetooth_menu_model_at(
                &self.typed_config,
                &self.models.bluetooth.menu_view(),
                self.menus.hovered_row,
                self.menu_spinner.angle(),
            )),
            MenuKind::ScreengrabSettings => Some(crate::menu::screengrab_settings_model(
                &self.typed_config,
                self.menus.hovered_row,
                self.menus.edit.as_ref(),
            )),
            MenuKind::ScreengrabCapture => None,
        }
    }
    pub fn menu_spinner_active(&self) -> bool {
        match self.menus.open {
            Some(MenuKind::Wifi) => self.models.wifi.connecting.is_some(),
            Some(MenuKind::Bluetooth) => {
                self.models.bluetooth.busy_path.is_some()
                    || (self.models.bluetooth.discovering
                        && self.models.bluetooth.devices.is_empty())
            }
            _ => false,
        }
    }
    /// Advance the shared menu spinner angle and its active/idle state.
    pub fn update_menu_spinner(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        let active = self.menu_spinner_active();
        self.menu_spinner.set_spinning(active, now);
        self.menu_spinner.tick(now);
    }
    /// Prepare live menu data and poll timing after a menu opens.
    pub fn prepare_menu(&mut self, kind: MenuKind, now_ms: u64) {
        self.scene_dirty = true;
        let now = now_ms as f64;
        match kind {
            MenuKind::Wifi => {
                self.models.refresh_wifi_menu(&mut self.backend);
                if self.models.wifi.enabled {
                    let _ = self.backend.call(APPLET_WIFI, "rescanWifi", &[]);
                    self.models.wifi.menu_scan = true;
                    self.models.wifi.scanning = true;
                    self.models.wifi.scan_deadline_ms = Some(now + 2800.0);
                }
                self.backend_poll_deadlines
                    .insert("wifiMenu".to_string(), 0);
            }
            MenuKind::Bluetooth => {
                let _ = self.backend.call(APPLET_BLUETOOTH, "registerAgent", &[]);
                self.models.refresh_bluetooth_menu(&mut self.backend);
                if self.models.bluetooth.enabled {
                    let _ = self.backend.call(APPLET_BLUETOOTH, "startDiscovery", &[]);
                    self.models.bluetooth.we_started_discovery = true;
                }
                self.backend_poll_deadlines
                    .insert("bluetoothMenu".to_string(), 0);
            }
            _ => {}
        }
        self.sync_open_menu_panel();
        self.menu_content_generation = self.menu_content_generation.wrapping_add(1);
        self.sync_screengrab_step(now_ms);
    }
    /// Drop the hovered applet, row cursor keeper and overflow clock hover state.
    pub fn clear_hover_state(&mut self, now_ms: f64) {
        self.router.clear_hover_target();
        self.clock.cursor_in_overflow = false;
        let names: Vec<String> = self.row.cursor_inside().iter().cloned().collect();
        for name in names {
            self.row.cursor_leave(&name, now_ms);
        }
    }
    /// Close the open menu and stop discovery the menu started.
    pub fn close_menu(&mut self, now_ms: u64) {
        self.scene_dirty = true;
        let was = self.menus.open;
        if was == Some(MenuKind::Bluetooth) {
            let _ = self.backend.call(APPLET_BLUETOOTH, "unregisterAgent", &[]);
            if self.models.bluetooth.we_started_discovery {
                let _ = self.backend.call(APPLET_BLUETOOTH, "stopDiscovery", &[]);
                self.models.bluetooth.we_started_discovery = false;
            }
        }
        if was == Some(MenuKind::Wifi) {
            self.models.wifi.menu_scan = false;
            self.models.wifi.scanning = false;
            self.models.wifi.scan_deadline_ms = None;
            self.models.wifi.step.set_spin(2, false, now_ms as f64);
        }
        self.backend_poll_deadlines.remove("wifiMenu");
        self.backend_poll_deadlines.remove("bluetoothMenu");
        let _ = self
            .menus
            .begin_close(now_ms as f64, self.typed_config.timing.menu_fade.max(0.0));
        self.update_menu_spinner(now_ms);
        self.menu_content_generation = self.menu_content_generation.wrapping_add(1);
        self.clear_hover_state(now_ms as f64);
        self.sync_screengrab_step(now_ms);
        let paired = match was {
            Some(MenuKind::Wifi) => APPLET_WIFI,
            Some(MenuKind::Bluetooth) => APPLET_BLUETOOTH,
            Some(MenuKind::ScreengrabCapture | MenuKind::ScreengrabSettings) => APPLET_SCREENGRAB,
            _ => return,
        };
        if self.panel_hub.current() == Some(paired) && self.live.panel_open(paired) {
            self.begin_close_open_panel(now_ms as f64);
        }
    }
    /// Update the content-driven panel rect from the current menu model.
    pub fn sync_open_menu_panel(&mut self) {
        self.scene_dirty = true;
        let Some(model) = self.live_menu_model() else {
            return;
        };
        let panel = if model.rows.is_empty() {
            None
        } else {
            crate::menu::shell_menu_panel(&self.typed_config, &model.rows).ok()
        };
        if self.menus.panel_rect != panel {
            self.menus.panel_rect = panel;
            self.bindings_revision = self.bindings_revision.wrapping_add(1);
        }
        self.menu_content_generation = self.menu_content_generation.wrapping_add(1);
    }
    /// Refresh live data for the open data-backed menu.
    pub fn refresh_open_menu(&mut self) {
        match self.menus.open {
            Some(MenuKind::Wifi) => self.models.refresh_wifi_menu(&mut self.backend),
            Some(MenuKind::Bluetooth) => self.models.refresh_bluetooth_menu(&mut self.backend),
            _ => {}
        }
    }
    /// Run one menu row action against the backend or config.
    pub fn apply_menu_action(&mut self, action: crate::menu::MenuAction, now_ms: u64) {
        let now = now_ms as f64;
        if !matches!(action, crate::menu::MenuAction::SgEdit { .. }) {
            self.menus.edit = None;
            self.menus.text_drag = None;
        }
        match action {
            crate::menu::MenuAction::WifiClick { ssid, security } => {
                if self.models.wifi.connecting.is_some()
                    || self.models.wifi.pending_action.is_some()
                {
                    return;
                }
                if self.models.wifi.password_for.as_deref() == Some(ssid.as_str()) {
                    self.models.wifi.password_for = None;
                    self.models.wifi.password_buffer.set_text("");
                    self.models.wifi.password_visible = false;
                    return;
                }
                self.models.wifi.connecting = Some(ssid.clone());
                self.models.wifi.pending_action = Some("connect".to_string());
                self.models.wifi.pending_ssid = Some(ssid.clone());
                self.models.wifi.pending_security = security.clone();
                self.models.wifi.pending_password = false;
                self.models.wifi.menu_error = None;
                let result = self.backend.call(
                    APPLET_WIFI,
                    "connectWifi",
                    &[Value::String(ssid.clone()), Value::Null],
                );
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.wifi.pending_action = None;
                self.models.wifi.pending_ssid = None;
                self.models.wifi.pending_security.clear();
                self.models.wifi.connecting = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_wifi_menu(&mut self.backend);
                } else if !security.is_empty() {
                    self.models.wifi.password_for = Some(ssid);
                    self.models.wifi.password_buffer.set_text("");
                    self.models.wifi.password_visible = false;
                } else {
                    self.models.wifi.menu_error =
                        Some(error.unwrap_or_else(|| "Connection failed".into()));
                }
            }
            crate::menu::MenuAction::WifiDisconnect => {
                if self.models.wifi.connecting.is_some()
                    || self.models.wifi.pending_action.is_some()
                {
                    return;
                }
                self.models.wifi.connecting = Some(String::new());
                self.models.wifi.pending_action = Some("disconnect".to_string());
                self.models.wifi.pending_ssid = None;
                self.models.wifi.pending_security.clear();
                self.models.wifi.pending_password = false;
                self.models.wifi.menu_error = None;
                let result = self.backend.call(APPLET_WIFI, "disconnectWifi", &[]);
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.wifi.pending_action = None;
                self.models.wifi.connecting = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_wifi_menu(&mut self.backend);
                } else {
                    self.models.wifi.menu_error =
                        Some(error.unwrap_or_else(|| "Disconnect failed".into()));
                }
            }
            crate::menu::MenuAction::WifiForget { ssid } => {
                if self.models.wifi.connecting.is_some()
                    || self.models.wifi.pending_action.is_some()
                {
                    return;
                }
                self.models.wifi.pending_action = Some("forget".to_string());
                self.models.wifi.pending_ssid = Some(ssid.clone());
                self.models.wifi.pending_security.clear();
                self.models.wifi.pending_password = false;
                let result =
                    self.backend
                        .call(APPLET_WIFI, "forgetWifiNetwork", &[Value::String(ssid)]);
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.wifi.pending_action = None;
                self.models.wifi.pending_ssid = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_wifi_menu(&mut self.backend);
                } else {
                    self.models.wifi.menu_error =
                        Some(error.unwrap_or_else(|| "Forget failed".into()));
                }
            }
            crate::menu::MenuAction::WifiSubmit { ssid } => {
                if self.models.wifi.connecting.is_some()
                    || self.models.wifi.pending_action.is_some()
                {
                    return;
                }
                let password = self.models.wifi.password_buffer.text().to_string();
                self.models.wifi.password_buffer.set_text("");
                self.models.wifi.password_visible = false;
                self.models.wifi.connecting = Some(ssid.clone());
                self.models.wifi.pending_action = Some("connect".to_string());
                self.models.wifi.pending_ssid = Some(ssid.clone());
                self.models.wifi.pending_security.clear();
                self.models.wifi.pending_password = true;
                self.models.wifi.password_for = None;
                self.models.wifi.menu_error = None;
                let result = self.backend.call(
                    APPLET_WIFI,
                    "connectWifi",
                    &[Value::String(ssid), Value::String(password)],
                );
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.wifi.pending_action = None;
                self.models.wifi.pending_ssid = None;
                self.models.wifi.pending_password = false;
                self.models.wifi.connecting = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_wifi_menu(&mut self.backend);
                } else {
                    self.models.wifi.menu_error =
                        Some(error.unwrap_or_else(|| "Connection failed".into()));
                }
            }
            crate::menu::MenuAction::WifiCancelPassword => {
                self.models.wifi.password_for = None;
                self.models.wifi.password_buffer.set_text("");
                self.models.wifi.password_visible = false;
            }
            crate::menu::MenuAction::WifiTogglePassword => {
                self.models.wifi.password_visible = !self.models.wifi.password_visible;
            }
            crate::menu::MenuAction::BtClick {
                path,
                connected,
                paired,
            } => {
                if self.models.bluetooth.busy_path.is_some()
                    || self.models.bluetooth.pending_action.is_some()
                {
                    return;
                }
                self.models.bluetooth.busy_path = Some(path.clone());
                self.models.bluetooth.menu_error = None;
                let result = if connected {
                    self.models.bluetooth.pending_action = Some("disconnectDevice".to_string());
                    self.models.bluetooth.pending_path = Some(path.clone());
                    self.models.bluetooth.pending_then_connect = false;
                    self.backend.call(
                        APPLET_BLUETOOTH,
                        "disconnectDevice",
                        &[Value::String(path.clone())],
                    )
                } else if paired {
                    self.models.bluetooth.pending_action = Some("connectDevice".to_string());
                    self.models.bluetooth.pending_path = Some(path.clone());
                    self.models.bluetooth.pending_then_connect = false;
                    self.backend.call(
                        APPLET_BLUETOOTH,
                        "connectDevice",
                        &[Value::String(path.clone())],
                    )
                } else {
                    self.models.bluetooth.pending_action = Some("pairDevice".to_string());
                    self.models.bluetooth.pending_path = Some(path.clone());
                    self.models.bluetooth.pending_then_connect = true;
                    self.backend.call(
                        APPLET_BLUETOOTH,
                        "pairDevice",
                        &[Value::String(path.clone())],
                    )
                };
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.bluetooth.pending_action = None;
                self.models.bluetooth.pending_path = None;
                self.models.bluetooth.pending_then_connect = false;
                let (ok, error) = connect_result(result);
                if ok && !connected && !paired {
                    self.models.bluetooth.pending_action = Some("connectDevice".to_string());
                    self.models.bluetooth.pending_path = Some(path.clone());
                    let connect = self.backend.call(
                        APPLET_BLUETOOTH,
                        "connectDevice",
                        &[Value::String(path)],
                    );
                    if action_is_pending(&connect) {
                        self.refresh_open_menu();
                        self.refresh_live_samples();
                        return;
                    }
                    self.models.bluetooth.pending_action = None;
                    self.models.bluetooth.pending_path = None;
                    let (ok, error) = connect_result(connect);
                    if !ok {
                        self.models.bluetooth.menu_error =
                            Some(error.unwrap_or_else(|| "Connection failed".into()));
                    }
                } else if !ok {
                    self.models.bluetooth.menu_error =
                        Some(error.unwrap_or_else(|| "Connection failed".into()));
                }
                self.models.bluetooth.busy_path = None;
                self.models.refresh_bluetooth_menu(&mut self.backend);
            }
            crate::menu::MenuAction::BtForget { path } => {
                if self.models.bluetooth.busy_path.is_some()
                    || self.models.bluetooth.pending_action.is_some()
                {
                    return;
                }
                self.models.bluetooth.pending_action = Some("removeDevice".to_string());
                self.models.bluetooth.pending_path = Some(path.clone());
                self.models.bluetooth.pending_then_connect = false;
                let result =
                    self.backend
                        .call(APPLET_BLUETOOTH, "removeDevice", &[Value::String(path)]);
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.bluetooth.pending_action = None;
                self.models.bluetooth.pending_path = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_bluetooth_menu(&mut self.backend);
                } else {
                    self.models.bluetooth.menu_error =
                        Some(error.unwrap_or_else(|| "Forget failed".into()));
                }
            }
            crate::menu::MenuAction::SgCycle { key } => self.cycle_screengrab_setting(&key),
            crate::menu::MenuAction::SgToggle { key } => self.toggle_screengrab_setting(&key),
            crate::menu::MenuAction::SgReset => self.reset_screengrab_settings(),
            crate::menu::MenuAction::SgEdit { field } => {
                if !self
                    .menus
                    .edit
                    .as_ref()
                    .is_some_and(|edit| edit.field == field)
                {
                    let text = screengrab_field_text(field, &self.typed_config.screengrab);
                    self.menus.edit = Some(crate::menu::MenuEdit::new(field, &text));
                }
            }
            crate::menu::MenuAction::Capture { mode } => {
                let video = self.menus.capture_video || self.models.screengrab.recording;
                let _ = self.run_capture(&mode, video, now, false);
            }
        }
        self.refresh_open_menu();
        self.refresh_live_samples();
    }
    /// Handle one key event while the menu has an active inline text entry.
    pub fn menu_key(&mut self, keysym: u32) -> bool {
        self.menu_key_with(keysym, KeyModifiers::default(), None)
    }
    /// Handle one key event with modifiers and the decoded character text.
    pub fn menu_key_with(
        &mut self,
        keysym: u32,
        modifiers: KeyModifiers,
        utf8: Option<&str>,
    ) -> bool {
        if self.menus.open == Some(MenuKind::Wifi) && self.models.wifi.password_for.is_some() {
            return self.wifi_password_key(keysym, modifiers, utf8);
        }
        if self.menus.open == Some(MenuKind::ScreengrabSettings) && self.menus.edit.is_some() {
            return self.settings_edit_key(keysym, modifiers, utf8);
        }
        false
    }
    pub(super) fn settings_edit_key(
        &mut self,
        keysym: u32,
        modifiers: KeyModifiers,
        utf8: Option<&str>,
    ) -> bool {
        if matches!(keysym, 0xff0d | 0xff8d) {
            self.commit_menu_edit();
            self.sync_open_menu_panel();
            self.refresh_live_samples();
            return true;
        }
        if keysym == 0xff1b {
            self.menus.edit = None;
            self.menus.text_drag = None;
            self.sync_open_menu_panel();
            self.refresh_live_samples();
            return true;
        }
        if let Some(key) = menu_key_from_event(keysym, modifiers, utf8)
            && let Some(edit) = self.menus.edit.as_mut()
        {
            let mut clipboard = tinshell_ui::SystemTextClipboard;
            let changed = edit.buffer.handle_key_with_clipboard(
                &key,
                &ui_modifiers(modifiers),
                &mut clipboard,
            );
            if changed {
                self.refresh_live_samples();
            }
        }
        true
    }
    pub(super) fn commit_menu_edit(&mut self) {
        let Some(edit) = self.menus.edit.clone() else {
            return;
        };
        let text = edit.buffer.text().trim().to_string();
        let (path, value) = match edit.field {
            crate::menu::ScreengrabField::Dir => {
                if text.is_empty() {
                    return;
                }
                ("screengrab.dir", Value::String(text))
            }
            crate::menu::ScreengrabField::NameTemplate => {
                if text.is_empty() {
                    return;
                }
                ("screengrab.nameTemplate", Value::String(text))
            }
            crate::menu::ScreengrabField::JpegQuality => {
                let Some(number) = parse_leading_i64(&text) else {
                    return;
                };
                ("screengrab.jpegQuality", Value::from(number.clamp(1, 100)))
            }
            crate::menu::ScreengrabField::FrameRate => {
                let Some(number) = parse_leading_i64(&text) else {
                    return;
                };
                ("screengrab.framerate", Value::from(number.clamp(1, 240)))
            }
        };
        let _ = self.config.set(path, value);
        self.menus.edit = None;
        self.menus.text_drag = None;
        self.sync_config();
    }
    pub(super) fn wifi_password_key(
        &mut self,
        keysym: u32,
        modifiers: KeyModifiers,
        utf8: Option<&str>,
    ) -> bool {
        if matches!(keysym, 0xff0d | 0xff8d) {
            if let Some(ssid) = self.models.wifi.password_for.clone() {
                self.apply_menu_action(
                    crate::menu::MenuAction::WifiSubmit { ssid },
                    self.current_host_now_ms(),
                );
            }
            return true;
        }
        if keysym == 0xff1b {
            self.models.wifi.password_for = None;
            self.models.wifi.password_buffer.set_text("");
            self.models.wifi.password_visible = false;
            self.menus.text_drag = None;
            self.refresh_live_samples();
            return true;
        }
        if let Some(key) = menu_key_from_event(keysym, modifiers, utf8) {
            let mut clipboard = tinshell_ui::SystemTextClipboard;
            let changed = self.models.wifi.password_buffer.handle_key_with_clipboard(
                &key,
                &ui_modifiers(modifiers),
                &mut clipboard,
            );
            if changed {
                self.refresh_live_samples();
            }
        }
        true
    }
    pub(super) fn toggle_screengrab_setting(&mut self, key: &str) {
        let current = match key {
            "audio" => self.typed_config.screengrab.audio,
            "hwEncode" => self.typed_config.screengrab.hw_encode,
            "cursor" => self.typed_config.screengrab.cursor,
            "notify" => self.typed_config.screengrab.notify,
            "showDock" => self.typed_config.screengrab.show_dock,
            _ => return,
        };
        let _ = key;
        let path = format!("screengrab.{key}");
        let _ = self.config.set(&path, Value::Bool(!current));
        self.sync_config();
    }
    pub(super) fn cycle_screengrab_setting(&mut self, key: &str) {
        let sg = &self.typed_config.screengrab;
        let (path, next) = match key {
            "format" => (
                "screengrab.format",
                if sg.format.eq_ignore_ascii_case("jpg") {
                    "png".to_string()
                } else {
                    "jpg".to_string()
                },
            ),
            "codec" => (
                "screengrab.codec",
                match sg.codec.as_str() {
                    "h264" => "vp9".to_string(),
                    "vp9" => "av1".to_string(),
                    _ => "h264".to_string(),
                },
            ),
            "framerate" => (
                "screengrab.framerate",
                if (sg.framerate - 60.0).abs() < 0.1 {
                    "30".to_string()
                } else if (sg.framerate - 30.0).abs() < 0.1 {
                    "24".to_string()
                } else {
                    "60".to_string()
                },
            ),
            "videoQuality" => (
                "screengrab.videoQuality",
                match sg.video_quality.as_str() {
                    "low" => "medium".to_string(),
                    "medium" => "high".to_string(),
                    _ => "low".to_string(),
                },
            ),
            _ => return,
        };
        let _ = path;
        let _ = next;
        // The settings cycle values are persisted through the config store.
        self.write_screengrab_value(path, &next);
    }
    pub(super) fn write_screengrab_value(&mut self, path: &str, next: &str) {
        let value = match path {
            "screengrab.framerate" => next
                .parse::<f64>()
                .map(Value::from)
                .unwrap_or(Value::from(60.0)),
            _ => Value::String(next.to_string()),
        };
        let _ = self.config.set(path, value);
        self.sync_config();
    }
    pub(super) fn reset_screengrab_settings(&mut self) {
        let defaults = crate::config::defaults();
        let Some(sg) = defaults.get(APPLET_SCREENGRAB).and_then(Value::as_object) else {
            return;
        };
        for (key, value) in sg {
            let _ = self.config.set(&format!("screengrab.{key}"), value.clone());
        }
        self.sync_config();
    }
}

pub(super) fn screengrab_field_text(
    field: crate::menu::ScreengrabField,
    sg: &crate::config::ScreengrabConfig,
) -> String {
    match field {
        crate::menu::ScreengrabField::Dir => sg.dir.clone(),
        crate::menu::ScreengrabField::JpegQuality => {
            format!("{}", sg.jpeg_quality.round() as i64)
        }
        crate::menu::ScreengrabField::FrameRate => format!("{}", sg.framerate.round() as i64),
        crate::menu::ScreengrabField::NameTemplate => sg.name_template.clone(),
    }
}

pub(super) fn parse_leading_i64(text: &str) -> Option<i64> {
    let trimmed = text.trim_start();
    let mut digits = String::new();
    for (index, ch) in trimmed.chars().enumerate() {
        if (index == 0 && matches!(ch, '+' | '-')) || ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            break;
        }
    }
    if digits.is_empty() || digits == "+" || digits == "-" {
        return None;
    }
    digits.parse().ok()
}

pub(super) fn ui_modifiers(modifiers: KeyModifiers) -> UiModifiers {
    UiModifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
    }
}

pub(super) fn menu_key_from_event(
    keysym: u32,
    modifiers: KeyModifiers,
    utf8: Option<&str>,
) -> Option<UiKey> {
    if !modifiers.ctrl
        && !modifiers.alt
        && !modifiers.super_key
        && let Some(text) = utf8
    {
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next())
            && !ch.is_control()
        {
            return Some(UiKey::Character(ch));
        }
    }
    UiKey::from_keysym(keysym)
}
