use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use tinshell_slice::config::SliceConfig;
use tinshell_slice::entry::{EntryRequest, load_config_for, parse_run_args};
use tinshell_slice::host::run_host;
use tinshell_slice::render::{SurfaceFilter, render_all};

fn usage() -> &'static str {
    "usage:\n  tinshell-slice render --out DIR [--scale N] [--config PATH] [--surface all|dock|menu|card]\n  tinshell-slice run --isolated-dir DIR [--config PATH]\n  tinshell-slice run --production --allow-production [--config PATH]"
}

fn load_config(path: Option<&str>) -> Result<SliceConfig, String> {
    match path {
        Some(path) => {
            let text = fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
            SliceConfig::from_json(&text).map_err(|error| format!("{path}: {error}"))
        }
        None => Ok(SliceConfig::default()),
    }
}

fn parse_render_args(
    args: &[String],
) -> Result<(PathBuf, f64, Option<String>, SurfaceFilter), String> {
    let mut out = None;
    let mut scale = 2.0;
    let mut config = None;
    let mut surface = SurfaceFilter::All;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--out" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--out needs a directory".to_string())?;
                out = Some(PathBuf::from(value));
                index += 2;
            }
            "--scale" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--scale needs a number".to_string())?;
                scale = value
                    .parse::<f64>()
                    .map_err(|_| format!("invalid scale: {value}"))?;
                index += 2;
            }
            "--config" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--config needs a path".to_string())?;
                config = Some(value.clone());
                index += 2;
            }
            "--surface" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--surface needs a name".to_string())?;
                surface = match value.as_str() {
                    "all" => SurfaceFilter::All,
                    "dock" => SurfaceFilter::Dock,
                    "menu" => SurfaceFilter::Menu,
                    "card" => SurfaceFilter::Card,
                    other => return Err(format!("unknown surface: {other}")),
                };
                index += 2;
            }
            other => return Err(format!("unknown render argument: {other}")),
        }
    }
    let out = out.ok_or_else(|| "render requires --out DIR".to_string())?;
    Ok((out, scale, config, surface))
}

fn run_render(args: &[String]) -> Result<(), String> {
    let (out, scale, config_path, filter) = parse_render_args(args)?;
    let config = load_config(config_path.as_deref())?;
    let files = render_all(&out, &config, scale, filter).map_err(|error| error.to_string())?;
    for file in files {
        println!("{} {}x{}", file.path.display(), file.width, file.height);
    }
    Ok(())
}

fn run_host_entry(args: &[String]) -> Result<(), String> {
    let mut config_path = None;
    let mut entry_args = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--config" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "--config needs a path".to_string())?;
            config_path = Some(value.clone());
            index += 2;
        } else {
            entry_args.push(args[index].clone());
            index += 1;
        }
    }
    let request: EntryRequest = parse_run_args(&entry_args)?;
    let entry = request
        .resolve_system()
        .map_err(|error| error.to_string())?;
    let config = match config_path {
        Some(path) => load_config(Some(&path))?,
        None => load_config_for(&entry).map_err(|error| error.to_string())?,
    };
    entry
        .prepare_directories()
        .map_err(|error| error.to_string())?;
    println!(
        "deployment {:?} dock-namespace {} menu-namespace {} card-app-id {}",
        entry.deployment,
        entry.dock_namespace(),
        entry.menu_namespace(),
        entry.card_app_id()
    );
    run_host(&entry, &config).map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("render") => run_render(&args[1..]),
        Some("run") => run_host_entry(&args[1..]),
        Some("help") | Some("--help") | Some("-h") | None => {
            println!("{}", usage());
            return ExitCode::SUCCESS;
        }
        Some(other) => Err(format!("unknown command: {other}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tinshell-slice: {error}");
            ExitCode::FAILURE
        }
    }
}
