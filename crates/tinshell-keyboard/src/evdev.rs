//! XKB keysym names to evdev keycodes for the ydotool backend.

/// One evdev keycode and whether left shift is held around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySpec {
    pub code: u32,
    pub shift: bool,
}

const SHIFT_CODE: u32 = 42;

const PUNCT: &[(&str, u32)] = &[
    ("minus", 12),
    ("equal", 13),
    ("bracketleft", 26),
    ("bracketright", 27),
    ("semicolon", 39),
    ("apostrophe", 40),
    ("grave", 96),
    ("backslash", 43),
    ("comma", 51),
    ("period", 52),
    ("slash", 53),
    ("space", 57),
    ("Tab", 15),
    ("Return", 28),
    ("BackSpace", 14),
    ("Escape", 1),
];

const PUNCT_SHIFT: &[(&str, u32)] = &[
    ("exclam", 2),
    ("at", 3),
    ("numbersign", 4),
    ("dollar", 5),
    ("percent", 6),
    ("asciicircum", 7),
    ("ampersand", 8),
    ("asterisk", 9),
    ("parenleft", 10),
    ("parenright", 11),
    ("underscore", 12),
    ("plus", 13),
    ("braceleft", 26),
    ("braceright", 27),
    ("bar", 43),
    ("colon", 39),
    ("quotedbl", 40),
    ("less", 51),
    ("greater", 52),
    ("question", 53),
    ("asciitilde", 96),
];

fn letter_code(letter: char) -> Option<u32> {
    match letter {
        'a' => Some(30),
        'b' => Some(48),
        'c' => Some(46),
        'd' => Some(32),
        'e' => Some(18),
        'f' => Some(33),
        'g' => Some(34),
        'h' => Some(35),
        'i' => Some(23),
        'j' => Some(36),
        'k' => Some(37),
        'l' => Some(38),
        'm' => Some(50),
        'n' => Some(49),
        'o' => Some(24),
        'p' => Some(25),
        'q' => Some(16),
        'r' => Some(19),
        's' => Some(31),
        't' => Some(20),
        'u' => Some(22),
        'v' => Some(47),
        'w' => Some(17),
        'x' => Some(45),
        'y' => Some(21),
        'z' => Some(44),
        _ => None,
    }
}

fn digit_code(digit: char) -> Option<u32> {
    match digit {
        '1' => Some(2),
        '2' => Some(3),
        '3' => Some(4),
        '4' => Some(5),
        '5' => Some(6),
        '6' => Some(7),
        '7' => Some(8),
        '8' => Some(9),
        '9' => Some(10),
        '0' => Some(11),
        _ => None,
    }
}

/// Resolve an XKB keysym name to an evdev key spec.
pub fn keysym_to_evdev(keysym: &str) -> Option<KeySpec> {
    let mut chars = keysym.chars();
    if let (Some(first), None) = (chars.next(), chars.next()) {
        if first.is_ascii_lowercase()
            && let Some(code) = letter_code(first)
        {
            return Some(KeySpec { code, shift: false });
        }
        if first.is_ascii_uppercase()
            && let Some(code) = letter_code(first.to_ascii_lowercase())
        {
            return Some(KeySpec { code, shift: true });
        }
        if let Some(code) = digit_code(first) {
            return Some(KeySpec { code, shift: false });
        }
    }
    if let Some((_, code)) = PUNCT.iter().find(|(name, _)| *name == keysym) {
        return Some(KeySpec {
            code: *code,
            shift: false,
        });
    }
    if let Some((_, code)) = PUNCT_SHIFT.iter().find(|(name, _)| *name == keysym) {
        return Some(KeySpec {
            code: *code,
            shift: true,
        });
    }
    None
}

/// Build the ydotool argv for one press and release pair.
pub fn key_argv(spec: &KeySpec) -> Vec<String> {
    let mut argv = vec!["ydotool".to_string(), "key".to_string()];
    if spec.shift {
        argv.push(format!("{SHIFT_CODE}:1"));
        argv.push(format!("{}:1", spec.code));
        argv.push(format!("{}:0", spec.code));
        argv.push(format!("{SHIFT_CODE}:0"));
    } else {
        argv.push(format!("{}:1", spec.code));
        argv.push(format!("{}:0", spec.code));
    }
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_punctuation_map_to_evdev_codes() {
        assert_eq!(
            keysym_to_evdev("a"),
            Some(KeySpec {
                code: 30,
                shift: false
            })
        );
        assert_eq!(
            keysym_to_evdev("z"),
            Some(KeySpec {
                code: 44,
                shift: false
            })
        );
        assert_eq!(
            keysym_to_evdev("A"),
            Some(KeySpec {
                code: 30,
                shift: true
            })
        );
        assert_eq!(
            keysym_to_evdev("1"),
            Some(KeySpec {
                code: 2,
                shift: false
            })
        );
        assert_eq!(
            keysym_to_evdev("space"),
            Some(KeySpec {
                code: 57,
                shift: false
            })
        );
        assert_eq!(
            keysym_to_evdev("BackSpace"),
            Some(KeySpec {
                code: 14,
                shift: false
            })
        );
        assert_eq!(
            keysym_to_evdev("question"),
            Some(KeySpec {
                code: 53,
                shift: true
            })
        );
    }

    #[test]
    fn unmapped_modifiers_and_unknown_names_return_none() {
        assert_eq!(keysym_to_evdev("Control_L"), None);
        assert_eq!(keysym_to_evdev("Alt_R"), None);
        assert_eq!(keysym_to_evdev("Super_L"), None);
        assert_eq!(keysym_to_evdev("None"), None);
        assert_eq!(keysym_to_evdev(""), None);
        assert_eq!(keysym_to_evdev("ab"), None);
    }

    #[test]
    fn argv_holds_shift_only_for_shifted_keys() {
        let plain = keysym_to_evdev("a").unwrap();
        assert_eq!(
            key_argv(&plain),
            vec!["ydotool", "key", "30:1", "30:0"]
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        );
        let shifted = keysym_to_evdev("exclam").unwrap();
        assert_eq!(
            key_argv(&shifted),
            vec!["ydotool", "key", "42:1", "2:1", "2:0", "42:0"]
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        );
    }
}
