use super::*;
use crate::config::APPLET_KEYBOARD;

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

#[allow(clippy::too_many_arguments)]
pub(crate) fn row_menu(
    emoji: Option<String>,
    text: &str,
    status: Status,
    muted: bool,
    active: bool,
    action: Option<String>,
    status_role: Role,
    hovered: bool,
) -> Row {
    Row {
        kind: RowKind::Menu {
            emoji,
            text: text.to_string(),
            status,
            muted,
            active,
            action,
            status_role,
        },
        hovered,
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
            row_menu(
                Some(wifi_connected_glyph(config, network.signal as f64)),
                &network.ssid,
                Status::Glyph(icons.menu_check.clone()),
                false,
                true,
                Some(icons.menu_forget.clone()),
                Role::Accent,
                hovered_row == Some(index),
            ),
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
        let saved = view.saved.contains(&network.ssid);
        push_menu_row(
            &mut model,
            row_menu(
                emoji,
                &network.ssid,
                status,
                false,
                false,
                saved.then(|| icons.menu_forget.clone()),
                Role::Muted,
                hovered_row == Some(index),
            ),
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
                &mut model,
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
    model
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
            row_menu(
                Some(bt_type_glyph(config, &device.icon)),
                &device.name,
                status,
                muted,
                false,
                forget.then(|| icons.menu_forget.clone()),
                role,
                hovered_row == Some(index),
            ),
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

/// Build screengrab settings rows and bindings from live config.
pub(crate) fn screengrab_settings_model(
    config: &DockConfig,
    hovered_row: Option<usize>,
    edit: Option<&MenuEdit>,
) -> MenuModel {
    let icons = &config.appearance.icons;
    let sg = &config.screengrab;
    let mut model = MenuModel {
        rows: Vec::new(),
        bindings: Vec::new(),
        spinner_angle: 0.0,
    };
    let on_off = |value: bool| if value { "On" } else { "Off" }.to_string();
    let entry_row = |label: &str,
                     label_is_emoji: bool,
                     field: ScreengrabField,
                     value: String,
                     placeholder: &str|
     -> (RowKind, Option<MenuAction>) {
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
    };
    let index = model.rows.len();
    let (kind, action) = entry_row(
        &icons.screengrab_storage,
        true,
        ScreengrabField::Dir,
        sg.dir.clone(),
        "~/Pictures/ScreenCaptures",
    );
    push_menu_row(
        &mut model,
        Row {
            kind,
            hovered: hovered_row == Some(index),
        },
        action,
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Still format",
            Status::Label(sg.format.to_uppercase()),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgCycle {
            key: "format".into(),
        }),
        None,
    );
    if sg.format.eq_ignore_ascii_case("jpg") || sg.format.eq_ignore_ascii_case("jpeg") {
        let index = model.rows.len();
        let (kind, action) = entry_row(
            "JPEG quality",
            false,
            ScreengrabField::JpegQuality,
            format!("{}", sg.jpeg_quality.round() as i64),
            "1-100",
        );
        push_menu_row(
            &mut model,
            Row {
                kind,
                hovered: hovered_row == Some(index),
            },
            action,
            None,
        );
    }
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Video codec",
            Status::Label(screengrab_codec_label(&sg.codec)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgCycle {
            key: "codec".into(),
        }),
        None,
    );
    let index = model.rows.len();
    let (kind, action) = entry_row(
        "Frame rate",
        false,
        ScreengrabField::FrameRate,
        format!("{}", sg.framerate.round() as i64),
        "fps",
    );
    push_menu_row(
        &mut model,
        Row {
            kind,
            hovered: hovered_row == Some(index),
        },
        action,
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Video quality",
            Status::Label(screengrab_quality_label(&sg.video_quality)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgCycle {
            key: "videoQuality".into(),
        }),
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Record audio",
            Status::Label(on_off(sg.audio)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "audio".into(),
        }),
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Hardware encode (VAAPI)",
            Status::Label(on_off(sg.hw_encode)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "hwEncode".into(),
        }),
        None,
    );
    push_menu_row(
        &mut model,
        Row {
            kind: RowKind::Info {
                text: "H.264/VP9/AV1 encode on the AMD iGPU; CPU fallback if the device fails"
                    .into(),
                role: Role::Muted,
            },
            hovered: false,
        },
        None,
        None,
    );
    let index = model.rows.len();
    let (kind, action) = entry_row(
        "Filename",
        false,
        ScreengrabField::NameTemplate,
        sg.name_template.clone(),
        "capture-%Y%m%d-%H%M%S",
    );
    push_menu_row(
        &mut model,
        Row {
            kind,
            hovered: hovered_row == Some(index),
        },
        action,
        None,
    );
    push_menu_row(
        &mut model,
        Row {
            kind: RowKind::Info {
                text: "Example: capture-20260101-120000.png".into(),
                role: Role::Muted,
            },
            hovered: false,
        },
        None,
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Capture cursor (stills)",
            Status::Label(on_off(sg.cursor)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "cursor".into(),
        }),
        None,
    );
    push_menu_row(
        &mut model,
        Row {
            kind: RowKind::Info {
                text: "Cursor is stills-only — wf-recorder 0.6 has no cursor capture".into(),
                role: Role::Muted,
            },
            hovered: false,
        },
        None,
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Notify on capture",
            Status::Label(on_off(sg.notify)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "notify".into(),
        }),
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Show dock",
            Status::Label(on_off(sg.show_dock)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "showDock".into(),
        }),
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Reset to defaults",
            Status::None,
            false,
            false,
            None,
            Role::Danger,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgReset),
        None,
    );
    model
}
