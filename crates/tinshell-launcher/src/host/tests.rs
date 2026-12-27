use super::*;

#[test]
fn keysym_and_utf8_mapping_handles_named_and_printable_keys() {
    assert_eq!(map_window_key(Some(0xff0d), Some("\r")), Some(Key::Enter));
    assert_eq!(map_window_key(Some(0xff1b), None), Some(Key::Escape));
    assert_eq!(map_window_key(Some(0xff51), None), Some(Key::Left));
    assert_eq!(
        map_window_key(Some(u32::from('a')), Some("é")),
        Some(Key::Character('é'))
    );
    assert_eq!(map_window_key(None, Some("\t")), Some(Key::Tab));
    assert_eq!(map_window_key(None, Some("\u{7f}")), Some(Key::Backspace));
    assert_eq!(map_window_key(None, Some("ab")), Some(Key::Character('a')));
    assert_eq!(map_window_key(None, None), None);
}
