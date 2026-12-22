//! Captured notification fixture scenarios rendered through production popup
//! and centre state.

use std::collections::BTreeMap;

use tinshell_config::ConfigStore;
use tinshell_services::{NotificationAction, Urgency};

use crate::centre::CentreState;
use crate::config;
use crate::notifd::{HintValue, NotificationEntry, NotificationInput, NotificationStore};
use crate::popups::{PopupHover, PopupSurfaceState, PopupTarget};
use crate::style::NotificationStyle;

pub const NOW_MS: u64 = 1_700_000_000_000;

pub fn style() -> NotificationStyle {
    NotificationStyle::from_config(&ConfigStore::new(
        "/tmp/tinshell-notifications-v1-render-test.json",
        config::schema(),
        config::defaults(),
    ))
}

pub fn sample_entry(sample: &str, id: u32, image: Option<&str>, now_ms: u64) -> NotificationEntry {
    let now_sec = now_ms.div_euclid(1000) as i64;
    let (app_icon, summary, body, urgency, actions, category, desktop) = match sample {
        "normal" => (
            "utilities-terminal",
            "Build finished",
            "The fixture build completed with zero errors.",
            Urgency::Normal,
            vec![
                NotificationAction {
                    id: "default".into(),
                    label: "Open".into(),
                },
                NotificationAction {
                    id: "dismiss".into(),
                    label: "Dismiss".into(),
                },
            ],
            Some("device"),
            Some("harness-fixture.desktop"),
        ),
        "low" => (
            "dialog-information",
            "Background update",
            "A low priority fixture notice.",
            Urgency::Low,
            Vec::new(),
            None,
            None,
        ),
        _ => (
            "dialog-warning",
            "Battery low",
            "A critical fixture notice that stays until dismissed.",
            Urgency::Critical,
            vec![NotificationAction {
                id: "default".into(),
                label: "Open settings".into(),
            }],
            Some("device"),
            None,
        ),
    };
    let image_path = image.map(|path| {
        format!(
            "{}/../../harness/fixtures/{path}",
            env!("CARGO_MANIFEST_DIR")
        )
    });
    NotificationEntry {
        id,
        app_name: "Harness".into(),
        app_icon: app_icon.into(),
        desktop_entry: desktop.map(str::to_string),
        summary: summary.into(),
        body: body.into(),
        urgency,
        live: true,
        time: now_sec - 120,
        actions,
        hints: Default::default(),
        image: image_path,
        resident: false,
        transient: false,
        expire_timeout: -1,
        sender: None,
        category: category.map(str::to_string),
        sound_name: None,
        sound_file: None,
        suppress_sound: false,
        x: 0,
        y: 0,
    }
}

fn popup_png(
    entries: &[NotificationEntry],
    style: &NotificationStyle,
    created_ago: u64,
    now_ms: u64,
    width: f64,
    hovered: Option<crate::popups::PopupHover>,
) -> Vec<u8> {
    let mut state = PopupSurfaceState::new();
    state.resolve_images(entries, style);
    state.reconcile(entries, style, now_ms.saturating_sub(created_ago));
    state.hovered = hovered;
    let height = f64::from(state.layer_surface_height(entries, style, now_ms, width));
    state
        .render_png(entries, style, now_ms, 2.0, width, height)
        .unwrap()
}

fn centre_png(
    history: &[NotificationEntry],
    style: &NotificationStyle,
    now_sec: i64,
    grouping: bool,
    dnd: bool,
    scroll: Option<f64>,
) -> Vec<u8> {
    centre_png_state(history, style, now_sec, grouping, dnd, scroll, None, None)
}

#[allow(clippy::too_many_arguments)]
fn centre_png_state(
    history: &[NotificationEntry],
    style: &NotificationStyle,
    now_sec: i64,
    grouping: bool,
    dnd: bool,
    scroll: Option<f64>,
    hovered: Option<crate::centre::CentreHit>,
    selected: Option<u32>,
) -> Vec<u8> {
    let mut centre = CentreState::new(grouping);
    centre.sync(history, style, now_sec, 0, dnd);
    if let Some(offset) = scroll {
        centre.scroll.offset = offset;
    }
    centre.hovered_hit = hovered;
    centre.selected_id = selected;
    centre.render_png(history, style, now_sec, 2.0).unwrap()
}

pub struct Scenario {
    pub name: &'static str,
    pub png: Vec<u8>,
}

fn live_samples() -> Vec<serde_json::Value> {
    let path = format!(
        "{}/../../harness/fixtures/notifications/samples.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let bytes = std::fs::read(&path).expect("live notification samples fixture");
    let document: serde_json::Value =
        serde_json::from_slice(&bytes).expect("live notification samples JSON");
    document
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn live_input(sample: &serde_json::Value, image_path: Option<&str>) -> NotificationInput {
    let text = |key: &str| {
        sample
            .get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let actions = sample
        .get("actions")
        .and_then(serde_json::Value::as_array)
        .map(|actions| {
            actions
                .iter()
                .filter_map(|action| {
                    Some(NotificationAction {
                        id: action.get("id")?.as_str()?.to_string(),
                        label: action
                            .get("label")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut hints = BTreeMap::new();
    let urgency = match text("urgency").as_str() {
        "low" => Some(0u8),
        "critical" => Some(2u8),
        _ => None,
    };
    if let Some(value) = urgency {
        hints.insert("urgency".into(), HintValue::Byte(value));
    }
    let desktop = text("desktop_entry");
    if !desktop.is_empty() {
        hints.insert("desktop-entry".into(), HintValue::String(desktop));
    }
    if let Some(path) = image_path {
        hints.insert("image-path".into(), HintValue::String(path.to_string()));
    }
    NotificationInput {
        app_name: text("app_name"),
        app_icon: text("app_icon"),
        summary: text("summary"),
        body: text("body"),
        actions,
        hints,
        expire_timeout: -1,
        ..NotificationInput::default()
    }
}

/// Live popup states built through NotificationStore::accept, the same path
/// the daemon uses before PopupSurfaceState renders them.
pub fn live_scenarios() -> Vec<Scenario> {
    let style = style();
    let samples = live_samples();
    let image = format!(
        "{}/../../harness/fixtures/clipboard/fixture-image.png",
        env!("CARGO_MANIFEST_DIR")
    );
    let definitions: [(&'static str, &str, Option<&str>, bool); 10] = [
        (
            "notifications-popup-live-no-icon",
            "live-notify-send",
            None,
            false,
        ),
        ("notifications-popup-live-pi", "live-pi", None, false),
        (
            "notifications-popup-live-desktop-icon",
            "live-desktop",
            None,
            false,
        ),
        (
            "notifications-popup-live-app-icon",
            "live-appicon",
            None,
            false,
        ),
        (
            "notifications-popup-live-actions",
            "live-actions",
            None,
            false,
        ),
        ("notifications-popup-live-long", "live-long", None, false),
        ("notifications-popup-live-many", "live-many", None, false),
        (
            "notifications-popup-live-longsummary",
            "live-longsummary",
            None,
            false,
        ),
        (
            "notifications-popup-live-image",
            "live-image",
            Some(image.as_str()),
            false,
        ),
        (
            "notifications-popup-live-hover-close",
            "live-notify-send",
            None,
            true,
        ),
    ];
    definitions
        .into_iter()
        .map(|(name, sample_id, image_path, hover_close)| {
            let sample = samples
                .iter()
                .find(|entry| {
                    entry.get("id").and_then(serde_json::Value::as_str) == Some(sample_id)
                })
                .unwrap_or_else(|| panic!("missing live sample {sample_id}"));
            let input = live_input(sample, image_path);
            let mut store = NotificationStore::new();
            store.accept(input, NOW_MS as i64 - 120_000, &style, false, false);
            let entries: Vec<NotificationEntry> =
                store.popup_entries().into_iter().cloned().collect();
            let mut state = PopupSurfaceState::new();
            state.resolve_images(&entries, &style);
            state.reconcile(&entries, &style, NOW_MS - 200);
            if hover_close && let Some(entry) = entries.first() {
                state.hovered = Some(PopupHover {
                    card_id: entry.id,
                    target: PopupTarget::Close,
                });
            }
            let frame = state.frame(&entries, &style, NOW_MS, 0.0);
            let width = frame.column.width;
            let height = f64::from(state.layer_surface_height(&entries, &style, NOW_MS, width));
            let png = state
                .render_png(&entries, &style, NOW_MS, 2.0, width, height)
                .expect("live popup render");
            Scenario { name, png }
        })
        .collect()
}

pub fn scenarios() -> Vec<Scenario> {
    let style = style();
    let image = Some("clipboard/fixture-image.png");
    let normal = sample_entry("normal", 1, None, NOW_MS);
    let normal_img = sample_entry("normal", 1, image, NOW_MS);
    let low = sample_entry("low", 2, None, NOW_MS);
    let critical = sample_entry("critical", 3, None, NOW_MS);
    let critical_img = sample_entry("critical", 3, image, NOW_MS);
    let mut out = vec![Scenario {
        name: "notifications-popup-normal",
        png: popup_png(
            std::slice::from_ref(&normal),
            &style,
            200,
            NOW_MS,
            360.0,
            None,
        ),
    }];
    out.push(Scenario {
        name: "notifications-popup-low",
        png: popup_png(std::slice::from_ref(&low), &style, 200, NOW_MS, 377.0, None),
    });
    out.push(Scenario {
        name: "notifications-popup-critical",
        png: popup_png(
            std::slice::from_ref(&critical),
            &style,
            200,
            NOW_MS,
            360.0,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-popup-actions-hover",
        png: popup_png(
            std::slice::from_ref(&normal),
            &style,
            200,
            NOW_MS,
            360.0,
            Some(crate::popups::PopupHover {
                card_id: 1,
                target: PopupTarget::Action(0),
            }),
        ),
    });
    out.push(Scenario {
        name: "notifications-popup-image-normal",
        png: popup_png(
            std::slice::from_ref(&normal_img),
            &style,
            200,
            NOW_MS,
            445.0,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-popup-image-critical",
        png: popup_png(
            std::slice::from_ref(&critical_img),
            &style,
            200,
            NOW_MS,
            420.0,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-popup-stacked-two",
        png: popup_png(
            &[normal.clone(), low.clone()],
            &style,
            200,
            NOW_MS,
            377.0,
            None,
        ),
    });
    for (name, phase) in [
        ("notifications-popup-entrance-t0ms", 0u64),
        ("notifications-popup-entrance-t80ms", 80),
        ("notifications-popup-entrance-t160ms", 160),
        ("notifications-popup-entrance-t240ms", 240),
        ("notification-popup-in-f0-t0ms", 0),
        ("notification-popup-in-f5-t80ms", 80),
        ("notification-popup-in-f10-t160ms", 160),
        ("notification-popup-in-f15-t240ms", 240),
    ] {
        out.push(Scenario {
            name,
            png: popup_png(
                std::slice::from_ref(&normal),
                &style,
                phase,
                NOW_MS,
                360.0,
                None,
            ),
        });
    }

    let now_sec = NOW_MS.div_euclid(1000) as i64;
    out.push(Scenario {
        name: "notifications-centre-empty",
        png: centre_png(&[], &style, now_sec, true, false, None),
    });
    out.push(Scenario {
        name: "notifications-centre-populated",
        png: centre_png(
            &[normal.clone(), low.clone(), critical.clone()],
            &style,
            now_sec,
            true,
            false,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-centre-dnd-on",
        png: centre_png(
            &[normal.clone(), low.clone(), critical.clone()],
            &style,
            now_sec,
            true,
            true,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-centre-action-row",
        png: centre_png(
            std::slice::from_ref(&normal),
            &style,
            now_sec,
            true,
            false,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-centre-dnd-off",
        png: centre_png(
            std::slice::from_ref(&normal),
            &style,
            now_sec,
            true,
            false,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-centre-row-hover",
        png: centre_png(
            &[normal.clone(), low.clone(), critical.clone()],
            &style,
            now_sec,
            true,
            false,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-centre-row-selected",
        png: centre_png(
            &[normal.clone(), low.clone(), critical.clone()],
            &style,
            now_sec,
            true,
            false,
            None,
        ),
    });
    let mut normal_b = normal.clone();
    normal_b.id = 2;
    out.push(Scenario {
        name: "notifications-centre-grouped-app",
        png: centre_png(
            &[normal.clone(), normal_b],
            &style,
            now_sec,
            true,
            false,
            None,
        ),
    });
    out.push(Scenario {
        name: "notifications-centre-image-card",
        png: centre_png(
            std::slice::from_ref(&normal_img),
            &style,
            now_sec,
            true,
            false,
            None,
        ),
    });
    let mut normal_restored = normal.clone();
    normal_restored.actions.clear();
    normal_restored.live = false;
    let mut critical_restored = critical.clone();
    critical_restored.live = false;
    out.push(Scenario {
        name: "notifications-centre-persisted-restored",
        png: centre_png(
            &[normal_restored, critical_restored],
            &style,
            now_sec,
            true,
            false,
            None,
        ),
    });
    let mut scrolled = Vec::new();
    for index in 0..12u32 {
        let entry = match index % 3 {
            0 => sample_entry("normal", index + 1, None, NOW_MS),
            1 => sample_entry("low", index + 1, None, NOW_MS),
            _ => sample_entry("critical", index + 1, None, NOW_MS),
        };
        scrolled.push(entry);
    }
    out.push(Scenario {
        name: "notifications-centre-scrolled",
        png: centre_png(&scrolled, &style, now_sec, true, false, Some(160.0)),
    });
    out
}
