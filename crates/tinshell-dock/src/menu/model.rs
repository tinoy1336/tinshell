use super::*;
use crate::config::{APPLET_KEYBOARD, IconsConfig, ScreengrabConfig};

fn wifi_glyph(config: &DockConfig, signal: f64) -> String {
    let icons = &config.appearance.icons;
    if signal >= 75.0 {
        icons.menu_wifi_strong.clone()
    } else if signal >= 50.0 {
        icons.menu_wifi_good.clone()
    } else if signal >= 25.0 {
        icons.menu_wifi_fair.clone()
    } else {
        icons.menu_wifi_weak.clone()
    }
}

fn wifi_connected_glyph(config: &DockConfig, signal: f64) -> String {
    let icons = &config.appearance.icons;
    if signal >= 75.0 {
        icons.wifi_connected_strong.clone()
    } else if signal >= 50.0 {
        icons.wifi_connected_good.clone()
    } else if signal >= 25.0 {
        icons.wifi_connected_fair.clone()
    } else {
        icons.wifi_connected_weak.clone()
    }
}

/// Content and hover state for one menu row.
pub(crate) struct MenuRowSpec {
    pub emoji: Option<String>,
    pub text: String,
    pub status: Status,
    pub muted: bool,
    pub active: bool,
    pub action: Option<String>,
    pub status_role: Role,
    pub hovered: bool,
}

pub(crate) fn row_menu(spec: MenuRowSpec) -> Row {
    Row {
        kind: RowKind::Menu {
            emoji: spec.emoji,
            text: spec.text,
            status: spec.status,
            muted: spec.muted,
            active: spec.active,
            action: spec.action,
            status_role: spec.status_role,
        },
        hovered: spec.hovered,
    }
}

/// One Wi-Fi network in the menu view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNet {
    pub ssid: String,
    pub signal: i64,
    pub security: String,
    pub in_use: bool,
}

/// Live Wi-Fi menu view state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiMenuView {
    pub enabled: bool,
    pub connected: bool,
    pub networks: Vec<WifiNet>,
    pub connecting: Option<String>,
    pub password_for: Option<String>,
    pub password_text: String,
    pub password_visible: bool,
    pub password_cursor: usize,
    pub password_focused: bool,
    pub saved: Vec<String>,
    pub error: Option<String>,
    pub scanned: bool,
}

/// One Bluetooth device in the menu view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDevice {
    pub path: String,
    pub name: String,
    pub icon: String,
    pub connected: bool,
    pub paired: bool,
    pub trusted: bool,
}

/// Live Bluetooth menu view state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BluetoothMenuView {
    pub enabled: bool,
    pub discovering: bool,
    pub devices: Vec<BtDevice>,
    pub busy_path: Option<String>,
    pub error: Option<String>,
}

/// Editable fields of the screengrab settings menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreengrabField {
    Dir,
    JpegQuality,
    FrameRate,
    NameTemplate,
}

/// One dock menu text field that can own an active pointer drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuTextTarget {
    Entry(ScreengrabField),
    Password,
}

/// Active pointer selection drag in an editable menu row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuTextDrag {
    pub target: MenuTextTarget,
    pub row: usize,
}

/// Active inline edit in the screengrab settings menu.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuEdit {
    pub field: ScreengrabField,
    pub buffer: TextBuffer,
}

impl MenuEdit {
    pub fn new(field: ScreengrabField, text: &str) -> Self {
        Self {
            field,
            buffer: TextBuffer::with_text(text),
        }
    }
}

/// Action bound to a menu row body or its trailing button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    WifiClick {
        ssid: String,
        security: String,
    },
    WifiDisconnect,
    WifiForget {
        ssid: String,
    },
    WifiSubmit {
        ssid: String,
    },
    WifiCancelPassword,
    WifiTogglePassword,
    BtClick {
        path: String,
        connected: bool,
        paired: bool,
    },
    BtForget {
        path: String,
    },
    SgCycle {
        key: String,
    },
    SgToggle {
        key: String,
    },
    SgReset,
    SgEdit {
        field: ScreengrabField,
    },
    Capture {
        mode: String,
    },
}

/// One row's body and trailing-button bindings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuBinding {
    pub body: Option<MenuAction>,
    pub trailing: Option<MenuAction>,
}

/// Production menu rows and their actions.
pub(crate) struct MenuModel {
    pub(crate) rows: Vec<Row>,
    pub(crate) bindings: Vec<MenuBinding>,
    pub(crate) spinner_angle: f64,
}

impl MenuModel {
    /// Hash only painted row fields; click bindings stay out.
    pub(crate) fn painted_fingerprint(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.rows.len().hash(&mut hasher);
        self.spinner_angle.to_bits().hash(&mut hasher);
        for row in &self.rows {
            row.hovered.hash(&mut hasher);
            hash_row_kind(&mut hasher, &row.kind);
        }
        hasher.finish()
    }
}

fn hash_role<H: Hasher>(hasher: &mut H, role: Role) {
    let tag = match role {
        Role::Text => 0u8,
        Role::Muted => 1u8,
        Role::Accent => 2u8,
        Role::Danger => 3u8,
    };
    tag.hash(hasher);
}

fn hash_status<H: Hasher>(hasher: &mut H, status: &Status) {
    match status {
        Status::None => 0u8.hash(hasher),
        Status::Glyph(text) => {
            1u8.hash(hasher);
            text.hash(hasher);
        }
        Status::Label(text) => {
            2u8.hash(hasher);
            text.hash(hasher);
        }
    }
}

fn hash_row_kind<H: Hasher>(hasher: &mut H, kind: &RowKind) {
    match kind {
        RowKind::Menu {
            emoji,
            text,
            status,
            muted,
            active,
            action,
            status_role,
        } => {
            0u8.hash(hasher);
            emoji.hash(hasher);
            text.hash(hasher);
            hash_status(hasher, status);
            muted.hash(hasher);
            active.hash(hasher);
            action.hash(hasher);
            hash_role(hasher, *status_role);
        }
        RowKind::Info { text, role } => {
            1u8.hash(hasher);
            text.hash(hasher);
            hash_role(hasher, *role);
        }
        RowKind::Spinner => 2u8.hash(hasher),
        RowKind::Entry {
            label,
            label_is_emoji,
            value,
            placeholder,
            hovered,
            focused,
            cursor,
            selection,
        } => {
            3u8.hash(hasher);
            label.hash(hasher);
            label_is_emoji.hash(hasher);
            value.hash(hasher);
            placeholder.hash(hasher);
            hovered.hash(hasher);
            focused.hash(hasher);
            cursor.hash(hasher);
            selection.hash(hasher);
        }
        RowKind::PasswordEntry {
            placeholder,
            eye,
            value,
            focused,
            visible,
            cursor,
            eye_hovered,
        } => {
            4u8.hash(hasher);
            placeholder.hash(hasher);
            eye.hash(hasher);
            value.hash(hasher);
            focused.hash(hasher);
            visible.hash(hasher);
            cursor.hash(hasher);
            eye_hovered.hash(hasher);
        }
    }
}

fn push_menu_row(
    model: &mut MenuModel,
    row: Row,
    body: Option<MenuAction>,
    trailing: Option<MenuAction>,
) {
    model.rows.push(row);
    model.bindings.push(MenuBinding { body, trailing });
}

fn bt_type_glyph(config: &DockConfig, icon: &str) -> String {
    let icons = &config.appearance.icons;
    let lower = icon.to_lowercase();
    if lower.contains(APPLET_KEYBOARD) {
        icons.menu_keyboard.clone()
    } else if lower.contains("mouse") {
        icons.menu_mouse.clone()
    } else if lower.contains("headset") || lower.contains("headphone") {
        icons.menu_headphones.clone()
    } else if lower.contains("audio") || lower.contains("speaker") {
        icons.menu_audio.clone()
    } else if lower.contains("phone") || lower.contains("cellular") {
        icons.menu_phone.clone()
    } else if lower.contains("watch") {
        icons.menu_watch.clone()
    } else {
        icons.menu_bluetooth.clone()
    }
}

/// Build Wi-Fi menu rows and bindings from live state.
#[cfg(test)]
pub(crate) fn wifi_menu_model(
    config: &DockConfig,
    view: &WifiMenuView,
    hovered_row: Option<usize>,
) -> MenuModel {
    wifi_menu_model_at(config, view, hovered_row, 0.0, None)
}

pub(crate) fn wifi_menu_model_at(
    config: &DockConfig,
    view: &WifiMenuView,
    hovered_row: Option<usize>,
    spinner_angle: f64,
    hovered_eye: Option<usize>,
) -> MenuModel {
    let icons = &config.appearance.icons;
    let mut model = MenuModel {
        rows: Vec::new(),
        bindings: Vec::new(),
        spinner_angle,
    };
    if let Some(error) = &view.error {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: error.clone(),
                    role: Role::Danger,
                },
                hovered: false,
            },
            None,
            None,
        );
    }
    if !view.enabled {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: "WiFi is off".into(),
                    role: Role::Muted,
                },
                hovered: false,
            },
            None,
            None,
        );
        return model;
    }
    let current = view.networks.iter().find(|network| network.in_use);
    if view.connected
        && let Some(network) = current
    {
        let index = model.rows.len();
        push_menu_row(
            &mut model,
            row_menu(MenuRowSpec {
                emoji: Some(wifi_connected_glyph(config, network.signal as f64)),
                text: network.ssid.clone(),
                status: Status::Glyph(icons.menu_check.clone()),
                muted: false,
                active: true,
                action: Some(icons.menu_forget.clone()),
                status_role: Role::Accent,
                hovered: hovered_row == Some(index),
            }),
            Some(MenuAction::WifiDisconnect),
            Some(MenuAction::WifiForget {
                ssid: network.ssid.clone(),
            }),
        );
    }
    if view.connected && current.is_none() && view.networks.iter().all(|network| !network.in_use) {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: "Connected".into(),
                    role: Role::Muted,
                },
                hovered: false,
            },
            None,
            None,
        );
    }
    let listed: Vec<&WifiNet> = view
        .networks
        .iter()
        .filter(|network| !network.in_use)
        .collect();
    if listed.is_empty() && !view.connected {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: if view.scanned {
                        "No networks found".into()
                    } else {
                        "Scanning…".into()
                    },
                    role: Role::Muted,
                },
                hovered: false,
            },
            None,
            None,
        );
    }
    push_wifi_network_rows(&mut model, config, view, &listed, hovered_row, hovered_eye);
    model
}

fn push_wifi_network_rows(
    model: &mut MenuModel,
    config: &DockConfig,
    view: &WifiMenuView,
    listed: &[&WifiNet],
    hovered_row: Option<usize>,
    hovered_eye: Option<usize>,
) {
    let icons = &config.appearance.icons;
    let saved_set: std::collections::HashSet<&str> =
        view.saved.iter().map(String::as_str).collect();
    for network in listed {
        let index = model.rows.len();
        let connecting = view.connecting.as_deref() == Some(network.ssid.as_str());
        let emoji = if connecting {
            Some(icons.menu_spinner.clone())
        } else {
            Some(wifi_glyph(config, network.signal as f64))
        };
        let status = if network.security.is_empty() {
            Status::None
        } else {
            Status::Glyph(icons.menu_lock.clone())
        };
        let saved = saved_set.contains(network.ssid.as_str());
        push_menu_row(
            model,
            row_menu(MenuRowSpec {
                emoji,
                text: network.ssid.clone(),
                status,
                muted: false,
                active: false,
                action: saved.then(|| icons.menu_forget.clone()),
                status_role: Role::Muted,
                hovered: hovered_row == Some(index),
            }),
            Some(MenuAction::WifiClick {
                ssid: network.ssid.clone(),
                security: network.security.clone(),
            }),
            saved.then(|| MenuAction::WifiForget {
                ssid: network.ssid.clone(),
            }),
        );
        if view.password_for.as_deref() == Some(network.ssid.as_str()) {
            let index = model.rows.len();
            let eye = if view.password_visible {
                icons.menu_eye.clone()
            } else {
                icons.menu_eye_off.clone()
            };
            push_menu_row(
                model,
                Row {
                    kind: RowKind::PasswordEntry {
                        placeholder: format!("Password for {}", network.ssid),
                        eye,
                        value: view.password_text.clone(),
                        focused: view.password_focused,
                        visible: view.password_visible,
                        cursor: Some(view.password_cursor),
                        eye_hovered: hovered_eye == Some(index),
                    },
                    hovered: hovered_row == Some(index),
                },
                None,
                Some(MenuAction::WifiTogglePassword),
            );
        }
    }
}

/// Build Bluetooth menu rows and bindings from live state.
#[cfg(test)]
pub(crate) fn bluetooth_menu_model(
    config: &DockConfig,
    view: &BluetoothMenuView,
    hovered_row: Option<usize>,
) -> MenuModel {
    bluetooth_menu_model_at(config, view, hovered_row, 0.0)
}

pub(crate) fn bluetooth_menu_model_at(
    config: &DockConfig,
    view: &BluetoothMenuView,
    hovered_row: Option<usize>,
    spinner_angle: f64,
) -> MenuModel {
    let icons = &config.appearance.icons;
    let mut model = MenuModel {
        rows: Vec::new(),
        bindings: Vec::new(),
        spinner_angle,
    };
    if !view.enabled {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: "Bluetooth is off".into(),
                    role: Role::Muted,
                },
                hovered: false,
            },
            None,
            None,
        );
        return model;
    }
    if view.devices.is_empty() {
        if view.discovering {
            push_menu_row(
                &mut model,
                Row {
                    kind: RowKind::Spinner,
                    hovered: false,
                },
                None,
                None,
            );
        } else {
            push_menu_row(
                &mut model,
                Row {
                    kind: RowKind::Info {
                        text: "No devices found".into(),
                        role: Role::Muted,
                    },
                    hovered: false,
                },
                None,
                None,
            );
        }
    }
    for device in &view.devices {
        let index = model.rows.len();
        let busy = view.busy_path.as_deref() == Some(device.path.as_str());
        let status = if busy {
            Status::Glyph(icons.menu_spinner.clone())
        } else if device.connected || device.paired {
            Status::Glyph(icons.menu_check.clone())
        } else {
            Status::None
        };
        let muted = !device.paired && !device.connected && !device.trusted;
        let forget = device.paired || device.trusted || device.connected;
        let role = if device.connected {
            Role::Accent
        } else {
            Role::Muted
        };
        push_menu_row(
            &mut model,
            row_menu(MenuRowSpec {
                emoji: Some(bt_type_glyph(config, &device.icon)),
                text: device.name.clone(),
                status,
                muted,
                active: false,
                action: forget.then(|| icons.menu_forget.clone()),
                status_role: role,
                hovered: hovered_row == Some(index),
            }),
            Some(MenuAction::BtClick {
                path: device.path.clone(),
                connected: device.connected,
                paired: device.paired,
            }),
            forget.then(|| MenuAction::BtForget {
                path: device.path.clone(),
            }),
        );
    }
    if let Some(error) = &view.error {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: error.clone(),
                    role: Role::Danger,
                },
                hovered: false,
            },
            None,
            None,
        );
    }
    model
}

fn screengrab_codec_label(codec: &str) -> String {
    match codec {
        "vp9" => "VP9 (.webm)".to_string(),
        "av1" => "AV1 (.mp4)".to_string(),
        _ => "H.264 (.mp4)".to_string(),
    }
}

fn screengrab_quality_label(quality: &str) -> String {
    let mut chars = quality.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn screengrab_on_off(value: bool) -> String {
    if value { "On" } else { "Off" }.to_string()
}

fn screengrab_entry_row(
    edit: Option<&MenuEdit>,
    label: &str,
    label_is_emoji: bool,
    field: ScreengrabField,
    value: String,
    placeholder: &str,
) -> (RowKind, Option<MenuAction>) {
    let (value, focused, cursor, selection) = match edit.filter(|edit| edit.field == field) {
        Some(edit) => (
            edit.buffer.text().to_string(),
            true,
            Some(edit.buffer.cursor()),
            edit.buffer.selection(),
        ),
        None => (value, false, None, None),
    };
    (
        RowKind::Entry {
            label: label.to_string(),
            label_is_emoji,
            value,
            placeholder: Some(placeholder.to_string()),
            hovered: false,
            focused,
            cursor,
            selection,
        },
        Some(MenuAction::SgEdit { field }),
    )
}

/// Build screengrab settings rows and bindings from live config.
pub(crate) fn screengrab_settings_model(
    config: &DockConfig,
    hovered_row: Option<usize>,
    edit: Option<&MenuEdit>,
) -> MenuModel {
    let mut model = MenuModel {
        rows: Vec::new(),
        bindings: Vec::new(),
        spinner_angle: 0.0,
    };
    push_screengrab_storage_rows(
        &mut model,
        hovered_row,
        edit,
        &config.appearance.icons,
        &config.screengrab,
    );
    push_screengrab_video_rows(&mut model, hovered_row, edit, &config.screengrab);
    push_screengrab_behavior_rows(&mut model, hovered_row, edit, &config.screengrab);
    model
}

fn push_screengrab_storage_rows(
    model: &mut MenuModel,
    hovered_row: Option<usize>,
    edit: Option<&MenuEdit>,
    icons: &IconsConfig,
    sg: &ScreengrabConfig,
) {
    push_screengrab_entry(
        model,
        hovered_row,
        &screengrab_entry_row(
            edit,
            &icons.screengrab_storage,
            true,
            ScreengrabField::Dir,
            sg.dir.clone(),
            "~/Pictures/ScreenCaptures",
        ),
    );
    push_screengrab_cycle(
        model,
        hovered_row,
        "Still format",
        sg.format.to_uppercase(),
        "format",
    );
    if sg.format.eq_ignore_ascii_case("jpg") || sg.format.eq_ignore_ascii_case("jpeg") {
        push_screengrab_entry(
            model,
            hovered_row,
            &screengrab_entry_row(
                edit,
                "JPEG quality",
                false,
                ScreengrabField::JpegQuality,
                format!("{}", sg.jpeg_quality.round() as i64),
                "1-100",
            ),
        );
    }
}

fn push_screengrab_video_rows(
    model: &mut MenuModel,
    hovered_row: Option<usize>,
    edit: Option<&MenuEdit>,
    sg: &ScreengrabConfig,
) {
    push_screengrab_cycle(
        model,
        hovered_row,
        "Video codec",
        screengrab_codec_label(&sg.codec),
        "codec",
    );
    push_screengrab_entry(
        model,
        hovered_row,
        &screengrab_entry_row(
            edit,
            "Frame rate",
            false,
            ScreengrabField::FrameRate,
            format!("{}", sg.framerate.round() as i64),
            "fps",
        ),
    );
    push_screengrab_cycle(
        model,
        hovered_row,
        "Video quality",
        screengrab_quality_label(&sg.video_quality),
        "videoQuality",
    );
    push_screengrab_toggle(
        model,
        hovered_row,
        "Record audio",
        screengrab_on_off(sg.audio),
        "audio",
    );
    push_screengrab_toggle(
        model,
        hovered_row,
        "Hardware encode (VAAPI)",
        screengrab_on_off(sg.hw_encode),
        "hwEncode",
    );
    push_menu_info(
        model,
        "H.264/VP9/AV1 encode on the AMD iGPU; CPU fallback if the device fails",
    );
}

fn push_screengrab_behavior_rows(
    model: &mut MenuModel,
    hovered_row: Option<usize>,
    edit: Option<&MenuEdit>,
    sg: &ScreengrabConfig,
) {
    push_screengrab_entry(
        model,
        hovered_row,
        &screengrab_entry_row(
            edit,
            "Filename",
            false,
            ScreengrabField::NameTemplate,
            sg.name_template.clone(),
            "capture-%Y%m%d-%H%M%S",
        ),
    );
    push_menu_info(model, "Example: capture-20260101-120000.png");
    push_screengrab_toggle(
        model,
        hovered_row,
        "Capture cursor (stills)",
        screengrab_on_off(sg.cursor),
        "cursor",
    );
    push_menu_info(
        model,
        "Cursor is stills-only — wf-recorder 0.6 has no cursor capture",
    );
    push_screengrab_toggle(
        model,
        hovered_row,
        "Notify on capture",
        screengrab_on_off(sg.notify),
        "notify",
    );
    push_screengrab_toggle(
        model,
        hovered_row,
        "Show dock",
        screengrab_on_off(sg.show_dock),
        "showDock",
    );
    let index = model.rows.len();
    push_menu_row(
        model,
        row_menu(MenuRowSpec {
            emoji: None,
            text: "Reset to defaults".to_string(),
            status: Status::None,
            muted: false,
            active: false,
            action: None,
            status_role: Role::Danger,
            hovered: hovered_row == Some(index),
        }),
        Some(MenuAction::SgReset),
        None,
    );
}

fn push_screengrab_entry(
    model: &mut MenuModel,
    hovered_row: Option<usize>,
    entry: &(RowKind, Option<MenuAction>),
) {
    let index = model.rows.len();
    let (kind, action) = entry.clone();
    push_menu_row(
        model,
        Row {
            kind,
            hovered: hovered_row == Some(index),
        },
        action,
        None,
    );
}

fn push_screengrab_cycle(
    model: &mut MenuModel,
    hovered_row: Option<usize>,
    label: &str,
    status: String,
    key: &str,
) {
    let index = model.rows.len();
    push_menu_row(
        model,
        row_menu(MenuRowSpec {
            emoji: None,
            text: label.to_string(),
            status: Status::Label(status),
            muted: false,
            active: false,
            action: None,
            status_role: Role::Muted,
            hovered: hovered_row == Some(index),
        }),
        Some(MenuAction::SgCycle { key: key.into() }),
        None,
    );
}

fn push_screengrab_toggle(
    model: &mut MenuModel,
    hovered_row: Option<usize>,
    label: &str,
    status: String,
    key: &str,
) {
    let index = model.rows.len();
    push_menu_row(
        model,
        row_menu(MenuRowSpec {
            emoji: None,
            text: label.to_string(),
            status: Status::Label(status),
            muted: false,
            active: false,
            action: None,
            status_role: Role::Muted,
            hovered: hovered_row == Some(index),
        }),
        Some(MenuAction::SgToggle { key: key.into() }),
        None,
    );
}

fn push_menu_info(model: &mut MenuModel, text: &str) {
    push_menu_row(
        model,
        Row {
            kind: RowKind::Info {
                text: text.into(),
                role: Role::Muted,
            },
            hovered: false,
        },
        None,
        None,
    );
}
