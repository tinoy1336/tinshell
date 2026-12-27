use crate::centre::{CentreHit, CentreState};
use crate::notifd::NotificationEntry;
use crate::test_support::style;

fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
    let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
    let (width, height) = (surface.width(), surface.height());
    let stride = surface.stride();
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    surface
        .with_data(|data| {
            for y in 0..height {
                let row = (y * stride) as usize;
                rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
            }
        })
        .unwrap();
    (width, height, rgba)
}

fn live_notify_send_centre_entries(now_ms: u64) -> Vec<NotificationEntry> {
    let now_sec = now_ms.div_euclid(1000) as i64;
    let make = |id: u32, summary: &str, body: &str| NotificationEntry {
        id,
        app_name: "notify-send".into(),
        app_icon: String::new(),
        desktop_entry: None,
        summary: summary.into(),
        body: body.into(),
        urgency: tinshell_services::Urgency::Normal,
        live: true,
        time: now_sec - 660,
        actions: Vec::new(),
        hints: Default::default(),
        image: None,
        resident: false,
        transient: false,
        expire_timeout: -1,
        sender: None,
        category: None,
        sound_name: None,
        sound_file: None,
        suppress_sound: false,
        x: 0,
        y: 0,
    };
    vec![
        make(
            1,
            "Sasha launcher probe",
            "Opening the launcher briefly to check the live 432x48 layer geometry.",
        ),
        make(
            2,
            "Sasha deploy check",
            "Restarting the tinshell shell service to load the launcher geometry.",
        ),
    ]
}

#[test]
fn live_notify_send_group_wraps_body_and_separates_header_labels() {
    let style = style();
    let now_ms = 1_700_000_000_000u64;
    let entries = live_notify_send_centre_entries(now_ms);
    let mut centre = CentreState::new(true);
    centre.sync(&entries, &style, now_ms.div_euclid(1000) as i64, 0, false);
    assert_eq!((centre.panel.width, centre.panel.height), (500.0, 312.0));
    assert_eq!(centre.card_layouts.len(), 2);
    assert_eq!(centre.card_layouts[0].2, 84.0);
    let png = centre
        .render_png(&entries, &style, now_ms.div_euclid(1000) as i64, 2.0)
        .unwrap();
    let (width, height, _) = decode(&png);
    assert_eq!((width, height), (1000, 624));
    let header = crate::parity::centre_header_rects(
        108.0,
        "notify-send",
        "Sasha launcher probe",
        "11 mins ago",
    );
    assert_eq!(header.app_name.x, 62.0);
    assert_eq!(
        header.summary.x,
        header.app_name.x + header.app_name.width + 8.0
    );
    assert_eq!(header.summary.x + header.summary.width, header.time.x - 8.0);
    assert!(header.time.x + header.time.width <= header.close.x);
}

#[test]
fn long_app_and_summary_headers_stay_inside_their_rects() {
    let header = crate::parity::centre_header_rects(
        60.0,
        "very-long-application-name-that-would-overlap-the-summary",
        "This summary is long enough to need ellipsis inside the centre card header",
        "11 mins ago",
    );
    assert!(header.app_name.width >= 24.0);
    assert!(header.summary.width >= 24.0);
    assert!((header.app_name.width - header.summary.width).abs() <= 2.0);
    assert_eq!(
        header.summary.x,
        header.app_name.x + header.app_name.width + 8.0
    );
    assert_eq!(header.summary.x + header.summary.width, header.time.x - 8.0);
    assert!(header.summary.x + header.summary.width <= header.time.x);
    assert!(header.time.x + header.time.width <= header.close.x);

    let style = style();
    let now_ms = 1_700_000_000_000u64;
    let now_sec = now_ms.div_euclid(1000) as i64;
    let mut entry = live_notify_send_centre_entries(now_ms).remove(0);
    entry.app_name = "very-long-application-name-that-would-overlap-the-summary".into();
    entry.summary =
        "This summary is long enough to need ellipsis inside the centre card header".into();
    let entries = vec![entry];
    let mut centre = CentreState::new(false);
    centre.sync(&entries, &style, now_sec, 0, false);
    let first = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
    let second = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
    assert_eq!(first, second);
    let (width, height, _) = decode(&first);
    assert_eq!((width, height), (1000, 440));
}

fn custom_entry(
    id: u32,
    app: &str,
    summary: &str,
    body: &str,
    actions: &[(&str, &str)],
) -> NotificationEntry {
    let now_sec = 1_700_000_000i64;
    NotificationEntry {
        id,
        app_name: app.into(),
        app_icon: "application-x-executable".into(),
        desktop_entry: if app.is_empty() {
            None
        } else {
            Some("fixture.desktop".into())
        },
        summary: summary.into(),
        body: body.into(),
        urgency: tinshell_services::Urgency::Normal,
        live: true,
        time: now_sec - 120,
        actions: actions
            .iter()
            .map(|(id, label)| tinshell_services::NotificationAction {
                id: (*id).into(),
                label: (*label).into(),
            })
            .collect(),
        hints: Default::default(),
        image: None,
        resident: false,
        transient: false,
        expire_timeout: -1,
        sender: None,
        category: None,
        sound_name: None,
        sound_file: None,
        suppress_sound: false,
        x: 0,
        y: 0,
    }
}

#[test]
fn single_entry_groups_each_render_their_own_card_without_headers() {
    let style = style();
    let now_sec = 1_700_000_000i64;
    let entries = vec![
        custom_entry(
            1,
            "Mozilla Thunderbird",
            "Meeting reminder",
            "Join the call.",
            &[],
        ),
        custom_entry(
            2,
            "Signal",
            "Verification code 123456",
            "Your code is 123456.",
            &[],
        ),
        custom_entry(
            3,
            "Mail Client",
            "Inbox digest",
            "Two new messages are waiting.",
            &[],
        ),
        custom_entry(
            4,
            "Complex App Name",
            "Critical warning",
            "The backup job failed.",
            &[],
        ),
    ];
    let mut centre = CentreState::new(true);
    centre.visible = true;
    centre.sync(&entries, &style, now_sec, 0, false);
    let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
    assert!(
        layout.headers.is_empty(),
        "single-entry groups have no header"
    );
    assert_eq!(layout.cards.len(), 4);
    for pair in layout.cards.windows(2) {
        assert!(pair[1].y >= pair[0].y + pair[0].height);
    }
    let second = &layout.cards[1];
    assert_eq!(
        centre.hit_test(4.0, second.y + second.height / 2.0),
        None,
        "coordinates outside the panel do not hit"
    );
    assert_eq!(
        centre.click(250.0, second.y + second.height / 2.0),
        crate::centre::CentreAction::InvokeDefault(2)
    );
    let png = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
    let (width, height, _) = decode(&png);
    assert_eq!(width, 1000);
    assert!(height > 440);
}

#[test]
fn two_multi_entry_groups_show_expanded_cards_and_a_collapsed_header() {
    let style = style();
    let now_sec = 1_700_000_000i64;
    let entries = vec![
        custom_entry(1, "Chat Application", "Alice: hello", "First body.", &[]),
        custom_entry(2, "Chat Application", "Bob: another", "Second body.", &[]),
        custom_entry(3, "Chat Application", "Carol: third", "Third body.", &[]),
        custom_entry(4, "Mail Client", "Inbox digest", "Two messages.", &[]),
        custom_entry(5, "Mail Client", "Maintenance", "Tonight.", &[]),
    ];
    let mut centre = CentreState::new(true);
    centre.visible = true;
    centre.sync(&entries, &style, now_sec, 0, false);
    let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
    assert_eq!(layout.headers.len(), 2);
    assert_eq!(layout.headers[0].key, "chat application");
    assert!(layout.headers[0].chevron_down);
    assert_eq!(layout.headers[1].key, "mail client");
    assert!(!layout.headers[1].chevron_down);
    assert_eq!(layout.cards.len(), 3, "second group stays collapsed");
    assert!(layout.headers[1].y > layout.cards[2].y + layout.cards[2].height);
    let second = layout.headers[1].y + 24.0;
    assert_eq!(
        centre.click(100.0, second),
        crate::centre::CentreAction::ToggleGroup("mail client".into())
    );
    assert_eq!(
        centre.click(460.0, second),
        crate::centre::CentreAction::ClearGroup("mail client".into())
    );
    centre.toggle_group("mail client");
    centre.sync(&entries, &style, now_sec, 0, false);
    let expanded = crate::v1_render::centre_layout(&centre, &entries, &style);
    assert_eq!(expanded.cards.len(), 2);
    assert_eq!(expanded.cards[0].entry.id, 4);
    assert_eq!(expanded.cards[1].entry.id, 5);
    assert_eq!(expanded.headers.len(), 2);
    assert!(expanded.headers[0].chevron_down);
    assert!(expanded.headers[1].chevron_down);
    let png = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
    let (width, _, _) = decode(&png);
    assert_eq!(width, 1000);
}

#[test]
fn centre_long_header_allocates_balanced_columns_and_wraps_body() {
    let style = style();
    let now_sec = 1_700_000_000i64;
    let entries = vec![custom_entry(
        1,
        "Very Long Application Name From Portal",
        "Your account security needs attention now",
        "This is a live-equivalent notification body with enough wrapping text to span several lines inside the centre card without breaking the layout or touching neighbouring rows.",
        &[("reply", "Reply"), ("archive", "Archive")],
    )];
    let mut centre = CentreState::new(true);
    centre.visible = true;
    centre.sync(&entries, &style, now_sec, 0, false);
    let header = crate::parity::centre_header_rects(
        60.0,
        "Very Long Application Name From Portal",
        "Your account security needs attention now",
        "2 mins ago",
    );
    assert_eq!(header.app_name.width, 142.0);
    assert_eq!(header.summary.width, 143.0);
    assert_eq!(header.summary.x, header.app_name.x + 142.0 + 8.0);
    let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
    assert_eq!(layout.cards[0].height, 144.0);
    assert_eq!(layout.scene_height, 228.0);
    let png = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
    let (width, height, _) = decode(&png);
    assert_eq!((width, height), (1000, 456));
}

#[test]
fn collapsed_group_retains_height_and_blank_body_until_reopened() {
    let style = style();
    let now_sec = 1_700_000_000i64;
    let long_body = "This is a live-equivalent notification body with enough wrapping text to span several lines inside the centre card without breaking the layout or touching neighbouring rows.";
    let entries = vec![
        custom_entry(
            1,
            "Very Long Application Name From Portal",
            "Your account security needs attention now",
            long_body,
            &[("reply", "Reply"), ("archive", "Archive")],
        ),
        custom_entry(
            2,
            "Very Long Application Name From Portal",
            "Second summary from the same very long application",
            "Second body text.",
            &[("reply", "Reply"), ("archive", "Archive")],
        ),
        custom_entry(
            3,
            "Very Long Application Name From Portal",
            "Third summary from the same very long application",
            "Third body text.",
            &[("reply", "Reply"), ("archive", "Archive")],
        ),
    ];
    let mut centre = CentreState::new(true);
    centre.visible = true;
    centre.sync(&entries, &style, now_sec, 0, false);
    let expanded_height = centre.panel.height;
    assert!(expanded_height > 220.0);
    centre.toggle_group("very long application name from portal");
    centre.sync(&entries, &style, now_sec, 0, false);
    let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
    assert_eq!(layout.cards.len(), 0, "collapsed cards are hidden");
    assert_eq!(layout.headers.len(), 1);
    assert!(layout.headers[0].chevron_down);
    assert_eq!(
        centre.panel.height, expanded_height,
        "panel keeps mapped height"
    );
    assert_eq!(layout.scene_height, expanded_height);
    let png = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
    let (width, height, _) = decode(&png);
    assert_eq!((width, height), (1000, expanded_height as i32 * 2));
    centre.toggle_group("very long application name from portal");
    centre.sync(&entries, &style, now_sec, 0, false);
    assert!(centre.panel.height <= expanded_height);
    assert_eq!(centre.card_layouts.len(), 3);
    assert_eq!(
        centre.click(100.0, 120.0),
        crate::centre::CentreAction::InvokeDefault(1)
    );
}

#[test]
fn mixed_single_and_multi_groups_keep_visual_order_and_hit_regions() {
    let style = style();
    let now_sec = 1_700_000_000i64;
    let entries = vec![
        custom_entry(1, "Signal", "Code 123456", "Your code is 123456.", &[]),
        custom_entry(2, "Chat Application", "Alice: hello", "First body.", &[]),
        custom_entry(3, "Chat Application", "Bob: another", "Second body.", &[]),
        custom_entry(4, "Mail Client", "Inbox digest", "Two messages.", &[]),
    ];
    let mut centre = CentreState::new(true);
    centre.visible = true;
    centre.sync(&entries, &style, now_sec, 0, false);
    let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
    assert_eq!(layout.headers.len(), 1);
    assert_eq!(layout.cards.len(), 4);
    assert_eq!(layout.cards[0].entry.id, 1);
    assert!(!layout.cards[0].in_group);
    assert!(layout.cards[1].in_group && layout.cards[2].in_group);
    assert!(!layout.cards[3].in_group);
    assert!(layout.cards[0].y < layout.headers[0].y);
    assert!(layout.headers[0].y < layout.cards[1].y);
    assert!(layout.cards[2].y < layout.cards[3].y);
    assert_eq!(
        centre.click(100.0, layout.headers[0].y + 24.0),
        crate::centre::CentreAction::ToggleGroup("chat application".into())
    );
    centre.hover_at(100.0, layout.cards[3].y + 10.0);
    assert_eq!(centre.hovered_hit, Some(CentreHit::Card { id: 4 }));
}

#[test]
fn centre_group_header_carries_representative_entry_icon_metadata() {
    let style = style();
    let now_sec = 1_700_000_000i64;
    let mut first = custom_entry(1, "Pi", "First notice", "First body.", &[]);
    first.app_icon = "firefox".into();
    first.desktop_entry = Some("fixture.desktop".into());
    let mut second = custom_entry(2, "Pi", "Second notice", "Second body.", &[]);
    second.app_icon = "dialog-warning".into();
    second.desktop_entry = None;
    let entries = vec![first, second];
    let mut centre = CentreState::new(true);
    centre.visible = true;
    centre.sync(&entries, &style, now_sec, 0, false);
    let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
    assert_eq!(layout.headers.len(), 1);
    assert_eq!(layout.headers[0].name, "Pi");
    assert_eq!(layout.headers[0].app_icon, "firefox");
    assert_eq!(
        layout.headers[0].desktop_entry.as_deref(),
        Some("fixture.desktop")
    );
}

fn first_glyph_row(png: &[u8], scale: f64, rect: crate::paint::Rect2, bg_x: f64) -> i32 {
    let (width, _height, pixels) = decode(png);
    let stride = width as usize * 4;
    let x0 = (rect.x * scale).floor() as usize;
    let x1 = ((rect.x + rect.width) * scale).ceil() as usize;
    let y0 = (rect.y * scale).floor() as usize;
    let bg_x = (bg_x * scale).floor() as usize;
    for dy in 0..((rect.height * scale).ceil() as usize) {
        let y = y0 + dy;
        if y >= _height as usize {
            break;
        }
        let bg = pixels[y * stride + bg_x * 4 + 3] as i32;
        for x in x0..x1.min(width as usize) {
            if pixels[y * stride + x * 4 + 3] as i32 - bg >= 4 {
                return dy as i32;
            }
        }
    }
    -1
}

#[test]
fn centre_body_ascenders_paint_fully_at_both_scales() {
    let style = style();
    let now_sec = 1_700_000_000i64;
    for body in [
        "Relayed light rows.",
        "Relayed light rows: tall clues lie along the top, and the wrapped body keeps every ascender visible across centre card lines.",
    ] {
        let entries = vec![custom_entry(1, "Pi", "Rows", body, &[])];
        let mut centre = CentreState::new(false);
        centre.visible = true;
        centre.sync(&entries, &style, now_sec, 0, false);
        let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
        let card = &layout.cards[0];
        let lines = crate::card::centre_body_lines(body, false).len() as f64;
        assert_eq!(card.height, 52.0 + 16.0 * lines);
        let body_rect = crate::paint::Rect2::new(40.0, card.y + 38.0, 420.0, 16.0 * lines);
        for scale in [1.0, 2.0] {
            let png = centre.render_png(&entries, &style, now_sec, scale).unwrap();
            let top = first_glyph_row(&png, scale, body_rect, 28.0);
            assert!(
                top >= 0,
                "centre body painted no glyphs for {body:?} at {scale}x"
            );
            assert!(
                f64::from(top) <= 2.5 * scale,
                "centre body first-line ascenders clipped for {body:?} at {scale}x: top row {top}"
            );
        }
    }
}

#[test]
fn centre_group_header_resolves_entry_icon_and_fallback() {
    let style = style();
    let now_sec = 1_700_000_000i64;
    let file = format!("{}/testdata/fixture-image.png", env!("CARGO_MANIFEST_DIR"));
    let render_group = |app_icon: &str, desktop_entry: Option<&str>| {
        let mut first = custom_entry(1, "Pi", "First notice", "First body.", &[]);
        first.app_icon = app_icon.into();
        first.desktop_entry = desktop_entry.map(str::to_string);
        let mut second = custom_entry(2, "Pi", "Second notice", "Second body.", &[]);
        second.app_icon = app_icon.into();
        second.desktop_entry = desktop_entry.map(str::to_string);
        let entries = vec![first, second];
        let mut centre = CentreState::new(true);
        centre.visible = true;
        centre.sync(&entries, &style, now_sec, 0, false);
        centre.render_png(&entries, &style, now_sec, 2.0).unwrap()
    };
    let raster = render_group(&file, None);
    let desktop = render_group("", Some("audio-headphones"));
    let missing = render_group("missing-icon-name", None);
    let fallback = render_group("", None);
    assert_ne!(
        raster, fallback,
        "app_icon file changes the group header icon"
    );
    assert_ne!(
        desktop, fallback,
        "desktop_entry theme name changes the group header icon"
    );
    assert_ne!(
        missing, fallback,
        "unresolved named icon uses image-missing instead of generic executable"
    );
}
