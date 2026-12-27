//! Wifi dock applet module.
//! Draws the connection-state glyph with overlapping download and upload rate rings, and exposes the step selector and menu model.

use std::f64::consts::PI;

use serde_json::Value;
use tinshell_draw::{Canvas, OverlapRing, Paint, TextStyleWeight};

use crate::applet::{
    Applet, AppletIcon, number_at, parse_paint, step_colour_at, step_disc_paint, step_shadow_paint,
    string_at,
};
use crate::backend::BackendUpdate;
use crate::domains::wifi::{WifiActionResult, WifiNetwork, WifiStatus};

mod config;
mod menu;
mod render;

pub use config::*;
pub use menu::*;
impl Applet for WifiApplet {
    fn key(&self) -> &'static str {
        "wifi"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        self.draw_at(icon.canvas, icon.center.0, icon.center.1, icon.size, 1.0);
    }

    fn on_backend_update(&mut self, update: &BackendUpdate) {
        if update.domain == "wifi"
            && update.member == "wifiStatus"
            && let Ok(status) = serde_json::from_value::<WifiStatus>(update.value.clone())
        {
            self.set_status(status, false);
        } else if update.domain == "network"
            && update.member == "netState"
            && let Ok(state) =
                serde_json::from_value::<crate::domains::network::NetState>(update.value.clone())
        {
            self.set_rates(WifiRates {
                down_ring: state.down_ring,
                up_ring: state.up_ring,
            });
        }
    }

    fn tick(&mut self, now_ms: u64) {
        if let Some(previous) = self.last_tick_ms {
            let elapsed = now_ms.saturating_sub(previous);
            if elapsed > 0 {
                self.tick_scan(elapsed);
            }
        }
        self.last_tick_ms = Some(now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::applet::step_disc_alpha;
    use tinshell_ui::headless::{HeadlessSurface, RenderTarget};

    fn status(enabled: bool, connected: bool, signal: i64, connectivity: &str) -> WifiStatus {
        WifiStatus {
            enabled,
            connected,
            signal,
            connectivity: connectivity.to_string(),
        }
    }

    #[test]
    fn icon_selection_follows_enabled_connection_internet_and_signal_thresholds() {
        let config = WifiConfig::default();
        let icons = &config.icons;
        assert_eq!(
            pick_icon(&status(false, false, 0, "none"), &config),
            icons.wifi_disabled
        );
        // Not connected: scanning glyph set with <=25/50/75 thresholds.
        assert_eq!(
            pick_icon(&status(true, false, 0, "full"), &config),
            icons.scanning_weak
        );
        assert_eq!(
            pick_icon(&status(true, false, 25, "full"), &config),
            icons.scanning_weak
        );
        assert_eq!(
            pick_icon(&status(true, false, 26, "full"), &config),
            icons.scanning_fair
        );
        assert_eq!(
            pick_icon(&status(true, false, 50, "full"), &config),
            icons.scanning_fair
        );
        assert_eq!(
            pick_icon(&status(true, false, 51, "full"), &config),
            icons.scanning_good
        );
        assert_eq!(
            pick_icon(&status(true, false, 75, "full"), &config),
            icons.scanning_good
        );
        assert_eq!(
            pick_icon(&status(true, false, 76, "full"), &config),
            icons.scanning_strong
        );
        // Connected with no internet (portal, limited, none) uses the no-internet set.
        for connectivity in ["portal", "limited", "none"] {
            assert_eq!(
                pick_icon(&status(true, true, 80, connectivity), &config),
                icons.no_internet_strong
            );
            assert_eq!(
                pick_icon(&status(true, true, 10, connectivity), &config),
                icons.no_internet_weak
            );
        }
        // Unknown connectivity counts as internet-capable.
        assert_eq!(
            pick_icon(&status(true, true, 60, "unknown"), &config),
            icons.connected_good
        );
        assert_eq!(
            pick_icon(&status(true, true, 60, "full"), &config),
            icons.connected_good
        );
    }

    #[test]
    fn default_config_matches_shipped_dock_values() {
        let config = WifiConfig::default();
        assert_eq!(config.layout_icon_size, 34.0);
        assert_eq!(config.ring_thickness, 2.5);
        assert_eq!(config.ring_down, Paint::new(0.38, 0.82, 0.42, 1.0));
        assert_eq!(config.ring_up, Paint::new(0.98, 0.67, 0.35, 1.0));
        assert_eq!(config.font_icon_size, 15.0);
        assert_eq!(config.wifi_floor, 100_000.0);
        assert_eq!(config.wifi_window, 30.0);
        assert_eq!(config.step_colours[0], Paint::new(0.85, 0.25, 0.25, 0.8));
        assert_eq!(config.step_colours[1], Paint::new(0.2, 0.8, 0.2, 0.9));
        assert_eq!(config.icons.wifi_disabled, "\u{f092e}");
        assert_eq!(config.icons.wifi_off, "\u{f05aa}");
        assert!(
            (step_disc_alpha(
                config.disc,
                config.backdrop_alpha,
                config.disc_over_backdrop
            ) - 0.1)
                .abs()
                < 1e-12
        );
    }

    #[test]
    fn config_parsing_overrides_named_keys_and_keeps_defaults() {
        let root = serde_json::json!({
            "layout": {"iconSize": 40},
            "fonts": {"family": "Mono", "iconSize": 18},
            "appearance": {
                "ringThickness": 3.0,
                "disc": {"rgb": [0.1, 0.2, 0.3], "alpha": 0.5},
                "backdrop": {"alpha": 0.2},
                "glyphColour": {"rgb": [1, 1, 1], "alpha": 0.8},
                "textShadow": {"rgb": [0, 0, 0], "alpha": 0.5, "offset": 2},
                "icons": {"wifiDisabled": "X"},
                "ringColours": {"wifiRate": {"down": {"rgb": [0, 1, 0], "alpha": 0.5}}},
                "wifi": {"floor": 5000, "window": 10},
                "stepColours": {"wifi": [
                    {"rgb": [1, 0, 0], "alpha": 1},
                    {"rgb": [0, 1, 0], "alpha": 1},
                    {"rgb": [0, 0, 1], "alpha": 1},
                    {"rgb": [1, 1, 1], "alpha": 1}
                ]}
            },
            "timing": {"poll": {"wifi": 1000}}
        });
        let config = WifiConfig::from_dock_config(&root);
        assert_eq!(config.layout_icon_size, 40.0);
        assert_eq!(config.font_family, "Mono");
        assert_eq!(config.font_icon_size, 18.0);
        assert_eq!(config.ring_thickness, 3.0);
        assert_eq!(config.disc, Paint::new(0.1, 0.2, 0.3, 0.5));
        assert_eq!(config.backdrop_alpha, 0.2);
        assert_eq!(config.glyph_colour, Paint::new(1.0, 1.0, 1.0, 0.8));
        assert_eq!(config.text_shadow_offset, 2.0);
        assert_eq!(config.icons.wifi_disabled, "X");
        assert_eq!(config.icons.wifi_on, "\u{f05a9}");
        assert_eq!(config.ring_down, Paint::new(0.0, 1.0, 0.0, 0.5));
        assert_eq!(config.ring_up, Paint::new(0.98, 0.67, 0.35, 1.0));
        assert_eq!(config.step_colours[2], Paint::new(0.0, 0.0, 1.0, 1.0));
        assert_eq!(config.wifi_floor, 5000.0);
        assert_eq!(config.wifi_window, 10.0);
        assert_eq!(config.poll_ms, 1000);
        // Malformed values fall back instead of panicking.
        let broken = serde_json::json!({"layout": {"iconSize": "big"}, "appearance": {"disc": {"rgb": [1, 2]}}});
        let fallback = WifiConfig::from_dock_config(&broken);
        assert_eq!(fallback.layout_icon_size, 34.0);
        assert_eq!(fallback.disc, WifiConfig::default().disc);
    }

    #[test]
    fn steps_match_labels_and_emojis() {
        let config = WifiConfig::default();
        let list = steps(&config);
        assert_eq!(list[0].label, "Disable WiFi");
        assert_eq!(list[1].label, "Enable WiFi");
        assert_eq!(list[2].label, "Scan WiFi");
        assert_eq!(list[3].label, "Open menu");
        assert_eq!(list[0].emoji, config.icons.wifi_off);
        assert_eq!(list[1].emoji, config.icons.wifi_on);
        assert_eq!(list[2].emoji, config.icons.wifi_reconnect);
        assert_eq!(list[3].emoji, config.icons.wifi_open);
    }

    #[test]
    fn step_selector_emits_commands_spin_and_close_rules() {
        let mut applet = WifiApplet::new();
        applet.set_status(status(true, true, 80, "full"), false);
        let enable = applet.on_select(1, false);
        assert_eq!(enable.commands, vec![WifiStepCommand::SetEnabled(true)]);
        assert!(enable.close);

        let scan = applet.on_select(2, false);
        assert_eq!(scan.commands, vec![WifiStepCommand::Rescan]);
        assert_eq!(scan.external_change, Some(1));
        assert_eq!(scan.spin, Some(true));
        assert!(scan.close);
        assert!(applet.scanning);

        let cancel_scan = applet.on_select(2, true);
        assert!(cancel_scan.commands.is_empty());
        assert_eq!(cancel_scan.external_change, Some(1));
        assert_eq!(cancel_scan.spin, Some(false));
        assert!(!cancel_scan.close);
        assert!(!applet.scanning);

        let open = applet.on_select(3, false);
        assert_eq!(open.commands, vec![WifiStepCommand::OpenMenu]);
        assert!(!open.close);

        let close_pinned = applet.on_select(3, true);
        assert_eq!(close_pinned.commands, vec![WifiStepCommand::CloseMenu]);
        assert!(close_pinned.close);

        // Scan step while the radio is off only reports the external step.
        let mut disabled = WifiApplet::new();
        let off_scan = disabled.on_select(2, true);
        assert!(off_scan.commands.is_empty());
        assert_eq!(off_scan.external_change, Some(0));
        assert!(!disabled.scanning);
    }

    #[test]
    fn scan_window_rearms_while_menu_scan_is_active() {
        let mut applet = WifiApplet::new();
        assert!(applet.start_scan());
        assert!(!applet.start_scan());
        assert!(applet.tick_scan(2799));
        assert!(applet.scanning);
        assert!(!applet.tick_scan(1));
        assert!(!applet.scanning);
        let scan = applet.set_menu_scan(true);
        assert_eq!(scan.spin, Some(true));
        assert!(scan.rescan);
        assert_eq!(applet.scan_remaining_ms, Some(SCAN_WINDOW_MS));
        assert!(applet.tick_scan(2800));
        assert_eq!(applet.scan_remaining_ms, Some(SCAN_WINDOW_MS));
        applet.set_menu_scan(false);
        assert!(!applet.scanning);
        assert!(!applet.menu_scan);
    }

    #[test]
    fn status_updates_hidden_and_external_step_only_when_menu_closed() {
        let mut applet = WifiApplet::new();
        assert!(applet.hidden());
        assert_eq!(applet.initial_step(), 0);
        assert_eq!(
            applet.set_status(status(true, false, 0, "none"), false),
            Some(1)
        );
        assert!(!applet.hidden());
        assert_eq!(
            applet.set_status(status(false, false, 0, "none"), true),
            None
        );
        assert!(applet.hidden());
    }

    #[test]
    fn menu_priming_and_row_building_follow_old_order() {
        let config = WifiConfig::default();
        let mut menu = WifiMenuState::new();
        // Disabled radio.
        let rows = menu.prime(Some(&status(false, false, 0, "none")), None, &config);
        assert_eq!(
            rows,
            vec![WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "WiFi is off".into(),
                    danger: false
                }
            }]
        );
        assert!(!menu.scan_spun);

        // Connected: primed row is the current network, scan spin starts.
        let mut menu = WifiMenuState::new();
        let primed = menu.prime(Some(&status(true, true, 82, "full")), Some("Home"), &config);
        assert!(menu.scan_spun);
        assert_eq!(primed.len(), 1);
        assert!(menu.build_rows(&config).iter().any(|row| matches!(
            &row.kind,
            WifiMenuRowKind::Network { ssid, active: true, emoji: Some(glyph), lock, forget, .. }
                if ssid == "Home" && glyph == &config.icons.connected_strong && !lock && *forget
        )));

        // Not connected: Scanning… until the scan lands.
        let mut menu = WifiMenuState::new();
        let primed = menu.prime(Some(&status(true, false, 0, "full")), None, &config);
        assert_eq!(
            primed,
            vec![WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "Scanning…".into(),
                    danger: false
                }
            }]
        );
        let rows = menu.build_rows(&config);
        assert_eq!(
            rows[0].kind,
            WifiMenuRowKind::Info {
                text: "Scanning…".into(),
                danger: false
            }
        );
        menu.apply_scan(Vec::new());
        assert_eq!(
            menu.build_rows(&config)[0].kind,
            WifiMenuRowKind::Info {
                text: "No networks found".into(),
                danger: false
            }
        );
    }

    #[test]
    fn menu_rows_cap_contract_puts_error_first_and_password_under_network() {
        let config = WifiConfig::default();
        let mut menu = WifiMenuState::new();
        menu.enabled = true;
        menu.connected = true;
        menu.error = Some("failed".into());
        menu.networks = vec![
            WifiNetwork {
                ssid: "Home".into(),
                signal: 80,
                security: "WPA2".into(),
                in_use: true,
            },
            WifiNetwork {
                ssid: "Office".into(),
                signal: 40,
                security: "WPA2".into(),
                in_use: false,
            },
        ];
        menu.saved = vec!["Office".into()];
        menu.connecting = Some("Office".into());
        let rows = menu.build_rows(&config);
        assert_eq!(
            rows[0].kind,
            WifiMenuRowKind::Info {
                text: "failed".into(),
                danger: true
            }
        );
        assert!(matches!(
            &rows[1].kind,
            WifiMenuRowKind::Network { ssid, active: true, lock: false, check: true, saved: false, forget: true, .. } if ssid == "Home"
        ));
        assert!(matches!(
            &rows[2].kind,
            WifiMenuRowKind::Network { ssid, emoji: None, connecting: true, lock: true, check: false, saved: true, forget: true, .. } if ssid == "Office"
        ));
        assert_eq!(rows.len(), 3);
        menu.connecting = None;
        menu.error = None;
        menu.password_for = Some("Office".into());
        menu.password_text = "secret".into();
        let rows = menu.build_rows(&config);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[2].kind,
            WifiMenuRowKind::PasswordEntry {
                ssid: "Office".into(),
                placeholder: "Password for Office".into(),
                value: "secret".into()
            }
        );
    }

    #[test]
    fn menu_connect_flow_prompts_for_password_then_shows_failure() {
        let config = WifiConfig::default();
        let mut menu = WifiMenuState::new();
        menu.apply_scan(vec![WifiNetwork {
            ssid: "Office".into(),
            signal: 60,
            security: "WPA2".into(),
            in_use: false,
        }]);
        let action = menu.click_network("Office", "WPA2").unwrap();
        assert_eq!(
            action,
            WifiMenuAction::Connect {
                ssid: "Office".into(),
                password: None
            }
        );
        assert_eq!(menu.connecting.as_deref(), Some("Office"));
        assert_eq!(
            menu.complete_connect(
                "Office",
                "WPA2",
                false,
                WifiActionResult::err("secrets were required")
            ),
            None
        );
        assert_eq!(menu.password_for.as_deref(), Some("Office"));
        assert!(menu.error.is_none());
        assert_eq!(menu.password_text, "");
        menu.set_password_text("pw".into());
        let action = menu.submit_password("Office", "pw".into()).unwrap();
        assert_eq!(
            action,
            WifiMenuAction::Connect {
                ssid: "Office".into(),
                password: Some("pw".into())
            }
        );
        assert!(menu.error.is_none());
        assert_eq!(
            menu.complete_connect(
                "Office",
                "WPA2",
                true,
                WifiActionResult::err("probe: activation failed")
            ),
            None
        );
        assert_eq!(menu.error.as_deref(), Some("probe: activation failed"));
        assert!(menu.build_rows(&config).first().is_some_and(|row| matches!(
            &row.kind,
            WifiMenuRowKind::Info { text, danger: true } if text == "probe: activation failed"
        )));
        // Success schedules the 1200 ms refresh.
        assert_eq!(
            menu.complete_connect("Office", "WPA2", true, WifiActionResult::ok()),
            Some(CONNECT_RETRY_DELAY_MS)
        );
    }

    #[test]
    fn menu_password_click_toggles_closed_and_other_rows_disconnect_and_forget() {
        let mut menu = WifiMenuState::new();
        menu.enabled = true;
        menu.networks = vec![WifiNetwork {
            ssid: "Office".into(),
            signal: 60,
            security: "WPA2".into(),
            in_use: false,
        }];
        menu.password_for = Some("Office".into());
        menu.password_text = "typed".into();
        assert_eq!(
            menu.click_network("Office", "WPA2"),
            Some(WifiMenuAction::Render)
        );
        assert_eq!(menu.password_for, None);
        assert_eq!(menu.password_text, "");

        // Presenting the password entry on an unsaved secured network prompts.
        menu.click_network("Office", "WPA2");
        menu.complete_connect("Office", "WPA2", false, WifiActionResult::err("nope"));
        assert_eq!(menu.password_for.as_deref(), Some("Office"));
        // Open secured network failure never prompts.
        assert_eq!(
            menu.complete_connect("Guest", "", false, WifiActionResult::err("nmcli exit 1")),
            None
        );
        assert_eq!(menu.error.as_deref(), Some("nmcli exit 1"));
        assert_eq!(menu.password_for.as_deref(), Some("Office"));

        assert!(menu.begin_disconnect("Home"));
        assert!(!menu.begin_disconnect("Home"));
        menu.action_watchdog_expired();
        assert_eq!(menu.connecting, None);
        assert_eq!(
            menu.complete_disconnect(WifiActionResult::err("disconnect failed (4)")),
            DISCONNECT_REFRESH_DELAY_MS
        );
        assert_eq!(menu.error.as_deref(), Some("disconnect failed (4)"));
        assert!(menu.begin_forget("Home"));
        assert_eq!(
            menu.complete_forget(WifiActionResult::err("no saved network with that SSID")),
            FORGET_REFRESH_DELAY_MS
        );
        assert_eq!(
            menu.error.as_deref(),
            Some("no saved network with that SSID")
        );
    }

    #[test]
    fn menu_snapshot_tracks_rendered_state_and_signal_tiers_only() {
        let mut menu = WifiMenuState::new();
        menu.enabled = true;
        menu.networks = vec![WifiNetwork {
            ssid: "Home".into(),
            signal: 60,
            security: "WPA2".into(),
            in_use: true,
        }];
        menu.saved = vec!["b".into(), "a".into()];
        let first = menu.snapshot();
        menu.networks[0].signal = 70; // same tier (>=50)
        assert_eq!(menu.snapshot(), first);
        menu.networks[0].signal = 80; // tier 3
        assert_ne!(menu.snapshot(), first);
        menu.saved = vec!["a".into(), "b".into()];
        assert!(menu.snapshot().contains("Home"));
    }

    #[test]
    fn prime_without_status_uses_the_refresh_fallback() {
        let config = WifiConfig::default();
        let mut menu = WifiMenuState::new();
        let rows = menu.prime(None, None, &config);
        assert_eq!(
            rows,
            vec![WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "Scanning…".into(),
                    danger: false
                }
            }]
        );
        assert!(menu.enabled);
        assert!(!menu.connected);
        assert!(menu.scan_spun);
        assert_eq!(prime_timeout_status(), refresh_timeout_status());
        assert!(prime_timeout_status().enabled);
        assert_eq!(prime_timeout_status().connectivity, "unknown");
    }

    #[test]
    fn menu_close_releases_scan_spin_once() {
        let mut menu = WifiMenuState::new();
        menu.prime(
            Some(&status(true, false, 0, "full")),
            None,
            &WifiConfig::default(),
        );
        assert!(menu.close());
        assert!(!menu.close());
    }

    #[test]
    fn draw_is_deterministic_and_changes_with_state_and_ring_fill() {
        let config = WifiConfig::default();
        let applet = WifiApplet::with_config(config);
        let target = RenderTarget::new(34.0, 34.0, 2.0);
        let png = |applet: &WifiApplet, ring_fill: f64| {
            HeadlessSurface::render_png(target, |canvas| {
                applet.draw_at(canvas, 17.0, 17.0, 34.0, ring_fill);
            })
            .unwrap()
        };
        let disabled = png(&applet, 1.0);
        assert_eq!(disabled, png(&applet, 1.0));
        assert!(disabled.starts_with(&[0x89, b'P', b'N', b'G']));
        let hidden_ring = png(&applet, 0.0);
        assert_ne!(disabled, hidden_ring);

        let mut connected = WifiApplet::with_config(WifiConfig::default());
        connected.set_status(status(true, true, 80, "full"), false);
        connected.set_rates(WifiRates {
            down_ring: 50.0,
            up_ring: 25.0,
        });
        assert_ne!(disabled, png(&connected, 1.0));

        // Disc fill uses disc alpha minus backdrop alpha over a transparent
        // test surface: a point inside the disc away from the glyph reads 0.10.
        let surface = HeadlessSurface::render(target, |canvas| {
            applet.draw_at(canvas, 17.0, 17.0, 34.0, 0.0);
        })
        .unwrap();
        let pixel = pixel_at(&surface, 34, 12);
        assert!(
            pixel.3 > 20 && pixel.3 < 30,
            "disc alpha ~= 26/255, got {pixel:?}"
        );
    }

    fn pixel_at(surface: &cairo::ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut pixel = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = (y * stride + x * 4) as usize;
                pixel = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        pixel
    }

    #[test]
    fn backend_updates_set_status_rates_and_tick_closes_scan() {
        let mut applet = WifiApplet::new();
        assert!(applet.start_scan());
        applet.on_backend_update(&BackendUpdate::new(
            "wifi",
            "wifiStatus",
            serde_json::json!({"enabled": true, "connected": true, "signal": 80, "connectivity": "full"}),
        ));
        assert!(applet.status().enabled);
        assert!(!applet.hidden());
        applet.on_backend_update(&BackendUpdate::new(
            "network",
            "netState",
            serde_json::json!({"down": 10, "up": 5, "downRing": 40, "upRing": 20}),
        ));
        assert_eq!(
            applet.rates,
            WifiRates {
                down_ring: 40.0,
                up_ring: 20.0
            }
        );
        applet.tick(1000);
        assert!(applet.scanning);
        applet.tick(1000 + SCAN_WINDOW_MS + 1);
        assert!(!applet.scanning);
    }
}
