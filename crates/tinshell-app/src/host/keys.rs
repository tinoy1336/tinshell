use super::*;

pub(super) const KEY_REPEAT_MAX_CATCHUP: usize = 8;

pub(super) struct ActiveKeyRepeat {
    pub(super) window: WindowId,
    pub(super) keycode: u32,
    pub(super) keysym: Option<u32>,
    pub(super) utf8: Option<String>,
    pub(super) next_due: Instant,
}

pub(super) struct KeyRepeat {
    pub(super) rate: i32,
    pub(super) delay: i32,
    pub(super) active: Option<ActiveKeyRepeat>,
}

impl Default for KeyRepeat {
    fn default() -> Self {
        Self {
            rate: 0,
            delay: 600,
            active: None,
        }
    }
}

pub(super) struct RepeatKeyEvent {
    pub(super) window: WindowId,
    pub(super) keycode: u32,
    pub(super) keysym: Option<u32>,
    pub(super) utf8: Option<String>,
}

impl KeyRepeat {
    pub(super) fn set_info(&mut self, rate: i32, delay: i32, now: Instant) {
        self.rate = rate.max(0);
        self.delay = delay.max(1);
        if self.rate == 0 {
            self.active = None;
        } else if let Some(active) = &mut self.active {
            active.next_due = now + Duration::from_millis(self.delay as u64);
        }
    }

    pub(super) fn press(
        &mut self,
        window: WindowId,
        keycode: u32,
        keysym: Option<u32>,
        utf8: Option<String>,
        now: Instant,
    ) {
        self.active = None;
        if self.rate <= 0 {
            return;
        }
        let repeatable = match keysym {
            Some(sym) => is_repeatable_keysym(sym),
            None => utf8
                .as_deref()
                .and_then(|text| text.chars().next())
                .is_some_and(|ch| !ch.is_control()),
        };
        if !repeatable {
            return;
        }
        self.active = Some(ActiveKeyRepeat {
            window,
            keycode,
            keysym,
            utf8,
            next_due: now + Duration::from_millis(self.delay as u64),
        });
    }

    pub(super) fn release(&mut self, keycode: u32) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.keycode == keycode)
        {
            self.active = None;
        }
    }

    pub(super) fn focus_lost(&mut self) {
        self.active = None;
    }

    pub(super) fn next_due(&self) -> Option<Instant> {
        self.active.as_ref().map(|active| active.next_due)
    }

    pub(super) fn active_window(&self) -> Option<WindowId> {
        self.active.as_ref().map(|active| active.window)
    }

    pub(super) fn take_due(&mut self, now: Instant) -> Vec<RepeatKeyEvent> {
        let Some(active) = self.active.as_mut() else {
            return Vec::new();
        };
        let period = Duration::from_secs_f64(1.0 / f64::from(self.rate.max(1)));
        let mut events = Vec::new();
        while active.next_due <= now && events.len() < KEY_REPEAT_MAX_CATCHUP {
            events.push(RepeatKeyEvent {
                window: active.window,
                keycode: active.keycode,
                keysym: active.keysym,
                utf8: active.utf8.clone(),
            });
            active.next_due += period;
        }
        if active.next_due <= now {
            active.next_due = now + period;
        }
        events
    }
}

pub(super) fn is_repeatable_keysym(keysym: u32) -> bool {
    !matches!(keysym, 0xff1b | 0xff09 | 0xfe20)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct CursorShapeState {
    pub(super) desired: CursorRole,
    pub(super) applied: Option<CursorRole>,
    pub(super) enter_serial: Option<u32>,
}

impl CursorShapeState {
    pub(super) fn enter(&mut self, serial: u32) {
        self.enter_serial = Some(serial);
        // Another client can change the compositor cursor before this enter.
        self.applied = None;
    }

    pub(super) fn reset(&mut self) {
        self.desired = CursorRole::Default;
        self.applied = None;
        self.enter_serial = None;
    }

    pub(super) fn request(&mut self, role: CursorRole) -> Option<(u32, CursorRole)> {
        self.desired = role;
        if self.applied == Some(role) {
            return None;
        }
        let serial = self.enter_serial?;
        self.applied = Some(role);
        Some((serial, role))
    }
}

pub(super) fn cursor_shape_for(role: CursorRole) -> wp_cursor_shape_device_v1::Shape {
    use wp_cursor_shape_device_v1::Shape;
    match role {
        CursorRole::Default => Shape::Default,
        CursorRole::Pointer => Shape::Pointer,
        CursorRole::Text => Shape::Text,
        CursorRole::EwResize => Shape::EwResize,
        CursorRole::NsResize => Shape::NsResize,
        CursorRole::Grab => Shape::Grab,
        CursorRole::Grabbing => Shape::Grabbing,
    }
}

pub(super) fn is_modifier_keysym(keysym: u32) -> bool {
    use xkbcommon::xkb::keysyms::{
        KEY_Alt_L, KEY_Alt_R, KEY_Caps_Lock, KEY_Control_L, KEY_Control_R, KEY_Hyper_L,
        KEY_Hyper_R, KEY_ISO_Group_Latch, KEY_ISO_Group_Lock, KEY_ISO_Level2_Latch,
        KEY_ISO_Level3_Latch, KEY_ISO_Level3_Lock, KEY_ISO_Level3_Shift, KEY_ISO_Level5_Latch,
        KEY_ISO_Level5_Lock, KEY_ISO_Level5_Shift, KEY_Meta_L, KEY_Meta_R, KEY_Mode_switch,
        KEY_Num_Lock, KEY_Shift_L, KEY_Shift_Lock, KEY_Shift_R, KEY_Super_L, KEY_Super_R,
    };
    [
        KEY_Shift_L,
        KEY_Shift_R,
        KEY_Control_L,
        KEY_Control_R,
        KEY_Caps_Lock,
        KEY_Shift_Lock,
        KEY_Meta_L,
        KEY_Meta_R,
        KEY_Alt_L,
        KEY_Alt_R,
        KEY_Super_L,
        KEY_Super_R,
        KEY_Hyper_L,
        KEY_Hyper_R,
        KEY_Mode_switch,
        KEY_Num_Lock,
        KEY_ISO_Level2_Latch,
        KEY_ISO_Level3_Shift,
        KEY_ISO_Level3_Latch,
        KEY_ISO_Level3_Lock,
        KEY_ISO_Level5_Shift,
        KEY_ISO_Level5_Latch,
        KEY_ISO_Level5_Lock,
        KEY_ISO_Group_Latch,
        KEY_ISO_Group_Lock,
    ]
    .contains(&keysym)
}

pub(super) fn key_event_data(keysym: u32, text: String) -> (Option<u32>, Option<String>) {
    if keysym == 0 || is_modifier_keysym(keysym) {
        return (None, None);
    }
    (Some(keysym), (!text.is_empty()).then_some(text))
}

pub(super) fn xkb_key_event(
    xkb_state: &mut XkbState,
    key: u32,
    pressed: bool,
) -> (Option<u32>, Option<String>) {
    let code = xkb::Keycode::new(key.saturating_add(8));
    let sym = xkb_state.key_get_one_sym(code);
    let text = xkb_state.key_get_utf8(code);
    let direction = if pressed {
        KeyDirection::Down
    } else {
        KeyDirection::Up
    };
    xkb_state.update_key(code, direction);
    key_event_data(u32::from(sym), text)
}

pub(super) fn keyboard_modifiers(state: &XkbState) -> KeyModifiers {
    let effective = xkb::STATE_MODS_EFFECTIVE;
    KeyModifiers {
        shift: state.mod_name_is_active(xkb::MOD_NAME_SHIFT, effective),
        ctrl: state.mod_name_is_active(xkb::MOD_NAME_CTRL, effective),
        alt: state.mod_name_is_active(xkb::MOD_NAME_ALT, effective),
        super_key: state.mod_name_is_active(xkb::MOD_NAME_LOGO, effective),
        caps_lock: state.mod_name_is_active(xkb::MOD_NAME_CAPS, effective),
        num_lock: state.mod_name_is_active(xkb::MOD_NAME_NUM, effective),
    }
}

pub(super) fn modifier_masks(depressed: u32, latched: u32, locked: u32) -> KeyModifiers {
    let mask = depressed | latched | locked;
    KeyModifiers {
        shift: mask & 0x01 != 0,
        caps_lock: mask & 0x02 != 0,
        ctrl: mask & 0x04 != 0,
        alt: mask & 0x08 != 0,
        num_lock: mask & 0x10 != 0,
        super_key: mask & 0x40 != 0,
    }
}

pub(super) fn read_keymap_bytes(mut file: File, size: u32) -> std::io::Result<Vec<u8>> {
    // The compositor leaves the keymap fd offset at EOF, so rewind before read.
    file.seek(SeekFrom::Start(0))?;
    let limit = if size == 0 { u64::MAX } else { u64::from(size) };
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(super) fn update_keymap(
    shared: &mut HostShared,
    format: u32,
    fd: std::os::fd::OwnedFd,
    size: u32,
) {
    if format != 1 {
        return;
    }
    let Ok(bytes) = read_keymap_bytes(File::from(fd), size) else {
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_end_matches('\0');
    let context = shared
        .xkb_context
        .get_or_insert_with(|| XkbContext::new(xkb::CONTEXT_NO_FLAGS));
    if let Some(keymap) = Keymap::new_from_string(
        context,
        text.to_string(),
        KEYMAP_FORMAT_TEXT_V1,
        KEYMAP_COMPILE_NO_FLAGS,
    ) {
        shared.xkb_state = Some(XkbState::new(&keymap));
        shared.key_repeat.focus_lost();
    }
}

pub(crate) fn has_active_key_repeat(shared: &HostShared) -> bool {
    shared.key_repeat.active.is_some()
}

pub(crate) fn key_repeat_wait(shared: &HostShared, now: Instant) -> Option<Duration> {
    shared
        .key_repeat
        .next_due()
        .map(|due| due.saturating_duration_since(now))
}

pub(crate) fn emit_due_key_repeats(
    events: &mut Vec<RuntimeEvent>,
    shared: &mut HostShared,
    now: Instant,
) {
    if shared.key_repeat.active_window() != shared.keyboard_focus {
        shared.key_repeat.focus_lost();
        return;
    }
    let modifiers = shared.modifiers;
    for repeat in shared.key_repeat.take_due(now) {
        events.push(RuntimeEvent::Window(WindowEvent::Key {
            window: repeat.window,
            keycode: repeat.keycode,
            keysym: repeat.keysym,
            utf8: repeat.utf8,
            pressed: true,
            modifiers,
        }));
    }
}

#[cfg(test)]
pub(crate) fn arm_test_repeat(
    shared: &mut HostShared,
    window: WindowId,
    keycode: u32,
    keysym: u32,
    rate: i32,
    delay: i32,
    now: Instant,
) {
    shared.keyboard_focus = Some(window);
    shared.key_repeat.set_info(rate, delay, now);
    shared
        .key_repeat
        .press(window, keycode, Some(keysym), None, now);
}
