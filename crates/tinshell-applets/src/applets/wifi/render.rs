use super::*;

impl WifiApplet {
    pub fn new() -> Self {
        Self::with_config(WifiConfig::default())
    }

    pub fn with_config(config: WifiConfig) -> Self {
        Self {
            config,
            status: WifiStatus::default(),
            rates: WifiRates::default(),
            scanning: false,
            menu_scan: false,
            scan_remaining_ms: None,
            last_tick_ms: None,
        }
    }

    pub fn config(&self) -> &WifiConfig {
        &self.config
    }

    pub fn status(&self) -> &WifiStatus {
        &self.status
    }

    /// Replace the current status. Returns the external step change the host
    /// should apply, unless the menu is open (`menu_open`).
    pub fn set_status(&mut self, status: WifiStatus, menu_open: bool) -> Option<u8> {
        let enabled = status.enabled;
        self.status = status;
        if menu_open {
            None
        } else {
            Some(if enabled { 1 } else { 0 })
        }
    }

    pub fn set_rates(&mut self, rates: WifiRates) {
        self.rates = rates;
    }

    pub fn initial_step(&self) -> u8 {
        if self.status.enabled { 1 } else { 0 }
    }

    pub fn hidden(&self) -> bool {
        !self.status.enabled
    }

    pub fn step_colour(&self, index: usize) -> Paint {
        step_colour_at(&self.config.step_colours, index)
    }

    pub fn start_scan(&mut self) -> bool {
        if self.scanning {
            return false;
        }
        self.scanning = true;
        self.scan_remaining_ms = Some(self.config.scan_window_ms);
        true
    }

    pub fn stop_scan(&mut self) -> bool {
        self.menu_scan = false;
        let was_scanning = self.scanning || self.scan_remaining_ms.is_some();
        self.scanning = false;
        self.scan_remaining_ms = None;
        was_scanning
    }

    /// Report whether the wifi menu wants the scan glyph spinning. A new scan
    /// also fires a rescan request.
    pub fn set_menu_scan(&mut self, on: bool) -> WifiMenuScanEffect {
        if on {
            self.menu_scan = true;
            if self.start_scan() {
                WifiMenuScanEffect {
                    spin: Some(true),
                    rescan: true,
                }
            } else {
                WifiMenuScanEffect {
                    spin: None,
                    rescan: false,
                }
            }
        } else {
            self.stop_scan();
            WifiMenuScanEffect {
                spin: None,
                rescan: false,
            }
        }
    }

    /// Advance the scan spinner window. Returns true while the spin remains
    /// active, false when it stopped.
    pub fn tick_scan(&mut self, elapsed_ms: u64) -> bool {
        let Some(remaining) = self.scan_remaining_ms else {
            return false;
        };
        let left = remaining.saturating_sub(elapsed_ms);
        if left > 0 {
            self.scan_remaining_ms = Some(left);
            return true;
        }
        if self.menu_scan {
            self.scan_remaining_ms = Some(self.config.scan_window_ms);
            return true;
        }
        self.stop_scan();
        false
    }

    /// Run the step selector. `pinned` means the wifi menu is open, which
    /// keeps enable/disable/reconnect from closing the panel.
    pub fn on_select(&mut self, step: u8, pinned: bool) -> WifiStepEffect {
        let mut effect = WifiStepEffect {
            commands: Vec::new(),
            close: false,
            external_change: None,
            spin: None,
        };
        match step {
            0 => effect.commands.push(WifiStepCommand::SetEnabled(false)),
            1 => effect.commands.push(WifiStepCommand::SetEnabled(true)),
            2 => {
                if self.status.enabled {
                    if self.scanning {
                        self.stop_scan();
                        effect.spin = Some(false);
                    } else {
                        self.start_scan();
                        effect.commands.push(WifiStepCommand::Rescan);
                        effect.spin = Some(true);
                    }
                }
                effect.external_change = Some(self.initial_step());
            }
            3 => {
                if pinned {
                    effect.commands.push(WifiStepCommand::CloseMenu);
                    effect.close = true;
                } else {
                    effect.commands.push(WifiStepCommand::OpenMenu);
                }
            }
            _ => {}
        }
        if step != 3 && !pinned {
            effect.close = true;
        }
        effect
    }

    /// Draw the applet icon at the given centre and box size.
    pub fn draw_at(&self, canvas: &Canvas, cx: f64, cy: f64, size: f64, ring_fill: f64) {
        let ring_fill = ring_fill.clamp(0.0, 1.0);
        let radius = size / 2.0;
        canvas.fill_circle(
            cx,
            cy,
            radius,
            step_disc_paint(
                self.config.disc,
                self.config.backdrop_alpha,
                self.config.disc_over_backdrop,
            ),
        );
        if ring_fill > 0.001 {
            let thickness = self.config.ring_thickness;
            let ring_radius = (self.config.layout_icon_size - thickness) / 2.0;
            let rings = [
                OverlapRing {
                    value: self.rates.down_ring,
                    colour: self.config.ring_down,
                    radius_offset: 0.0,
                    thickness: None,
                },
                OverlapRing {
                    value: self.rates.up_ring,
                    colour: self.config.ring_up,
                    radius_offset: 0.0,
                    thickness: None,
                },
            ];
            canvas.draw_overlap_rings(
                tinshell_draw::Point::new(cx, cy),
                ring_radius,
                thickness,
                &rings,
                ring_fill,
                -PI / 2.0,
            );
        }
        let glyph = pick_icon(&self.status, &self.config);
        let glyph_colour = self
            .config
            .glyph_colour
            .with_alpha(self.config.glyph_colour.a * ring_fill);
        let shadow_alpha = self.config.text_shadow.a * ring_fill;
        let shadow = (
            step_shadow_paint(self.config.text_shadow, shadow_alpha),
            self.config.text_shadow_offset,
        );
        let _ = canvas.draw_glyph(
            cx,
            cy,
            &glyph,
            &tinshell_draw::GlyphStyle {
                family: &self.config.font_family,
                size_px: self.config.font_icon_size,
                colour: glyph_colour,
                weight: TextStyleWeight::Normal,
                shadow: Some(shadow),
            },
        );
    }
}

impl Default for WifiApplet {
    fn default() -> Self {
        Self::new()
    }
}
