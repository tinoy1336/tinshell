//! Renders the captured notification states as deterministic PNGs.

use std::fs;
use std::path::PathBuf;

use tinshell_notifications::fixture::scenarios;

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
    for scenario in scenarios() {
        if let Some(ref filter) = only
            && scenario.name != filter
        {
            continue;
        }
        let path = out.join(format!("{}.png", scenario.name));
        fs::write(&path, scenario.png)?;
        println!("{}", path.display());
    }
    Ok(())
}
