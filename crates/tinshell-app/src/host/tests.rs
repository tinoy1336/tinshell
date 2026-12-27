use super::*;

#[test]
fn shm_file_is_readable_by_the_compositor() {
    use std::io::{Seek, SeekFrom};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let path =
        std::env::temp_dir().join(format!("v2-shm-test-{}-{}.buf", std::process::id(), serial));
    let bytes = vec![0x5au8; 16 * 4 * 4];
    let mut file = create_shm_file(&path, &bytes).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    file.seek(SeekFrom::Start(0)).unwrap();
    let mut readback = Vec::new();
    file.read_to_end(&mut readback).unwrap();
    assert_eq!(readback, bytes);
    let _ = fs::remove_file(&path);
}

#[test]
fn shm_mapping_writes_shared_file_bytes() {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "v2-shm-map-test-{}-{}.buf",
        std::process::id(),
        serial
    ));
    let bytes = vec![0x33u8; 32 * 4 * 8];
    let file = open_shm_file(&path).unwrap();
    file.set_len(bytes.len() as u64).unwrap();
    let mut mapping = ShmMapping::map(&file, bytes.len()).unwrap();
    let mut frame = vec![0u8; bytes.len()];
    frame[..bytes.len()].copy_from_slice(&bytes);
    mapping.write(&frame).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    drop(mapping);
    drop(file);
    let _ = fs::remove_file(&path);
}

#[test]
fn shm_write_signature_matches_hash_and_writes_bytes() {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "v2-shm-sig-test-{}-{}.buf",
        std::process::id(),
        serial
    ));
    let mut frame = Vec::with_capacity(32 * 4 * 8 + 5);
    for index in 0..(32 * 4 * 8 + 5) {
        frame.push((index as u8).wrapping_mul(29).wrapping_add(7));
    }
    let file = open_shm_file(&path).unwrap();
    file.set_len(frame.len() as u64).unwrap();
    let mut mapping = ShmMapping::map(&file, frame.len()).unwrap();
    let fused = mapping.write_signature(&frame, 32, 4).unwrap();
    assert_eq!(fused, frame_signature(32, 4, &frame));
    assert_eq!(fs::read(&path).unwrap(), frame);
    drop(mapping);
    drop(file);
    let _ = fs::remove_file(&path);
}

#[test]
fn frame_signature_tracks_content_and_dimensions() {
    let frame = vec![0x11u8; 64 * 4 * 4];
    let mut changed = frame.clone();
    changed[17] = 0x22;
    let base = frame_signature(64, 4, &frame);
    assert_eq!(base, frame_signature(64, 4, &frame));
    assert_ne!(base.hash, frame_signature(64, 4, &changed).hash);
    assert_ne!(base, frame_signature(65, 4, &frame));
    assert_ne!(
        frame_signature(1, 1, &[1, 2, 3, 4, 5, 6, 7]).hash,
        frame_signature(1, 1, &[1, 2, 3, 4, 5, 6, 8]).hash
    );
}

#[test]
fn xdg_configure_uses_compositor_size_after_initial_pin() {
    let rules = tinshell_window::WindowSizeRules::pinned(250, 250);
    assert_eq!(resolve_xdg_size(&rules, None, (0, 0)), (250, 250));
    assert_eq!(resolve_xdg_size(&rules, Some((0, 0)), (0, 0)), (250, 250));
    assert_eq!(
        resolve_xdg_size(&rules, Some((640, 480)), (250, 250)),
        (640, 480)
    );
    assert_eq!(
        resolve_xdg_size(&rules, Some((320, 180)), (640, 480)),
        (320, 180)
    );
}

#[test]
fn host_error_display_names_missing_window() {
    let error = HostError::UnknownWindow(WindowId(7));
    assert!(error.to_string().contains("7"));
}

#[test]
fn batched_axis_frames_preserve_protocol_spacing_and_reset_on_gaps() {
    let mut host = HostShared::default();
    assert_eq!(host.map_axis_timestamp(10_000, 5_000), 5_000);
    assert_eq!(host.map_axis_timestamp(10_008, 5_000), 5_008);
    assert_eq!(host.map_axis_timestamp(10_016, 5_000), 5_016);
    assert_eq!(
        host.map_axis_timestamp(10_016, 5_100),
        5_100,
        "frozen protocol time falls back to the runtime clock"
    );
    host.axis_clock_anchor = None;
    host.axis_last_mapped_ms = None;
    assert_eq!(host.map_axis_timestamp(20_000, 9_000), 9_000);
    assert_eq!(host.map_axis_timestamp(30_000, 12_000), 12_000);
    host.reset_axis_frame();
    assert_eq!(host.axis_source, AxisSource::Unknown);
    assert!(host.axis_clock_anchor.is_none());
    assert!(host.axis_last_mapped_ms.is_none());
}

#[test]
fn axis_frames_emit_incremental_touchpad_deltas_then_split_stop() {
    let mut host = HostShared::default();
    host.axis_source = AxisSource::Finger;
    for index in 0..5u64 {
        host.axis_time_ms = Some(1_000 + index as u32 * 16);
        host.axis_pending_y = 2.5;
        host.axis_has_pending = true;
        let (first, second) = host.take_axis_frame(5_000);
        assert!(second.is_none());
        match first {
            Some(PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            }) => {
                assert_eq!(
                    (dx, dy, source, stop),
                    (0.0, 2.5, AxisSource::Finger, false)
                );
                assert_eq!(timestamp_ms, 5_000 + index * 16);
            }
            other => panic!("expected touchpad motion, got {other:?}"),
        }
    }
    host.axis_time_ms = Some(1_080);
    host.axis_pending_y = 1.25;
    host.axis_has_pending = true;
    host.axis_stop_pending = true;
    let (motion, stop) = host.take_axis_frame(5_000);
    assert!(matches!(
        motion,
        Some(PointerKind::ScrollAxis {
            dx: 0.0,
            dy,
            source: AxisSource::Finger,
            stop: false,
            timestamp_ms: 5_080,
        }) if (dy - 1.25).abs() < 1e-9
    ));
    assert!(matches!(
        stop,
        Some(PointerKind::ScrollAxis {
            dx: 0.0,
            dy: 0.0,
            source: AxisSource::Finger,
            stop: true,
            timestamp_ms: 5_080,
        })
    ));
    assert_eq!(host.axis_source, AxisSource::Unknown);
    assert!(host.take_axis_frame(5_010) == (None, None));
}

#[test]
fn set_buffer_scale_rejects_unknown_window() {
    let mut shared = HostShared::default();
    let error = set_buffer_scale(&mut shared, WindowId(3), 2).unwrap_err();
    assert!(matches!(error, HostError::UnknownWindow(WindowId(3))));
}

#[test]
fn xdg_title_change_updates_in_place_and_other_fields_recreate() {
    let rules = tinshell_window::WindowSizeRules::pinned(250, 250);
    let old = WindowSpec::xdg("app.test", "abcdefgh", rules);
    let title = WindowSpec::xdg("app.test", "abcdefghi", rules);
    assert_eq!(
        xdg_update_plan(&old, &title),
        Some(Some("abcdefghi".to_string()))
    );
    assert_eq!(xdg_update_plan(&old, &old), Some(None));
    let resized = WindowSpec::xdg(
        "app.test",
        "abcdefgh",
        tinshell_window::WindowSizeRules::pinned(251, 250),
    );
    assert_eq!(xdg_update_plan(&old, &resized), None);
    let renamed = WindowSpec::xdg("app.other", "abcdefgh", rules);
    assert_eq!(xdg_update_plan(&old, &renamed), None);
}

#[test]
fn pending_layer_changes_stage_regions_and_margins_atomically() {
    let mut input = InputRegion::new();
    input.add(tinshell_window::RectI::new(0, 0, 30, 80));
    let mut blur = InputRegion::new();
    blur.add(tinshell_window::RectI::new(2, 2, 20, 60));
    let mut pending = PendingLayerChanges::default();
    assert!(pending.is_empty());
    pending.margins = Some(tinshell_window::Margins::all(4));
    pending.input_region = Some(input.clone());
    pending.blur_region = Some(blur.clone());
    assert!(!pending.is_empty());
    let taken = pending.take();
    assert!(pending.is_empty());
    assert_eq!(taken.margins, Some(tinshell_window::Margins::all(4)));
    assert_eq!(taken.input_region, Some(input));
    assert_eq!(taken.blur_region, Some(blur));
    pending.input_region = Some(InputRegion::new());
    assert_eq!(pending.take().input_region, Some(InputRegion::new()));
}

#[test]
fn layer_regions_defer_while_size_change_is_pending() {
    assert!(defer_layer_regions(true, false));
    assert!(defer_layer_regions(false, true));
    assert!(!defer_layer_regions(false, false));
    assert!(defer_layer_margins(true, true, false, true, true));
    assert!(defer_layer_margins(true, false, true, true, true));
    assert!(!defer_layer_margins(false, true, false, true, true));
    assert!(!defer_layer_margins(true, false, false, true, true));
}

#[test]
fn layer_update_in_place_accepts_margin_size_and_keyboard_changes() {
    let mut old =
        tinshell_window::LayerSurfaceSpec::new("dock-pill", tinshell_window::Layer::Overlay)
            .anchors(tinshell_window::Anchors::TOP)
            .size(
                tinshell_window::SurfaceDimension::Px(34),
                tinshell_window::SurfaceDimension::Px(140),
            );
    old.margins = tinshell_window::Margins::all(8);
    let mut moved = old.clone();
    moved.margins = tinshell_window::Margins {
        top: 40,
        ..tinshell_window::Margins::all(8)
    };
    assert!(layer_update_in_place(&old, &moved));
    let mut resized = moved.clone();
    resized.width = tinshell_window::SurfaceDimension::Px(68);
    resized.height = tinshell_window::SurfaceDimension::Px(84);
    resized.keyboard = KeyboardInteractivity::OnDemand;
    assert!(layer_update_in_place(&old, &resized));
    let mut reanchored = moved.clone();
    reanchored.anchors = tinshell_window::Anchors::BOTTOM;
    assert!(!layer_update_in_place(&old, &reanchored));
    let mut relayered = moved.clone();
    relayered.layer = tinshell_window::Layer::Top;
    assert!(!layer_update_in_place(&old, &relayered));
    let mut renamed = moved.clone();
    renamed.namespace = "other".to_string();
    assert!(!layer_update_in_place(&old, &renamed));
    let mut blurred = moved.clone();
    let mut blur = InputRegion::new();
    blur.add(tinshell_window::RectI::new(0, 0, 10, 10));
    blurred.blur_region = blur;
    assert!(layer_update_in_place(&old, &blurred));
}

#[test]
fn fake_keymap_modifier_keys_emit_no_text_while_letters_and_arrows_do() {
    let keymap_text = r#"xkb_keymap {
 xkb_keycodes "test" {
  minimum = 8;
  maximum = 255;
  <LFSH> = 58;
  <LCTL> = 45;
  <LALT> = 72;
  <LWIN> = 141;
  <CAPS> = 66;
  <LEFT> = 113;
  <RIGHT> = 114;
  <AD01> = 24;
 };
 xkb_types "test" {
  virtual_modifiers LevelThree;
  type "ONE_LEVEL" { modifiers = none; level_name[Level1] = "Any"; };
  type "TWO_LEVEL" {
   modifiers = Shift;
   map[Shift] = Level2;
   level_name[Level1] = "Base";
   level_name[Level2] = "Shift";
  };
 };
 xkb_compat "test" { };
 xkb_symbols "test" {
  key <LFSH> { type[Group1] = "ONE_LEVEL", [ Shift_L ] };
  key <LCTL> { type[Group1] = "ONE_LEVEL", [ Control_L ] };
  key <LALT> { type[Group1] = "ONE_LEVEL", [ Alt_L ] };
  key <LWIN> { type[Group1] = "ONE_LEVEL", [ Super_L ] };
  key <CAPS> { type[Group1] = "ONE_LEVEL", [ Caps_Lock ] };
  key <LEFT> { type[Group1] = "ONE_LEVEL", [ Left ] };
  key <RIGHT> { type[Group1] = "ONE_LEVEL", [ Right ] };
  key <AD01> { type[Group1] = "TWO_LEVEL", [ q, Q ] };
  modifier_map Shift { <LFSH> };
  modifier_map Control { <LCTL> };
  modifier_map Mod1 { <LALT> };
  modifier_map Mod4 { <LWIN> };
  modifier_map Lock { <CAPS> };
 };
};"#;
    let context = XkbContext::new(xkb::CONTEXT_NO_FLAGS);
    let keymap = Keymap::new_from_string(
        &context,
        keymap_text.to_string(),
        KEYMAP_FORMAT_TEXT_V1,
        KEYMAP_COMPILE_NO_FLAGS,
    )
    .expect("fake keymap compiles");
    let mut state = XkbState::new(&keymap);
    for evdev in [42, 29, 56, 125, 58] {
        let event = xkb_key_event(&mut state, evdev, true);
        assert_eq!(event, (None, None), "modifier evdev {evdev}");
        let release = xkb_key_event(&mut state, evdev, false);
        assert_eq!(release, (None, None), "modifier release evdev {evdev}");
    }
    assert_eq!(xkb_key_event(&mut state, 105, true), (Some(0xff51), None));
    assert_eq!(xkb_key_event(&mut state, 106, true), (Some(0xff53), None));
    assert_eq!(
        xkb_key_event(&mut state, 16, true),
        (Some(u32::from('q')), Some("q".to_string()))
    );
}

#[test]
fn keymap_reader_rewinds_fd_at_eof_and_honors_size() {
    use std::io::Seek;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "v2-keymap-test-{}-{}.xkb",
        std::process::id(),
        serial
    ));
    let bytes = b"xkb_keymap { }\n\0";
    let mut file = create_shm_file(&path, bytes).unwrap();
    let eof = file.stream_position().unwrap();
    assert_eq!(eof, bytes.len() as u64);
    let read = read_keymap_bytes(file, bytes.len() as u32).unwrap();
    assert_eq!(read, bytes);
    let _ = fs::remove_file(&path);
}

#[test]
fn cursor_shape_requests_only_change_shapes_with_an_enter_serial() {
    let mut state = CursorShapeState::default();
    assert_eq!(state.request(CursorRole::EwResize), None);
    state.enter(7);
    assert_eq!(
        state.request(CursorRole::EwResize),
        Some((7, CursorRole::EwResize))
    );
    assert_eq!(state.request(CursorRole::EwResize), None);
    state.enter(8);
    assert_eq!(
        state.request(CursorRole::EwResize),
        Some((8, CursorRole::EwResize))
    );
    assert_eq!(state.request(CursorRole::EwResize), None);
    assert_eq!(
        state.request(CursorRole::Default),
        Some((8, CursorRole::Default))
    );
    state.reset();
    assert_eq!(state.enter_serial, None);
    assert_eq!(state.request(CursorRole::Default), None);
    assert_eq!(
        cursor_shape_for(CursorRole::EwResize),
        wp_cursor_shape_device_v1::Shape::EwResize
    );
    assert_eq!(
        cursor_shape_for(CursorRole::Default),
        wp_cursor_shape_device_v1::Shape::Default
    );
    assert_eq!(
        cursor_shape_for(CursorRole::Pointer),
        wp_cursor_shape_device_v1::Shape::Pointer
    );
    assert_eq!(
        cursor_shape_for(CursorRole::Text),
        wp_cursor_shape_device_v1::Shape::Text
    );
    assert_eq!(
        cursor_shape_for(CursorRole::NsResize),
        wp_cursor_shape_device_v1::Shape::NsResize
    );
    assert_eq!(
        cursor_shape_for(CursorRole::Grab),
        wp_cursor_shape_device_v1::Shape::Grab
    );
    assert_eq!(
        cursor_shape_for(CursorRole::Grabbing),
        wp_cursor_shape_device_v1::Shape::Grabbing
    );
}

#[test]
fn cursor_shape_text_role_switches_with_default_on_motion_and_leave() {
    let mut state = CursorShapeState::default();
    state.enter(3);
    assert_eq!(state.request(CursorRole::Text), Some((3, CursorRole::Text)));
    assert_eq!(
        cursor_shape_for(CursorRole::Text),
        wp_cursor_shape_device_v1::Shape::Text
    );
    assert_eq!(state.request(CursorRole::Text), None);
    assert_eq!(
        state.request(CursorRole::Default),
        Some((3, CursorRole::Default))
    );
    state.enter(4);
    assert_eq!(state.request(CursorRole::Text), Some((4, CursorRole::Text)));
    assert_eq!(
        state.request(CursorRole::Default),
        Some((4, CursorRole::Default))
    );
}

#[test]
fn pointer_enter_reapplies_role_after_foreign_text_cursor() {
    struct FakeCursor {
        shape: wp_cursor_shape_device_v1::Shape,
        state: CursorShapeState,
    }

    impl FakeCursor {
        fn new() -> Self {
            Self {
                shape: wp_cursor_shape_device_v1::Shape::Default,
                state: CursorShapeState::default(),
            }
        }

        fn apply(&mut self, role: CursorRole) {
            if let Some((_, shape)) = self.state.request(role) {
                self.shape = cursor_shape_for(shape);
            }
        }
    }

    let mut cursor = FakeCursor::new();
    cursor.state.enter(7);
    cursor.apply(CursorRole::EwResize);
    assert_eq!(cursor.shape, wp_cursor_shape_device_v1::Shape::EwResize);

    cursor.shape = wp_cursor_shape_device_v1::Shape::Text;
    cursor.state.enter(8);
    cursor.apply(CursorRole::Default);
    assert_eq!(cursor.shape, wp_cursor_shape_device_v1::Shape::Default);

    cursor.shape = wp_cursor_shape_device_v1::Shape::Text;
    cursor.state.enter(9);
    cursor.apply(CursorRole::EwResize);
    assert_eq!(cursor.shape, wp_cursor_shape_device_v1::Shape::EwResize);
}

#[test]
fn cursor_shape_motion_updates_role_and_leave_resets_default() {
    let mut state = CursorShapeState::default();
    state.enter(11);
    assert_eq!(
        state.request(CursorRole::EwResize),
        Some((11, CursorRole::EwResize))
    );
    assert_eq!(state.request(CursorRole::EwResize), None);
    assert_eq!(
        state.request(CursorRole::Default),
        Some((11, CursorRole::Default))
    );
    assert_eq!(
        state.request(CursorRole::EwResize),
        Some((11, CursorRole::EwResize))
    );
    assert_eq!(
        state.request(CursorRole::Default),
        Some((11, CursorRole::Default))
    );
    assert_eq!(state.request(CursorRole::Default), None);
}

#[test]
fn host_shared_default_has_no_windows() {
    let shared = HostShared::default();
    assert!(shared.windows.is_empty());
    assert!(outputs(&shared).is_empty());
}

#[test]
fn modifier_masks_map_standard_xkb_bits() {
    let modifiers = modifier_masks(0x05, 0x02, 0x40);
    assert!(modifiers.shift && modifiers.caps_lock && modifiers.ctrl && !modifiers.alt);
    assert!(!modifiers.num_lock && modifiers.super_key);
}

#[test]
fn output_snapshot_is_sorted_by_output_id() {
    let mut shared = HostShared::default();
    shared.output_info.insert(
        OutputId(2),
        OutputInfo {
            id: OutputId(2),
            scale: 2,
            ..OutputInfo::default()
        },
    );
    shared.output_info.insert(
        OutputId(1),
        OutputInfo {
            id: OutputId(1),
            scale: 1,
            ..OutputInfo::default()
        },
    );
    let snapshot = outputs(&shared);
    assert_eq!(snapshot.len(), 2);
    assert_eq!(snapshot[0].id, OutputId(1));
    assert_eq!(snapshot[1].scale, 2);
}

fn repeat_state(rate: i32, delay: i32, now: Instant) -> KeyRepeat {
    let mut repeat = KeyRepeat::default();
    repeat.set_info(rate, delay, now);
    repeat
}

#[test]
fn key_repeat_follows_delay_rate_and_stops_on_release() {
    let now = Instant::now();
    let window = WindowId(3);
    let mut repeat = repeat_state(20, 100, now);
    repeat.press(window, 14, Some(0xff08), None, now);
    assert_eq!(repeat.next_due(), Some(now + Duration::from_millis(100)));
    assert!(repeat.take_due(now + Duration::from_millis(99)).is_empty());
    let first = repeat.take_due(now + Duration::from_millis(100));
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].keycode, 14);
    assert_eq!(first[0].keysym, Some(0xff08));
    let second = repeat.take_due(now + Duration::from_millis(150));
    assert_eq!(second.len(), 1);
    repeat.release(14);
    assert_eq!(repeat.next_due(), None);
    assert!(repeat.take_due(now + Duration::from_secs(1)).is_empty());
}

#[test]
fn key_repeat_ignores_modifier_keys_and_non_repeatable_keys() {
    let now = Instant::now();
    let window = WindowId(4);
    let mut repeat = repeat_state(25, 20, now);
    repeat.press(window, 42, None, None, now);
    assert!(repeat.next_due().is_none());
    repeat.press(window, 28, Some(0xff1b), None, now);
    assert!(repeat.next_due().is_none());
    repeat.press(window, 23, Some(0xff09), None, now);
    assert!(repeat.next_due().is_none());
    repeat.press(window, 23, Some(0xfe20), None, now);
    assert!(repeat.next_due().is_none());
    repeat.press(window, 14, Some(0xff08), None, now);
    assert!(repeat.next_due().is_some());
    repeat.press(window, 42, None, None, now);
    assert!(repeat.next_due().is_none());
    repeat.set_info(0, 20, now);
    repeat.press(window, 14, Some(0xff08), None, now);
    assert!(repeat.next_due().is_none());
}

#[test]
fn key_repeat_emits_repeated_enter_presses() {
    let now = Instant::now();
    let window = WindowId(6);
    let mut repeat = repeat_state(20, 100, now);
    repeat.press(window, 28, Some(0xff0d), Some("\r".into()), now);
    assert_eq!(repeat.next_due(), Some(now + Duration::from_millis(100)));
    let first = repeat.take_due(now + Duration::from_millis(149));
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].keysym, Some(0xff0d));
    assert_eq!(first[0].utf8.as_deref(), Some("\r"));
    let second = repeat.take_due(now + Duration::from_millis(151));
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].keysym, Some(0xff0d));
    repeat.release(28);
    assert!(repeat.take_due(now + Duration::from_secs(1)).is_empty());

    let mut keypad = repeat_state(20, 100, now);
    keypad.press(window, 28, Some(0xff8d), None, now);
    assert_eq!(keypad.next_due(), Some(now + Duration::from_millis(100)));
    assert_eq!(keypad.take_due(now + Duration::from_millis(100)).len(), 1);
}

#[test]
fn key_repeat_event_emits_current_modifiers_and_clears_on_focus_loss() {
    let now = Instant::now();
    let window = WindowId(5);
    let mut shared = HostShared::default();
    shared.keyboard_focus = Some(window);
    shared.modifiers.shift = true;
    shared.key_repeat.set_info(10, 10, now);
    shared.key_repeat.press(window, 14, Some(0xff08), None, now);
    let mut events = Vec::new();
    emit_due_key_repeats(&mut events, &mut shared, now + Duration::from_millis(105));
    assert_eq!(events.len(), 1);
    match &events[0] {
        RuntimeEvent::Window(WindowEvent::Key {
            window: w,
            pressed,
            modifiers,
            ..
        }) => {
            assert_eq!(*w, window);
            assert!(*pressed);
            assert!(modifiers.shift);
        }
        other => panic!("unexpected event {other:?}"),
    }
    shared.keyboard_focus = None;
    let mut stopped = Vec::new();
    emit_due_key_repeats(&mut stopped, &mut shared, now + Duration::from_secs(1));
    assert!(stopped.is_empty());
    assert!(shared.key_repeat.next_due().is_none());
}

#[test]
fn drag_source_serves_uri_list_gnome_and_plain_text_payloads() {
    let data = DragSourceData {
        window: WindowId(9),
        uri_list: b"file:///tmp/a\r\n".to_vec(),
        gnome: b"copy\nfile:///tmp/a".to_vec(),
        text: Some(b"selected note text".to_vec()),
    };
    assert_eq!(
        data.payload_for(URI_LIST_MIME),
        b"file:///tmp/a\r\n".to_vec()
    );
    assert_eq!(
        data.payload_for(GNOME_COPIED_FILES_MIME),
        b"copy\nfile:///tmp/a".to_vec()
    );
    assert_eq!(
        data.payload_for(TEXT_PLAIN_UTF8_MIME),
        b"selected note text".to_vec()
    );
    let files_only = DragSourceData { text: None, ..data };
    assert!(files_only.payload_for(TEXT_PLAIN_UTF8_MIME).is_empty());
}
