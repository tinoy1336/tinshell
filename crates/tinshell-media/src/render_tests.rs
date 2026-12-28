use super::*;
use crate::window::MediaWindowSpec;
use std::path::PathBuf;
use tinshell_ui::{HeadlessSurface, RenderTarget};

fn state_with_viewer() -> MediaWindowState {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.configure(670.0, 380.0, 1.0);
    state.load("/tmp/photo.png");
    state.img_w = 200;
    state.img_h = 100;
    state.path = "/tmp/user/photo.png".into();
    state
}

fn render(state: &MediaWindowState, hover: MediaHover) -> (MediaLayout, ImageSurface) {
    let style = CardStyle::default();
    let ui = UiStyle::builtin();
    let input = MediaRenderInput {
        state,
        style: &style,
        ui: &ui,
        still: None,
        hover,
        width: 670.0,
        height: 380.0,
        square_corners: false,
    };
    let mut layout = MediaLayout::default();
    let surface = HeadlessSurface::render(RenderTarget::new(670.0, 380.0, 1.0), |canvas| {
        layout = draw_media_window(canvas, &input);
    })
    .unwrap();
    (layout, surface)
}

fn pixel(surface: &ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
    let mut out = (0, 0, 0, 0);
    let stride = surface.stride();
    let _ = surface.with_data(|data| {
        let offset = (y * stride + x * 4) as usize;
        out = (
            data[offset + 2],
            data[offset + 1],
            data[offset],
            data[offset + 3],
        );
    });
    out
}

#[test]
fn empty_window_paints_card_and_no_media_footer() {
    let state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    let (layout, surface) = render(&state, MediaHover::default());
    let footer = layout.footer.expect("empty footer status bar");
    assert_eq!(footer, tinshell_ui::chrome::status_bar_rect(670.0, 380.0));
    assert_eq!(footer.height, tinshell_ui::chrome::STATUS_HEIGHT);
    assert_eq!(layout.controls, None);
    let name = layout.name.unwrap();
    assert_eq!(name.x, 10.0);
    assert_eq!(name.height, 16.0);
    assert_eq!(layout.zoom, None);
    assert_eq!(layout.seek, None);
    assert_eq!(layout.picture, None);
    let hits = media_hit_map(&layout);
    assert_eq!(hits.regions().len(), 1);
    assert_eq!(
        hits.hit(tinshell_draw::Point::new(
            name.x + name.width / 2.0,
            name.y + name.height / 2.0
        )),
        Some(NAME_BUTTON)
    );
    assert_eq!(
        hits.cursor_at(tinshell_draw::Point::new(name.x + 2.0, name.y + 2.0)),
        tinshell_ui::CursorRole::Grab
    );
    let card = pixel(&surface, 300, 300);
    let (r, g, b, a) = card;
    assert_eq!((r, g, b), (5, 6, 8));
    assert!(a == 127 || a == 128);
    let painted = (footer.y as i32 + 2..footer.bottom() as i32 - 2)
        .flat_map(|y| (5..200).map(move |x| (x, y)))
        .filter(|&(x, y)| pixel(&surface, x, y) != card)
        .count();
    assert!(painted > 0, "empty footer must paint the no media label");
    assert_eq!(empty_footer_label(&state), Some("no media"));
    assert_eq!(footer_label_text(&state), Some("no media".to_string()));
    let (_, hovered) = render(
        &state,
        MediaHover {
            name: true,
            ..MediaHover::default()
        },
    );
    assert!(
        diff_bounds(&surface, &hovered).is_some(),
        "hovering the empty footer must paint a glow"
    );
}

#[test]
fn loaded_footer_shows_the_file_name_and_is_interactive() {
    let state = state_with_viewer();
    assert_eq!(footer_label_text(&state), Some("photo.png".to_string()));
    let (layout, rest) = render(&state, MediaHover::default());
    let name = layout.name.expect("loaded footer name slot");
    let hits = media_hit_map(&layout);
    assert_eq!(
        hits.hit(tinshell_draw::Point::new(name.x + 2.0, name.y + 2.0)),
        Some(NAME_BUTTON)
    );
    assert_eq!(
        hits.cursor_at(tinshell_draw::Point::new(name.x + 2.0, name.y + 2.0)),
        tinshell_ui::CursorRole::Grab
    );
    let (_, hovered) = render(
        &state,
        MediaHover {
            name: true,
            ..MediaHover::default()
        },
    );
    assert!(diff_bounds(&rest, &hovered).is_some());
}

#[test]
fn loading_window_paints_centred_dots_without_footer_or_hits() {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.begin_loading();
    state.loading_frame = 2;
    let (layout, surface) = render(&state, MediaHover::default());
    assert_eq!(layout.footer, None);
    assert_eq!(layout.controls, None);
    assert_eq!(layout.name, None);
    assert_eq!(layout.zoom, None);
    assert_eq!(layout.seek, None);
    assert_eq!(layout.picture, None);
    assert!(media_hit_map(&layout).regions().is_empty());
    let card = pixel(&surface, 300, 300);
    let size = loading::call_site_size(layout.surface);
    assert!((24.0..=44.0).contains(&size));
    let dots = loading::layout(&UiStyle::builtin().font_family, size, layout.surface, 2);
    let mut painted = 0usize;
    for rect in dots.rects {
        for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
            for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                if x >= 0 && y >= 0 && pixel(&surface, x, y) != card {
                    painted += 1;
                }
            }
        }
    }
    assert!(
        painted > 0,
        "loading placeholder must paint its centred dots"
    );
    let centre_x = dots.bounds.x + dots.bounds.width / 2.0;
    let centre_y = dots.bounds.y + dots.bounds.height / 2.0;
    assert!((centre_x - 335.0).abs() <= 1.5);
    assert!((centre_y - 190.0).abs() <= 1.5);
}

#[test]
fn loaded_media_does_not_paint_the_empty_footer() {
    let viewer = state_with_viewer();
    assert_eq!(empty_footer_label(&viewer), None);
    let (layout, _) = render(&viewer, MediaHover::default());
    let footer = layout.footer.expect("viewer footer");
    assert_eq!(footer.height, tinshell_ui::chrome::STATUS_HEIGHT);
    assert_eq!(footer, tinshell_ui::chrome::status_bar_rect(670.0, 380.0));

    let mut transport =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    transport.configure(670.0, 380.0, 1.0);
    transport.load("/tmp/song.mp3");
    assert!(!transport.empty);
    assert_eq!(empty_footer_label(&transport), None);
    let (layout, _) = render(&transport, MediaHover::default());
    assert_eq!(layout.footer, None);
}

#[test]
fn viewer_footer_layout_matches_spec_and_hover_changes_pixels() {
    let state = state_with_viewer();
    let (layout, surface) = render(&state, MediaHover::default());
    let footer = layout.footer.unwrap();
    assert_eq!(footer.width, 670.0);
    assert!(footer.y > 0.0 && footer.height > 0.0);
    let name = layout.name.unwrap();
    let zoom = layout.zoom.unwrap();
    assert!(name.x < zoom.x);
    assert!(zoom.x + zoom.width <= 670.0);
    assert_eq!(footer.y, 380.0 - footer.height);
    let footer_px = pixel(&surface, 1, footer.y as i32 + 1);
    let card_px = pixel(&surface, 1, 0);
    assert_ne!(footer_px, card_px);

    let (_, hovered) = render(
        &state,
        MediaHover {
            name: true,
            zoom: true,
        },
    );
    let mut differing = 0usize;
    let stride = surface.stride();
    let _ = surface.with_data(|left| {
        let _ = hovered.with_data(|right| {
            for y in footer.y as usize..380 {
                for x in 0..670 {
                    let offset = y * stride as usize + x * 4;
                    if left[offset..offset + 4] != right[offset..offset + 4] {
                        differing += 1;
                    }
                }
            }
        });
    });
    assert!(differing > 0);
}

#[test]
fn transport_controls_seek_geometry_tracks_fraction_and_zoom() {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.configure(670.0, 380.0, 1.0);
    state.load("/tmp/song.mp3");
    state.apply_position(Some(30.0), Some(60.0));
    state.show_controls(0.0, 0.0);
    state.tick_controls(150.0);
    assert_eq!(state.controls.opacity, 1.0);
    let (layout, surface) = render(&state, MediaHover::default());
    let controls = layout.controls.unwrap();
    assert_eq!(controls.height, 40.0);
    let seek = layout.seek.unwrap();
    let zoom = layout.zoom.unwrap();
    assert!(seek.x < zoom.x);
    assert_eq!(seek.height, controls.height);
    let centre_y = (seek.y + seek.height / 2.0) as i32;
    let knob_x = (seek.x + seek.width * 0.5).round() as i32;
    let knob = pixel(&surface, knob_x, centre_y);
    assert_eq!(knob, (255, 255, 255, 255));
    let trough = pixel(&surface, (seek.x + 4.0) as i32, centre_y);
    assert_ne!(trough, (255, 255, 255, 255));
    let zoom_fit = state.zoom_label();
    assert_eq!(zoom_fit, "fit");
}

#[test]
fn transport_hidden_controls_leave_the_picture_clear() {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.load("/tmp/song.mp3");
    assert!(!state.controls.visible);
    let (layout, surface) = render(&state, MediaHover::default());
    let seek = layout.seek.unwrap();
    let y = (seek.y + seek.height / 2.0) as i32;
    let under = pixel(&surface, 300, y);
    let card = pixel(&surface, 300, 10);
    assert_eq!(under, card);
}

#[test]
fn transport_video_frame_fits_within_the_window_without_stretching() {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.load("/tmp/clip.mp4");
    state.apply_video_frame(Some(Frame::solid(200, 100, [255, 0, 0, 255])));
    let (layout, surface) = render(&state, MediaHover::default());
    let picture = layout.picture.unwrap();
    assert_eq!(picture.width / picture.height, 2.0);
    assert!(picture.width <= 670.0 && picture.height <= 380.0);
    let px = pixel(
        &surface,
        (picture.x + 10.0) as i32,
        (picture.y + 10.0) as i32,
    );
    assert_eq!(px, (255, 0, 0, 255));
}

#[test]
fn scaled_zoom_boxes_center_oversized_boxes_and_pan_clamps_to_edges() {
    let mut state = state_with_viewer();
    state.img_w = 320;
    state.img_h = 200;
    state.path = "/tmp/user/still.png".into();
    state.set_zoom(crate::zoom::ZoomAction::In);
    let (layout, _) = render(&state, MediaHover::default());
    assert_eq!(layout.picture, Some(Rect::new(-45.0, -47.5, 760.0, 475.0)));
    assert!(state.pan_by(1000.0, -1000.0));
    let (layout, _) = render(&state, MediaHover::default());
    assert_eq!(layout.picture, Some(Rect::new(0.0, -95.0, 760.0, 475.0)));
    state.set_zoom(crate::zoom::ZoomAction::Fit);
    assert_eq!(state.pan, crate::zoom::PanOffset::default());
    state.set_zoom(crate::zoom::ZoomAction::Out);
    let (layout, _) = render(&state, MediaHover::default());
    assert_eq!(layout.picture, Some(Rect::new(92.0, 38.0, 486.0, 304.0)));
}

#[test]
fn viewer_footer_uses_gtk_button_metrics_and_a_bare_fit_readout() {
    let mut state = state_with_viewer();
    state.img_w = 320;
    state.img_h = 200;
    state.path = "/tmp/user/still.png".into();
    state.view_w = 0.0;
    let (layout, _) = render(&state, MediaHover::default());
    assert_eq!(
        layout.footer,
        Some(tinshell_ui::chrome::status_bar_rect(670.0, 380.0))
    );
    let zoom = layout.zoom.unwrap();
    assert_eq!(zoom.y, 358.0);
    assert_eq!(zoom.height, 16.0);
    assert!(zoom.right() < 670.0);
    let name = layout.name.unwrap();
    assert_eq!(name.x, 10.0);
    assert_eq!(name.bottom(), 374.0);
}

#[test]
fn window_frame_paints_corner_shadow_and_outline_over_content() {
    let state = state_with_viewer();
    let (_, surface) = render(&state, MediaHover::default());
    let corner = pixel(&surface, 0, 0);
    assert_eq!((corner.0, corner.1, corner.2), (0, 0, 0));
    assert!(corner.3 > 0 && corner.3 < 128);
    let card = pixel(&surface, 300, 300);
    let edge = pixel(&surface, 0, 100);
    assert_ne!(edge, card);
    assert!(edge.3 > card.3);
}

#[test]
fn sole_tiled_square_corners_fill_the_card_corner() {
    let state = state_with_viewer();
    let style = CardStyle::default();
    let ui = UiStyle::builtin();
    let input = MediaRenderInput {
        state: &state,
        style: &style,
        ui: &ui,
        still: None,
        hover: MediaHover::default(),
        width: 670.0,
        height: 380.0,
        square_corners: true,
    };
    let rounded_input = MediaRenderInput {
        square_corners: false,
        ..input
    };
    let mut layout = MediaLayout::default();
    let square = HeadlessSurface::render(RenderTarget::new(670.0, 380.0, 1.0), |canvas| {
        layout = draw_media_window(canvas, &input);
    })
    .unwrap();
    let rounded = HeadlessSurface::render(RenderTarget::new(670.0, 380.0, 1.0), |canvas| {
        let _ = draw_media_window(canvas, &rounded_input);
    })
    .unwrap();
    assert!(pixel(&square, 0, 0).3 >= 100);
    assert!(pixel(&rounded, 0, 0).3 < pixel(&square, 0, 0).3);
    assert_eq!(layout.surface, Rect::new(0.0, 0.0, 670.0, 380.0));
}

#[test]
fn render_media_png_entry_point_is_deterministic() {
    let state = state_with_viewer();
    let style = CardStyle::default();
    let ui = UiStyle::builtin();
    let input = MediaRenderInput {
        state: &state,
        style: &style,
        ui: &ui,
        still: None,
        hover: MediaHover::default(),
        width: 670.0,
        height: 380.0,
        square_corners: false,
    };
    let target = RenderTarget::new(670.0, 380.0, 2.0);
    let first = render_media_png(&input, target).unwrap();
    let second = render_media_png(&input, target).unwrap();
    assert_eq!(first, second);
    assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
}

#[test]
fn renders_are_byte_identical_across_runs() {
    let state = state_with_viewer();
    let style = CardStyle::default();
    let ui = UiStyle::builtin();
    let input = MediaRenderInput {
        state: &state,
        style: &style,
        ui: &ui,
        still: None,
        hover: MediaHover::default(),
        width: 670.0,
        height: 380.0,
        square_corners: false,
    };
    let target = RenderTarget::new(670.0, 380.0, 2.0);
    let first = HeadlessSurface::render_png(target, |canvas| {
        draw_media_window(canvas, &input);
    })
    .unwrap();
    let second = HeadlessSurface::render_png(target, |canvas| {
        draw_media_window(canvas, &input);
    })
    .unwrap();
    assert_eq!(first, second);
    assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
}

#[test]
fn hit_map_matches_painted_regions() {
    let state = state_with_viewer();
    let (layout, _) = render(&state, MediaHover::default());
    let hits = media_hit_map(&layout);
    assert_eq!(hits.regions().len(), 2);
    let name = layout.name.unwrap();
    assert_eq!(
        hits.hit(tinshell_draw::Point::new(name.x + 1.0, name.y + 1.0)),
        Some(NAME_BUTTON)
    );
    let zoom = layout.zoom.unwrap();
    assert_eq!(
        hits.hit(tinshell_draw::Point::new(
            zoom.x + zoom.width - 1.0,
            zoom.y + 1.0
        )),
        Some(ZOOM_BUTTON)
    );
}

fn red_png() -> Vec<u8> {
    HeadlessSurface::render_png(RenderTarget::new(200.0, 100.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 200.0, 100.0),
            Paint::new(1.0, 0.0, 0.0, 1.0),
        );
    })
    .unwrap()
}

fn render_with_still(
    state: &MediaWindowState,
    still: Option<&ImageSurface>,
) -> (MediaLayout, ImageSurface) {
    let style = CardStyle::default();
    let ui = UiStyle::builtin();
    let input = MediaRenderInput {
        state,
        style: &style,
        ui: &ui,
        still,
        hover: MediaHover::default(),
        width: 670.0,
        height: 380.0,
        square_corners: false,
    };
    let mut layout = MediaLayout::default();
    let surface = HeadlessSurface::render(RenderTarget::new(670.0, 380.0, 1.0), |canvas| {
        layout = draw_media_window(canvas, &input);
    })
    .unwrap();
    (layout, surface)
}

#[test]
fn viewer_paints_a_still_fitted_and_zoomed_at_one_to_one() {
    let bytes = red_png();
    let still = tinshell_ui::decode_still(&bytes).unwrap();
    let mut state = state_with_viewer();
    state.configure(670.0, 380.0, 1.0);
    let (layout, surface) = render_with_still(&state, Some(&still));
    let picture = layout.picture.unwrap();
    assert_eq!(picture.width, 670.0);
    assert_eq!(picture.height, 335.0);
    assert_eq!(pixel(&surface, 335, 100), (255, 0, 0, 255));
    let footer = layout.footer.unwrap();
    let outside = pixel(&surface, 335, (footer.y + footer.height / 2.0) as i32);
    assert_ne!(outside, (255, 0, 0, 255));

    state.set_zoom(crate::zoom::ZoomAction::Actual);
    let (layout, surface) = render_with_still(&state, Some(&still));
    let picture = layout.picture.unwrap();
    assert_eq!((picture.width, picture.height), (200.0, 100.0));
    assert_eq!(pixel(&surface, 335, 190), (255, 0, 0, 255));
    let corner = pixel(&surface, 20, 20);
    assert_ne!(corner, (255, 0, 0, 255));
}

#[test]
fn animation_frames_paint_through_the_viewer_picture() {
    use crate::animated::{AnimatedPlayer, AnimationFrame};
    let mut state = state_with_viewer();
    state.configure(670.0, 380.0, 1.0);
    let frames = vec![
        AnimationFrame {
            delay_ms: 100,
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 255, 0, 0, 255],
        },
        AnimationFrame {
            delay_ms: 100,
            width: 2,
            height: 1,
            rgba: vec![0, 255, 0, 255, 0, 255, 0, 255],
        },
    ];
    let mut player = AnimatedPlayer::from_frames(frames, u32::MAX).unwrap();
    player.start();
    state.animation = Some(player);
    state.img_w = 2;
    state.img_h = 1;
    let (_, first) = render_with_still(&state, None);
    assert_eq!(pixel(&first, 335, 190), (255, 0, 0, 255));
    state.advance_animation(100);
    let (_, second) = render_with_still(&state, None);
    assert_eq!(pixel(&second, 335, 190), (0, 255, 0, 255));
}

fn diff_bounds(left: &ImageSurface, right: &ImageSurface) -> Option<(i32, i32, i32, i32)> {
    let width = left.width().min(right.width());
    let height = left.height().min(right.height());
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut found = false;
    let left_stride = left.stride();
    let right_stride = right.stride();
    let _ = left.with_data(|left_data| {
        let _ = right.with_data(|right_data| {
            for y in 0..height {
                for x in 0..width {
                    let lo = (y * left_stride + x * 4) as usize;
                    let ro = (y * right_stride + x * 4) as usize;
                    if left_data[lo..lo + 4] != right_data[ro..ro + 4] {
                        found = true;
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
        });
    });
    found.then_some((min_x, min_y, max_x, max_y))
}

#[test]
fn hover_glow_spreads_beyond_the_footer_label_bounds() {
    let state = state_with_viewer();
    let (layout, rest) = render(&state, MediaHover::default());
    let footer = layout.footer.unwrap();
    let (_, hover_name) = render(
        &state,
        MediaHover {
            name: true,
            zoom: false,
        },
    );
    let bounds = diff_bounds(&rest, &hover_name).expect("hover should paint");
    assert!(
        bounds.0 < layout.name.unwrap().x as i32,
        "name glow should extend left of the name button: {bounds:?}"
    );
    assert!(
        bounds.1 < footer.y as i32,
        "name glow should spill above the footer: {bounds:?}"
    );
    let (_, hover_zoom) = render(
        &state,
        MediaHover {
            name: false,
            zoom: true,
        },
    );
    let zoom_bounds = diff_bounds(&rest, &hover_zoom).expect("zoom hover should paint");
    assert!(
        zoom_bounds.1 < footer.y as i32,
        "zoom glow should spill above the footer: {zoom_bounds:?}"
    );

    let mut transport =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    transport.configure(670.0, 380.0, 1.0);
    transport.load("/tmp/song.mp3");
    transport.show_controls(0.0, 0.0);
    transport.tick_controls(150.0);
    let (transport_layout, transport_rest) = render(&transport, MediaHover::default());
    let (_, transport_hover) = render(
        &transport,
        MediaHover {
            name: false,
            zoom: true,
        },
    );
    let zoom = transport_layout.zoom.unwrap();
    let transport_bounds =
        diff_bounds(&transport_rest, &transport_hover).expect("transport zoom hover paints");
    assert!(
        transport_bounds.1 < (zoom.y + 10.0) as i32,
        "transport zoom glow should extend above the label text: {transport_bounds:?}"
    );
}

#[test]
fn transport_placeholder_paints_and_album_art_fills_the_frame() {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.load("/tmp/song.mp3");
    let (_, placeholder) = render_with_still(&state, None);
    assert!(state.placeholder_visible());
    state.apply_art_frame(Some(Frame::solid(100, 100, [0, 0, 255, 255])));
    assert!(!state.placeholder_visible());
    let (layout, art) = render_with_still(&state, None);
    let picture = layout.picture.unwrap();
    assert_eq!(picture.width, picture.height);
    assert_eq!(
        pixel(
            &art,
            (picture.x + picture.width / 2.0) as i32,
            (picture.y + 10.0) as i32
        ),
        (0, 0, 255, 255)
    );
    let mut placeholder_pixels = 0usize;
    let stride = placeholder.stride();
    let _ = placeholder.with_data(|data| {
        for y in 0..380 {
            for x in 0..670 {
                let offset = y * stride as usize + x * 4;
                if data[offset + 2] != 5 {
                    placeholder_pixels += 1;
                }
            }
        }
    });
    assert!(placeholder_pixels > 0);
}

#[test]
fn partial_controls_opacity_alpha_blends_the_overlay() {
    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.load("/tmp/song.mp3");
    state.show_controls(0.0, 0.0);
    state.tick_controls(150.0);
    let (_, full) = render_with_still(&state, None);
    state.controls.opacity = 0.5;
    let (_, half) = render_with_still(&state, None);
    state.controls.visible = false;
    let (_, hidden) = render_with_still(&state, None);
    let full_px = pixel(&full, 300, 372);
    let half_px = pixel(&half, 300, 372);
    let hidden_px = pixel(&hidden, 300, 372);
    assert_ne!(full_px, hidden_px);
    assert_ne!(half_px, hidden_px);
    assert_ne!(full_px, half_px);
}

#[test]
fn premultiplied_surface_uses_integer_premultiply_formula() {
    let frame = Frame {
        width: 2,
        height: 1,
        rgba: vec![200, 100, 50, 128, 10, 20, 30, 0],
    };
    let surface = premultiplied_surface(frame.width, frame.height, &frame.rgba).unwrap();
    assert_eq!(pixel(&surface, 0, 0), (100, 50, 25, 128));
    assert_eq!(pixel(&surface, 1, 0), (0, 0, 0, 0));

    let partial = premultiplied_surface(1, 1, &[255, 128, 7, 200]).unwrap();
    let expected = |channel: u8| ((u32::from(channel) * 200 + 127) / 255) as u8;
    assert_eq!(
        pixel(&partial, 0, 0),
        (expected(255), expected(128), expected(7), 200)
    );
}

#[test]
fn frame_premultiply_cache_reuses_matching_frame_and_rebuilds_after_apply() {
    use std::cell::Cell;
    use std::rc::Rc;

    let mut state =
        MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
    state.apply_video_frame(Some(Frame::solid(8, 6, [100, 150, 200, 128])));
    let builds = Cell::new(0);
    let key = |state: &MediaWindowState, frame: &Frame| FrameKey {
        source: frame.rgba.as_ptr() as usize,
        len: frame.rgba.len(),
        width: frame.width,
        height: frame.height,
        owner: state.frame_serial(FrameSlot::Video),
        index: 0,
    };
    let frame = state.video_frame.as_ref().unwrap();
    let first_key = key(&state, frame);
    let build = |frame: &Frame| {
        builds.set(builds.get() + 1);
        premultiplied_surface(frame.width, frame.height, &frame.rgba)
    };
    let first = state
        .cached_frame_surface(FrameSlot::Video, first_key, || build(frame))
        .unwrap();
    let second = state
        .cached_frame_surface(FrameSlot::Video, first_key, || build(frame))
        .unwrap();
    assert_eq!(builds.get(), 1);
    assert!(Rc::ptr_eq(&first, &second));

    state.apply_video_frame(Some(Frame::solid(8, 6, [1, 2, 3, 255])));
    let frame = state.video_frame.as_ref().unwrap();
    let second_key = key(&state, frame);
    let third = state
        .cached_frame_surface(FrameSlot::Video, second_key, || build(frame))
        .unwrap();
    assert_eq!(builds.get(), 2);
    assert!(!Rc::ptr_eq(&first, &third));
    assert_ne!(pixel(&first, 0, 0), pixel(&third, 0, 0));
}

fn matte_still(width: i32, height: i32) -> ImageSurface {
    let stride = Format::ARgb32.stride_for_width(width as u32).unwrap();
    let mut data = vec![0u8; stride as usize * height as usize];
    for y in 0..height {
        for x in 0..width {
            let a = if (x * 3 + y * 5) % 13 == 0 {
                0u8
            } else if (x + y) % 7 == 0 {
                128
            } else {
                255
            };
            let r = ((x * 7 + y * 11) % 256) as u8;
            let g = ((x * 13 + y * 3) % 256) as u8;
            let b = (((x * 17) ^ (y * 5)) % 256) as u8;
            let premultiply = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
            let offset = y as usize * stride as usize + x as usize * 4;
            data[offset] = premultiply(b);
            data[offset + 1] = premultiply(g);
            data[offset + 2] = premultiply(r);
            data[offset + 3] = a;
        }
    }
    ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride).unwrap()
}

#[test]
fn still_matrix_and_clip_match_the_cpu_pattern_path() {
    let still = matte_still(600, 600);
    let dest = Rect::new(2.5, 1.25, 163.3, 107.7);
    let paint = |cpu: bool| -> Vec<u8> {
        let (target, cr) = Canvas::new_surface(320, 200).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        cr.scale(2.0, 2.0);
        cr.rectangle(0.0, 0.0, 160.0, 100.0);
        cr.clip();
        if cpu {
            let scale_x = f64::from(still.width() as f32 / dest.width as f32);
            let scale_y = f64::from(still.height() as f32 / dest.height as f32);
            let origin_x = f64::from(dest.x as f32);
            let origin_y = f64::from(dest.y as f32);
            let pattern = cairo::SurfacePattern::create(&still);
            pattern.set_extend(cairo::Extend::Pad);
            pattern.set_filter(cairo::Filter::Good);
            pattern.set_matrix(cairo::Matrix::new(
                scale_x,
                0.0,
                0.0,
                scale_y,
                -origin_x * scale_x,
                -origin_y * scale_y,
            ));
            let _ = cr.save();
            let _ = cr.set_source(&pattern);
            cr.new_path();
            cr.rectangle(dest.x, dest.y, dest.width, dest.height);
            let _ = cr.fill();
            let _ = cr.restore();
        } else {
            paint_still(&canvas, &still, dest);
        }
        target.flush();
        let mut bytes = Vec::new();
        target
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    };
    assert_eq!(paint(true), paint(false));
}
