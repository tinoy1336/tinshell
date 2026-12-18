//! Renders the captured notification states as deterministic PNGs.

use std::fs;
use std::path::{Path, PathBuf};

use tinshell_config::ConfigStore;
use tinshell_notifications::parity::{NotificationScenario, render_scenario};
use tinshell_notifications::style::NotificationStyle;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("/tmp/pix1-scratch/renders");
    let mut only: Option<String> = None;
    let mut image = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../harness/fixtures/clipboard/fixture-image.png");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = PathBuf::from(args.next().ok_or("--out needs a path")?),
            "--scenario" => only = args.next(),
            "--image" => image = PathBuf::from(args.next().ok_or("--image needs a path")?),
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    fs::create_dir_all(&out)?;
    let store = ConfigStore::new(
        "/tmp/pix1-scratch/notifications-config.json",
        tinshell_notifications::config::schema(),
        tinshell_notifications::config::defaults(),
    );
    let style = NotificationStyle::from_config(&store);
    let scenarios = [
        NotificationScenario::PopupLow,
        NotificationScenario::PopupNormal,
        NotificationScenario::PopupCritical,
        NotificationScenario::PopupImageNormal,
        NotificationScenario::PopupStackedTwo,
        NotificationScenario::CentreEmpty,
        NotificationScenario::CentrePopulated,
        NotificationScenario::CentreDndOn,
        NotificationScenario::PopupActionsHover,
        NotificationScenario::PopupImageCritical,
        NotificationScenario::CentreActionRow,
        NotificationScenario::CentreDndOff,
        NotificationScenario::CentreGroupedApp,
        NotificationScenario::CentreImageCard,
        NotificationScenario::CentrePersistedRestored,
        NotificationScenario::CentreRowHover,
        NotificationScenario::CentreRowSelected,
        NotificationScenario::CentreScrolled,
        NotificationScenario::PopupEntrance0,
        NotificationScenario::PopupEntrance80,
        NotificationScenario::PopupEntrance160,
        NotificationScenario::PopupEntrance240,
        NotificationScenario::NotificationPopupInF0,
        NotificationScenario::NotificationPopupInF5,
        NotificationScenario::NotificationPopupInF10,
        NotificationScenario::NotificationPopupInF15,
    ];
    for scenario in scenarios {
        if let Some(ref filter) = only
            && scenario.name() != filter
        {
            continue;
        }
        let png = render_scenario(scenario, &style, Some(&image))?;
        let path = out.join(format!("{}.png", scenario.name()));
        fs::write(&path, png)?;
        println!("{}", path.display());
    }
    Ok(())
}
