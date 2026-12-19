//! Renders the captured launcher states as deterministic PNGs.

use std::fs;
use std::path::PathBuf;

use tinshell_launcher::fixture::{scenarios, store};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("/tmp/pix1-scratch/renders");
    let mut only: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = PathBuf::from(args.next().ok_or("--out needs a path")?),
            "--scenario" => only = args.next(),
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    fs::create_dir_all(&out)?;
    let store = store();
    for scenario in scenarios() {
        if let Some(ref filter) = only
            && scenario.name != filter
        {
            continue;
        }
        let png = scenario.render_png(&store)?;
        let path = out.join(format!("{}.png", scenario.name));
        fs::write(&path, png)?;
        println!("{}", path.display());
    }
    Ok(())
}
