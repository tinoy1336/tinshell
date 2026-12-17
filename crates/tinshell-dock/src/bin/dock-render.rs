//! Renders deterministic dock state PNGs for inspection and harness comparison.

use std::collections::BTreeMap;
use std::path::PathBuf;

use tinshell_dock::clock::{ClockState, DialTime};
use tinshell_dock::config::{ClockLayout, ClockMode, DockConfig};
use tinshell_dock::layout::dock_geometry;
use tinshell_dock::render::{
    AppletSample, DockScene, SceneEntry, render_row_png, render_scene_png,
};
use tinshell_dock::row::DockRow;
use tinshell_dock::state::OverflowMode;

fn samples() -> BTreeMap<String, AppletSample> {
    let mut samples = BTreeMap::new();
    samples.insert("volume".into(), AppletSample::percent(72.0));
    samples.insert("brightness".into(), AppletSample::percent(60.0));
    samples.insert("workspaces".into(), AppletSample::label("3"));
    samples
}

fn write_png(out: &PathBuf, name: &str, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(out)?;
    let path = out.join(name);
    std::fs::write(&path, bytes)?;
    println!("{}", path.display());
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("/tmp/ada-scratch/dock-renders");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--out" {
            out = PathBuf::from(args.next().ok_or("--out requires a directory argument")?);
        } else {
            return Err(format!("unknown argument: {arg}").into());
        }
    }
    std::fs::create_dir_all(&out)?;
    let config = DockConfig::default();
    let time = DialTime::fixed(12, 0, 0);
    let clock = ClockState::resting(time.clone());
    let samples = samples();

    let geometry = dock_geometry("bottom-middle", &config.layout);
    let icon_size = config.layout.icon_size;
    let spacing = config.layout.spacing;
    let reference = DockScene::manual(
        &config,
        &geometry,
        vec![
            SceneEntry {
                name: "volume".into(),
                slot: 0.0,
                hidden: false,
                suppressed: false,
                appear: 1.0,
                panel_open: false,
                panel_oh: icon_size,
            },
            SceneEntry {
                name: "brightness".into(),
                slot: icon_size + spacing,
                hidden: false,
                suppressed: false,
                appear: 1.0,
                panel_open: false,
                panel_oh: icon_size,
            },
            SceneEntry {
                name: "workspaces".into(),
                slot: 2.0 * (icon_size + spacing),
                hidden: false,
                suppressed: false,
                appear: 1.0,
                panel_open: false,
                panel_oh: icon_size,
            },
        ],
        &clock,
        &samples,
    );
    write_png(
        &out,
        "dock-pill-default.png",
        &render_scene_png(&reference, 2.0)?,
    )?;

    let mut row = DockRow::new(
        config.clone(),
        "bottom-middle",
        OverflowMode::Auto,
        1440.0,
        900.0,
    );
    row.initial_layout();
    write_png(
        &out,
        "dock-default.png",
        &render_row_png(&config, &row, &clock, &samples, 2.0)?,
    )?;

    let mut reveal = DockRow::new(
        config.clone(),
        "bottom-middle",
        OverflowMode::Auto,
        1440.0,
        900.0,
    );
    reveal.initial_layout();
    reveal.begin_reveal(0.0);
    reveal.complete_session(0.0);
    write_png(
        &out,
        "dock-overflow-reveal.png",
        &render_row_png(&config, &reveal, &clock, &samples, 2.0)?,
    )?;

    let mut show = DockRow::new(
        config.clone(),
        "bottom-middle",
        OverflowMode::Show,
        1440.0,
        900.0,
    );
    show.initial_layout();
    write_png(
        &out,
        "dock-overflow-show.png",
        &render_row_png(&config, &show, &clock, &samples, 2.0)?,
    )?;

    let mut hide = DockRow::new(
        config.clone(),
        "bottom-middle",
        OverflowMode::Hide,
        1440.0,
        900.0,
    );
    hide.initial_layout();
    write_png(
        &out,
        "dock-overflow-hide.png",
        &render_row_png(&config, &hide, &clock, &samples, 2.0)?,
    )?;

    let mut moving = DockRow::new(
        config.clone(),
        "bottom-middle",
        OverflowMode::Show,
        1440.0,
        900.0,
    );
    moving.initial_layout();
    moving.enter_move_mode(0.0);
    write_png(
        &out,
        "dock-move-mode.png",
        &render_row_png(&config, &moving, &clock, &samples, 2.0)?,
    )?;

    let mut clock_row = DockRow::with_applets(
        config.clone(),
        vec!["volume".into()],
        "bottom-middle",
        OverflowMode::Show,
        1440.0,
        900.0,
    );
    clock_row.initial_layout();
    let hovering = ClockState::hovering(time.clone());
    write_png(
        &out,
        "dock-clock-hover.png",
        &render_row_png(&config, &clock_row, &hovering, &samples, 2.0)?,
    )?;
    let active = ClockState::active(time.clone());
    write_png(
        &out,
        "dock-clock-active.png",
        &render_row_png(&config, &clock_row, &active, &samples, 2.0)?,
    )?;
    write_png(
        &out,
        "dock-clock-digital-stacked.png",
        &render_row_png(&config, &clock_row, &clock, &samples, 2.0)?,
    )?;
    let mut one_line = config.clone();
    one_line.appearance.clock.digital_layout = ClockLayout::OneLine;
    write_png(
        &out,
        "dock-clock-digital-one-line.png",
        &render_row_png(&one_line, &clock_row, &clock, &samples, 2.0)?,
    )?;
    let mut analogue = config.clone();
    analogue.appearance.clock.mode = ClockMode::Analogue;
    write_png(
        &out,
        "dock-clock-analogue-stacked.png",
        &render_row_png(&analogue, &clock_row, &clock, &samples, 2.0)?,
    )?;
    let mut clean = config.clone();
    clean.appearance.clock.mode = ClockMode::Clean;
    write_png(
        &out,
        "dock-clock-clean-stacked.png",
        &render_row_png(&clean, &clock_row, &clock, &samples, 2.0)?,
    )?;
    let readout = clock.with_readout("72");
    write_png(
        &out,
        "dock-clock-transient-volume.png",
        &render_row_png(&config, &clock_row, &readout, &samples, 2.0)?,
    )?;
    for id in tinshell_dock::parity::SCENARIOS {
        if let Some(result) = tinshell_dock::parity::render_scenario(id) {
            write_png(&out, &format!("{id}.png"), &result?)?;
        }
    }
    for id in [
        "dock-menu-wifi-open",
        "dock-menu-wifi-scanning",
        "dock-menu-wifi-empty",
        "dock-menu-wifi-row-hover",
        "dock-menu-wifi-password-entry",
        "dock-menu-wifi-connected",
        "dock-menu-bluetooth-open",
        "dock-menu-bluetooth-scanning",
        "dock-menu-bluetooth-connected",
        "dock-menu-bluetooth-row-hover",
        "dock-menu-bluetooth-off",
        "dock-menu-screengrab-capture-open",
        "dock-menu-screengrab-settings-open",
        "dock-menu-screengrab-settings-row-hover",
    ] {
        if let Some(result) = tinshell_dock::menu::render_scenario(id) {
            write_png(&out, &format!("{id}.png"), &result?)?;
        }
    }
    Ok(())
}
