//! Sample updates for the greeter applet strip.
use super::*;

impl StripState {
    /// Store one sample and open that cell's gate when data is real.
    pub fn set_sample(&mut self, name: &str, sample: StripIconSample) {
        let usable = sample.available;
        let now = self.now_ms;
        let config = self.config.clone();
        let (panel_open, panel_closing) = self.panel_open_flags(name);
        match name {
            APPLET_VOLUME => {
                let reading = sample.percent.unwrap_or(0.0);
                let kind = self.volume_kind.clone();
                if let Some(CellMotion::Volume(applet)) = self.motions.get_mut(APPLET_VOLUME) {
                    applet.apply_reading(
                        reading,
                        sample.muted,
                        usable,
                        &kind,
                        now as f64,
                        &config,
                        panel_open,
                        panel_closing,
                    );
                } else {
                    let state = VolumeState {
                        available: usable,
                        volume: reading,
                        muted: sample.muted,
                        kind: SpeakerKind::parse(&kind).unwrap_or(SpeakerKind::Speaker),
                    };
                    let applet = LiveApplet::from_volume(&state, now as f64, &config);
                    self.motions
                        .insert(APPLET_VOLUME.to_string(), CellMotion::Volume(applet));
                }
            }
            APPLET_BRIGHTNESS => {
                let reading = sample.percent.unwrap_or(0.0);
                if let Some(CellMotion::Brightness(applet)) =
                    self.motions.get_mut(APPLET_BRIGHTNESS)
                {
                    applet.apply_reading(
                        reading,
                        false,
                        usable,
                        "",
                        now as f64,
                        &config,
                        panel_open,
                        panel_closing,
                    );
                } else {
                    let applet = LiveApplet::from_brightness(reading, now as f64, &config);
                    self.motions.insert(
                        APPLET_BRIGHTNESS.to_string(),
                        CellMotion::Brightness(applet),
                    );
                }
            }
            APPLET_BATTERY => {
                let reading = sample.percent.unwrap_or(0.0);
                if let Some(CellMotion::Battery(motion)) = self.motions.get_mut(APPLET_BATTERY) {
                    update_eased_motion(
                        &mut motion.eased,
                        &mut motion.next_ms,
                        &mut motion.reading,
                        reading,
                        now,
                        &config,
                    );
                } else {
                    let mut eased = EasedValue::new();
                    eased.adopt(reading);
                    self.motions.insert(
                        APPLET_BATTERY.to_string(),
                        CellMotion::Battery(BatteryMotion {
                            reading,
                            eased,
                            next_ms: None,
                            wattage: None,
                            wattage_tick: ValueTick::new(0.5),
                        }),
                    );
                }
            }
            APPLET_PERFORMANCE => {
                let reading = sample.percent.unwrap_or(0.0);
                match self.motions.get_mut(APPLET_PERFORMANCE) {
                    Some(CellMotion::Performance(motion)) => {
                        update_eased_motion(
                            &mut motion.cpu,
                            &mut motion.cpu_next,
                            &mut motion.cpu_reading,
                            reading,
                            now,
                            &config,
                        );
                    }
                    _ => {
                        let mut cpu = EasedValue::new();
                        cpu.adopt(reading);
                        let mut ram = EasedValue::new();
                        ram.adopt(0.0);
                        self.motions.insert(
                            APPLET_PERFORMANCE.to_string(),
                            CellMotion::Performance(PerformanceMotion {
                                cpu_reading: reading,
                                ram_reading: 0.0,
                                cpu,
                                ram,
                                cpu_next: None,
                                ram_next: None,
                                temp: None,
                                temp_tick: ValueTick::new(1.0),
                            }),
                        );
                    }
                }
            }
            _ => {}
        }
        self.samples.insert(name.to_string(), sample);
        let transport_up = self.transport_up;
        if let Some(cell) = self.cell_mut(name) {
            let transport_ok = !cell.via_transport || transport_up;
            cell.gate = usable && transport_ok;
        }
        self.recompute();
    }

    pub fn set_volume_state(&mut self, available: bool, volume: f64, muted: bool, kind: &str) {
        self.volume_kind = kind.to_string();
        let glyph = if muted {
            "muted"
        } else if volume <= 0.0 {
            "silent"
        } else {
            APPLET_VOLUME
        };
        self.set_sample(
            APPLET_VOLUME,
            StripIconSample {
                available,
                percent: Some(volume),
                muted,
                glyph: Some(glyph.to_string()),
            },
        );
    }

    pub fn set_brightness_state(&mut self, screen: f64) {
        self.set_sample(
            APPLET_BRIGHTNESS,
            StripIconSample {
                available: true,
                percent: Some(screen),
                muted: false,
                glyph: None,
            },
        );
    }

    pub fn set_battery_state(&mut self, percentage: f64, status: &str, wattage: Option<f64>) {
        self.battery_status = status.to_string();
        self.set_sample(
            APPLET_BATTERY,
            StripIconSample {
                available: true,
                percent: Some(percentage),
                muted: false,
                glyph: None,
            },
        );
        let now = self.now_ms;
        let config = self.config.clone();
        if let Some(CellMotion::Battery(motion)) = self.motions.get_mut(APPLET_BATTERY) {
            let changed = motion.wattage != wattage;
            motion.wattage = wattage;
            if changed {
                motion
                    .wattage_tick
                    .update(wattage.map(f64::abs), true, now as f64, &config);
            }
        }
    }

    pub fn set_performance_ram(&mut self, ram: f64) {
        let now = self.now_ms;
        let config = self.config.clone();
        if let Some(CellMotion::Performance(motion)) = self.motions.get_mut(APPLET_PERFORMANCE) {
            update_eased_motion(
                &mut motion.ram,
                &mut motion.ram_next,
                &mut motion.ram_reading,
                ram,
                now,
                &config,
            );
        } else {
            let cpu_reading = self
                .samples
                .get(APPLET_PERFORMANCE)
                .and_then(|sample| sample.percent)
                .unwrap_or(0.0);
            let mut cpu = EasedValue::new();
            cpu.adopt(cpu_reading);
            let mut ram_eased = EasedValue::new();
            ram_eased.adopt(ram);
            self.motions.insert(
                APPLET_PERFORMANCE.to_string(),
                CellMotion::Performance(PerformanceMotion {
                    cpu_reading,
                    ram_reading: ram,
                    cpu,
                    ram: ram_eased,
                    cpu_next: None,
                    ram_next: None,
                    temp: None,
                    temp_tick: ValueTick::new(1.0),
                }),
            );
        }
    }

    pub fn set_performance_temp(&mut self, temp: Option<f64>) {
        let Some(temp) = temp.filter(|value| value.is_finite()) else {
            return;
        };
        let now = self.now_ms;
        let config = self.config.clone();
        if let Some(CellMotion::Performance(motion)) = self.motions.get_mut(APPLET_PERFORMANCE) {
            motion.temp = Some(temp);
            motion
                .temp_tick
                .update(Some(temp), true, now as f64, &config);
            return;
        }
        let cpu_reading = self
            .samples
            .get(APPLET_PERFORMANCE)
            .and_then(|sample| sample.percent)
            .unwrap_or(0.0);
        let mut cpu = EasedValue::new();
        cpu.adopt(cpu_reading);
        let mut ram = EasedValue::new();
        ram.adopt(0.0);
        let mut temp_tick = ValueTick::new(1.0);
        temp_tick.update(Some(temp), true, now as f64, &config);
        self.motions.insert(
            APPLET_PERFORMANCE.to_string(),
            CellMotion::Performance(PerformanceMotion {
                cpu_reading,
                ram_reading: 0.0,
                cpu,
                ram,
                cpu_next: None,
                ram_next: None,
                temp: Some(temp),
                temp_tick,
            }),
        );
    }

    pub fn set_performance_gpu_colour(&mut self, colour: &str) {
        self.gpu_colour = colour.to_string();
    }

    /// Apply one unwrapped MPRIS state to the media cell and playback model.
    pub fn set_media_state(&mut self, media: MediaStripState) {
        let no_player = media.no_player;
        self.media = media;
        self.set_transport(true);
        if no_player {
            self.set_deactivated(APPLET_MEDIA, true);
            self.set_sample(
                APPLET_MEDIA,
                StripIconSample {
                    available: false,
                    percent: None,
                    muted: false,
                    glyph: None,
                },
            );
            return;
        }
        self.set_deactivated(APPLET_MEDIA, false);
        let progress = self.media.progress_at(self.now_ms);
        let playing = self.media.playing;
        self.set_sample(
            APPLET_MEDIA,
            StripIconSample {
                available: true,
                percent: Some(progress * 100.0),
                muted: false,
                glyph: Some(if playing { "pause" } else { "play" }.to_string()),
            },
        );
    }

    /// Mark a first-sample probe as answered without storing a value.
    pub fn set_sample_ready(&mut self, name: &str, ready: bool) {
        let transport_up = self.transport_up;
        if let Some(cell) = self.cell_mut(name) {
            let transport_ok = !cell.via_transport || transport_up;
            cell.gate = ready && transport_ok;
        }
        self.recompute();
    }

    /// Session applets socket availability changed.
    pub fn set_transport(&mut self, up: bool) {
        self.transport_up = up;
        for cell in &mut self.cells {
            if cell.via_transport {
                cell.gate = cell.gate && up;
            }
        }
        self.recompute();
    }

    /// Park or reveal one cell through dock row policy. The power cell is
    /// never parked because its logind actions have no session dependency.
    pub fn set_row_hidden(&mut self, name: &str, hidden: bool) {
        if let Some(cell) = self.cell_mut(name) {
            cell.row_hidden = if name == APPLET_POWER { false } else { hidden };
        }
        self.recompute();
    }

    /// Deactivate one cell; the media applet uses this when no player exists.
    pub fn set_deactivated(&mut self, name: &str, deactivated: bool) {
        if let Some(cell) = self.cell_mut(name) {
            cell.deactivated = deactivated;
        }
        self.recompute();
    }
}
