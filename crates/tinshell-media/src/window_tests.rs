use super::*;
use crate::test_support::scratch;
use tinshell_window::WindowKind;

fn png_bytes() -> Vec<u8> {
    tinshell_ui::HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(4.0, 2.0, 1.0),
        |canvas| {
            canvas.fill_rect(
                tinshell_draw::Rect::new(0.0, 0.0, 4.0, 2.0),
                tinshell_draw::Paint::new(1.0, 0.0, 0.0, 1.0),
            );
        },
    )
    .unwrap()
}

#[test]
fn titles_cascade_by_window_index() {
    assert_eq!(window_title(0), "media");
    assert_eq!(window_title(1), "media-2");
    assert_eq!(window_title(4), "media-5");
}

#[test]
fn window_uses_media_app_id_and_pinned_size() {
    let window = MediaWindowSpec::new(0, 670.0, 380.0);
    let spec = window.window_spec(&WindowIdentity::production());
    match spec.kind {
        WindowKind::Xdg {
            app_id,
            title,
            size,
        } => {
            assert_eq!(app_id, "io.Astal.media");
            assert_eq!(title, "media");
            assert_eq!(size.resolve(None, None), (670, 380));
        }
        other => panic!("expected xdg window, got {other:?}"),
    }
}

#[test]
fn resolve_target_refuses_missing_directory_and_non_regular_files() {
    let dir = scratch("window", "resolve");
    fs::write(dir.join("song.mp3"), b"x").unwrap();
    let home = Path::new("/tmp/fake-home");
    assert_eq!(
        resolve_target("~/song.mp3", &dir),
        Target::Resolved(dir.join("song.mp3").to_string_lossy().into_owned())
    );
    assert_eq!(
        resolve_target("https://example.com/a.mp4", home),
        Target::Resolved("https://example.com/a.mp4".into())
    );
    match resolve_target("~/missing.mp3", &dir) {
        Target::Refused(reason) => {
            assert_eq!(
                reason,
                format!(
                    "no such file or directory: {}",
                    dir.join("missing.mp3").display()
                )
            )
        }
        other => panic!("unexpected {other:?}"),
    }
    match resolve_target("~", &dir) {
        Target::Refused(reason) => assert!(reason.starts_with(&format!(
            "is a directory: {} (media plays one file; `media ring <dir>` loads its stills)",
            dir.display()
        ))),
        other => panic!("unexpected {other:?}"),
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ring_lists_sorted_stills_starting_at_named_entry() {
    let dir = scratch("window", "ring");
    fs::write(dir.join("photo.png"), png_bytes()).unwrap();
    fs::write(dir.join("anim.gif"), b"GIF89a").unwrap();
    fs::write(dir.join("song.mp3"), b"x").unwrap();
    fs::write(dir.join("notes.txt"), b"x").unwrap();
    let load = ring_for(&dir.join("photo.png").to_string_lossy()).unwrap();
    assert_eq!(load.ring.len(), 2);
    assert!(load.ring[0].ends_with("anim.gif"));
    assert!(load.ring[1].ends_with("photo.png"));
    assert_eq!(load.index, 1);
    let dir_load = ring_for(&dir.to_string_lossy()).unwrap();
    assert_eq!(dir_load.index, 0);
    let empty = dir.join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert_eq!(ring_for(&empty.to_string_lossy()), None);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn load_switches_mode_by_kind_and_ring_steps_wrap() {
    let dir = scratch("window", "mode");
    fs::write(dir.join("a.png"), png_bytes()).unwrap();
    fs::write(dir.join("b.png"), png_bytes()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    assert!(state.empty);
    state.load(&dir.join("a.png").to_string_lossy());
    assert_eq!(state.mode, MediaWindowMode::Viewer);
    assert_eq!((state.img_w, state.img_h), (4, 2));
    assert!(state.footer_visible());
    assert!(!state.has_ring());

    assert!(state.load_ring(&dir.to_string_lossy(), None));
    assert!(state.has_ring());
    assert_eq!(state.ring.len(), 2);
    assert_eq!(state.dims_label(), "4×2 · 1/2");
    state.step(-1);
    assert_eq!(state.dims_label(), "4×2 · 2/2");

    state.load(&dir.join("song.mp3").to_string_lossy());
    assert_eq!(state.mode, MediaWindowMode::Transport);
    assert!(state.placeholder_visible());
    assert!(!state.footer_visible());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn footer_labels_zoom_and_dims_follow_state() {
    let dir = scratch("window", "labels");
    fs::write(dir.join("photo.png"), png_bytes()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    state.configure(4.0, 2.0, 1.0);
    state.load(&dir.join("photo.png").to_string_lossy());
    assert_eq!(state.name_label(), "photo.png");
    assert_eq!(state.dims_label(), "4×2");
    assert_eq!(state.zoom_label(), "fit 100%");
    state.set_zoom(ZoomAction::Actual);
    assert_eq!(state.zoom, Zoom::Scaled(1.0));
    assert_eq!(state.zoom_label(), "100%");
    state.set_zoom(ZoomAction::In);
    assert_eq!(state.zoom_label(), "125%");
    state.set_zoom(ZoomAction::Fit);
    assert_eq!(state.zoom, Zoom::Fit);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn scroll_steps_zoom_by_wheel_and_touchpad_units() {
    let dir = scratch("window", "scroll");
    fs::write(dir.join("photo.png"), png_bytes()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    state.configure(4.0, 2.0, 1.0);
    state.load(&dir.join("photo.png").to_string_lossy());
    assert_eq!(state.zoom_label(), "fit 100%");
    assert!(!state.apply_scroll(-10.0, false));
    assert!(state.apply_scroll(-5.0, false));
    assert_eq!(state.zoom_label(), "125%");
    assert!(state.apply_scroll(15.0, false));
    assert_eq!(state.zoom_label(), "100%");
    assert!(!state.apply_scroll(-10.0, true));
    assert!(state.apply_scroll(-5.0, true));
    assert_eq!(state.zoom_label(), "125%");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn scaled_pan_clamps_resets_on_fit_and_reclamps_on_resize() {
    let dir = scratch("window", "pan");
    let path = dir.join("photo.png");
    fs::write(&path, png_bytes()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    state.configure(670.0, 380.0, 1.0);
    state.load(&path.to_string_lossy());
    state.img_w = 320;
    state.img_h = 200;
    assert!(!state.can_pan());
    state.set_zoom(ZoomAction::In);
    assert!(state.can_pan());
    assert!(state.pan_by(1000.0, -1000.0));
    assert_eq!(state.pan, crate::zoom::PanOffset { x: 45.0, y: -47.5 });
    assert!(!state.pan_by(10.0, 0.0));
    assert!(!state.pan_by(f64::NAN, 0.0));
    state.configure(800.0, 500.0, 1.0);
    assert_eq!(state.pan, crate::zoom::PanOffset::default());
    assert!(!state.can_pan());
    state.configure(670.0, 380.0, 1.0);
    assert!(state.pan_by(-20.0, 15.0));
    state.set_zoom(ZoomAction::Fit);
    assert_eq!(state.pan, crate::zoom::PanOffset::default());
    assert!(!state.can_pan());
    state.set_zoom(ZoomAction::In);
    assert!(state.pan_by(20.0, 15.0));
    state.load(&path.to_string_lossy());
    assert_eq!(state.zoom, Zoom::Fit);
    assert_eq!(state.pan, crate::zoom::PanOffset::default());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn zoom_at_keeps_the_anchor_point_and_key_steps_keep_the_view_center() {
    let dir = scratch("window", "zoom-anchor");
    let path = dir.join("photo.png");
    fs::write(&path, png_bytes()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    state.configure(670.0, 380.0, 1.0);
    state.load(&path.to_string_lossy());
    state.img_w = 320;
    state.img_h = 200;
    let anchor = (200.0, 100.0);
    let before = state.current_picture_rect().unwrap();
    let u = (anchor.0 - before.x) / before.width;
    let v = (anchor.1 - before.y) / before.height;
    assert!(state.zoom_at(ZoomAction::In, anchor.0, anchor.1));
    let after = state.current_picture_rect().unwrap();
    assert!((after.x + u * after.width - anchor.0).abs() < 1e-9);
    assert!((after.y + v * after.height - anchor.1).abs() < 1e-9);

    assert!(state.pan_by(-15.0, 8.0));
    let centre = (335.0, 190.0);
    let before = state.current_picture_rect().unwrap();
    let u = (centre.0 - before.x) / before.width;
    let v = (centre.1 - before.y) / before.height;
    state.set_zoom(ZoomAction::In);
    let after = state.current_picture_rect().unwrap();
    assert!((after.x + u * after.width - centre.0).abs() < 1e-9);
    assert!((after.y + v * after.height - centre.1).abs() < 1e-9);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn pinch_state_scales_about_midpoint_pans_and_resets_on_new_image() {
    let dir = scratch("window", "pinch");
    let path = dir.join("photo.png");
    fs::write(&path, png_bytes()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    state.configure(670.0, 380.0, 1.0);
    state.load(&path.to_string_lossy());
    state.img_w = 320;
    state.img_h = 200;
    let start = state.pinch_anchor((300.0, 190.0), 100.0).unwrap();
    assert!(state.apply_pinch(start, (300.0, 190.0), 200.0));
    assert!(matches!(state.zoom, Zoom::Scaled(scale) if (scale - 3.8).abs() < 1e-9));
    let before = state.pan;
    let start = state.pinch_anchor((300.0, 190.0), 100.0).unwrap();
    assert!(state.apply_pinch(start, (320.0, 180.0), 100.0));
    assert!(matches!(state.zoom, Zoom::Scaled(scale) if (scale - 3.8).abs() < 1e-9));
    assert!((state.pan.x - before.x - 20.0).abs() < 1e-9);
    assert!((state.pan.y - before.y + 10.0).abs() < 1e-9);

    state.set_zoom(ZoomAction::Fit);
    let start = state.pinch_anchor((300.0, 190.0), 100.0).unwrap();
    assert!(!state.apply_pinch(start, (320.0, 180.0), 100.0));
    assert_eq!(state.zoom, Zoom::Fit);
    assert_eq!(state.pan, crate::zoom::PanOffset::default());
    assert!(state.pinch_anchor((300.0, 190.0), 0.0).is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn controls_fade_in_and_out_on_the_auto_hide_timer() {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.load("/tmp/song.mp3");
    state.show_controls(1000.0, 3000.0);
    assert!(state.controls.visible);
    assert_eq!(state.controls.opacity, 0.0);
    state.tick_controls(1075.0);
    assert!((state.controls.opacity - 0.5).abs() < 1e-9);
    state.tick_controls(1150.0);
    assert_eq!(state.controls.opacity, 1.0);
    assert!(state.controls.visible);
    state.tick_controls(4000.0);
    assert_eq!(state.controls.hide_deadline_ms, None);
    state.tick_controls(4125.0);
    assert!((state.controls.opacity - 0.5).abs() < 1e-9);
    state.tick_controls(4250.0);
    assert_eq!(state.controls.opacity, 0.0);
    assert!(!state.controls.visible);
    state.show_controls(5000.0, 0.0);
    assert!(state.controls.visible);
    state.tick_controls(6000.0);
    assert!(state.controls.visible);
}

#[test]
fn scrub_math_maps_x_to_position_and_y_to_rate_ramp() {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.load("/tmp/song.mp3");
    state.apply_position(Some(10.0), Some(100.0));
    state.controls.visible = true;
    let seek = state.begin_scrub(50.0, 100.0, 1.0).unwrap();
    assert!((seek - 50.0).abs() < 1e-9);
    assert_eq!(state.scrub_fraction, 50.0);
    let update = state.update_scrub(75.0, 0.0, 100.0, 20.0, 16.0);
    assert!((update.seek_seconds.unwrap() - 75.0).abs() < 1e-9);
    let expected_rate = 1.0 - 8.0 / 28.0;
    let rate = update.rate.unwrap();
    assert!((rate - expected_rate).abs() < 1e-9);
    assert_eq!(state.end_scrub(), Some(1.0));
    assert!(!state.scrubbing);
}

#[test]
fn keys_gate_on_mode_and_empty_state() {
    let dir = scratch("window", "keys");
    fs::write(dir.join("a.png"), png_bytes()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    assert_eq!(
        state.handle_key(Key::Character('+'), Modifiers::default()),
        KeyOutcome::Unhandled
    );
    assert_eq!(
        state.handle_key(Key::Character(' '), Modifiers::default()),
        KeyOutcome::Unhandled
    );
    state.load(&dir.join("a.png").to_string_lossy());
    assert_eq!(
        state.handle_key(Key::Character(' '), Modifiers::default()),
        KeyOutcome::Unhandled
    );
    assert_eq!(
        state.handle_key(Key::Character('1'), Modifiers::default()),
        KeyOutcome::Consumed
    );
    assert_eq!(state.zoom, Zoom::Scaled(1.0));
    assert_eq!(
        state.handle_key(Key::Left, Modifiers::default()),
        KeyOutcome::Consumed
    );
    state.load("/tmp/song.mp3");
    assert_eq!(
        state.handle_key(Key::Right, Modifiers::default()),
        KeyOutcome::Unhandled
    );
    assert_eq!(
        state.handle_key(Key::Character(' '), Modifiers::default()),
        KeyOutcome::ToggleTransport
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn animated_still_starts_its_clock_and_reports_painted_frames() {
    let dir = scratch("window", "animated");
    let path = dir.join("loop.gif");
    fs::write(&path, crate::animated::tests::two_frame_gif()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    state.configure(4.0, 2.0, 1.0);
    state.load(&path.to_string_lossy());
    assert_eq!(state.mode, MediaWindowMode::Viewer);
    assert!(state.animation.is_some());
    assert_eq!(state.animation_frames(), 1);
    state.advance_animation(100);
    assert_eq!(state.animation_frames(), 2);
    state.stop_animation();
    assert_eq!(state.next_tick_deadline_ms(0.0), None);
    state.advance_animation(1000);
    assert_eq!(state.animation_frames(), 2);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn switching_animated_viewer_to_transport_clears_animation_deadline() {
    let dir = scratch("window", "animated-transport");
    let gif = dir.join("loop.gif");
    let song = dir.join("tone.mp3");
    fs::write(&gif, crate::animated::tests::two_frame_gif()).unwrap();
    fs::write(&song, b"x").unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    state.load(&gif.to_string_lossy());
    assert!(state.next_tick_deadline_ms(0.0).is_some());
    state.load(&song.to_string_lossy());
    assert_eq!(state.mode, MediaWindowMode::Transport);
    assert!(state.animation.is_none());
    assert_eq!(state.next_tick_deadline_ms(0.0), None);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn animated_webp_still_starts_its_clock_and_reports_painted_frames() {
    let dir = scratch("window", "animated-webp");
    let path = dir.join("loop.webp");
    fs::write(&path, crate::animated::tests::tiny_webp()).unwrap();
    let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
    state.configure(4.0, 2.0, 1.0);
    state.load(&path.to_string_lossy());
    assert_eq!(state.mode, MediaWindowMode::Viewer);
    assert!(state.animation.is_some());
    assert_eq!(state.animation_frames(), 1);
    state.advance_animation(100);
    assert_eq!(state.animation_frames(), 2);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ease_cubic_in_out_matches_endpoints_and_midpoint() {
    assert_eq!(ease_cubic_in_out(0.0), 0.0);
    assert_eq!(ease_cubic_in_out(0.5), 0.5);
    assert_eq!(ease_cubic_in_out(1.0), 1.0);
}
