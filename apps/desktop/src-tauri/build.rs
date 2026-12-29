use std::process::Command;

fn main() {
    let git_commit = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());

    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());
    let release_channel = if pkg_version.contains("-rc") {
        "release_candidate"
    } else if pkg_version.contains('-') {
        "prerelease"
    } else {
        "stable"
    };

    println!("cargo:rustc-env=RUHMANGA_GIT_COMMIT={git_commit}");
    println!("cargo:rustc-env=RUHMANGA_RELEASE_CHANNEL={release_channel}");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    tauri_build::build();
}
