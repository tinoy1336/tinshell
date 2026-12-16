use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    println!("cargo:rustc-check-cfg=cfg(has_gstreamer)");

    let output = Command::new("pkg-config")
        .args(["--libs", "gstreamer-1.0", "gstreamer-app-1.0"])
        .output();
    let Ok(output) = output else {
        println!("cargo:warning=pkg-config unavailable; GStreamer backend disabled");
        return;
    };
    if !output.status.success() {
        println!("cargo:warning=GStreamer development libraries unavailable");
        return;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for token in stdout.split_whitespace() {
        if let Some(lib) = token.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={lib}");
        } else if let Some(path) = token.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={path}");
        } else if token == "-pthread" {
            println!("cargo:rustc-link-lib=pthread");
        }
    }
    println!("cargo:rustc-cfg=has_gstreamer");
}
