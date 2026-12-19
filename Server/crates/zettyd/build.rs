//! With the `tailnet` feature, builds Zetty's Tailscale bridge (Go, in
//! `Bridge/tailnet`) into a C archive and links it. Without it, nothing.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Tailscale features the node does not use. `ts_omit_peerapiserver` keeps
/// the peer API from listening on every interface of the machine (nothing
/// listens outside Tailscale); `ts_omit_logtail` drops the log uploader,
/// whose buffer file would hold the sign-in link.
const TAGS: &str = "ts_omit_peerapiserver,ts_omit_logtail";

fn go() -> PathBuf {
    if let Some(go) = std::env::var_os("GO") {
        return PathBuf::from(go);
    }
    let on_path = std::env::var_os("PATH").map(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join("go"))
            .find(|g| g.is_file())
    });
    if let Some(Some(go)) = on_path {
        return go;
    }
    for candidate in [
        "/opt/homebrew/bin/go",
        "/usr/local/go/bin/go",
        "/usr/local/bin/go",
    ] {
        if Path::new(candidate).is_file() {
            return PathBuf::from(candidate);
        }
    }
    panic!("Go is needed to build zettyd with the tailnet feature (brew install go)");
}

fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_TAILNET");
    println!("cargo:rerun-if-env-changed=GO");
    println!("cargo:rerun-if-env-changed=TARGET_CC");
    if std::env::var_os("CARGO_FEATURE_TAILNET").is_none() {
        return;
    }
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest.join("../../../Bridge/tailnet");
    let src = src
        .canonicalize()
        .unwrap_or_else(|e| panic!("no bridge at {}: {e}", src.display()));
    for entry in std::fs::read_dir(&src).unwrap().flatten() {
        println!("cargo:rerun-if-changed={}", entry.path().display());
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        other => panic!("no Go architecture for {other}"),
    };
    let goos = match os.as_str() {
        "macos" => "darwin",
        "linux" => "linux",
        other => panic!("no Go OS for {other}"),
    };
    let mut build = Command::new(go());
    build
        .current_dir(&src)
        .args([
            "build",
            "-trimpath",
            "-tags",
            TAGS,
            "-buildmode=c-archive",
            "-o",
        ])
        .arg(out.join("libzettytailnet.a"))
        .arg(".")
        .env("GOOS", goos)
        .env("GOARCH", arch)
        .env("CGO_ENABLED", "1");
    if os == "macos" {
        build.env("MACOSX_DEPLOYMENT_TARGET", "14.0");
        // cgo's compiler must find the SDK without Xcode's environment
        // (build-server.sh clears SDKROOT and CC) and build for the target,
        // as scripts/build-tailnet-bridge.sh does for the app's bridge.
        if std::env::var_os("CC").is_none() {
            let clang_arch = if arch == "amd64" { "x86_64" } else { "arm64" };
            build.env("CC", format!("xcrun --sdk macosx clang -arch {clang_arch}"));
        }
    }
    // A Linux cross build (package-linux.sh) names the target's C compiler
    // in TARGET_CC, as the cc crate reads it; cgo needs it too.
    if os == "linux"
        && let Some(cc) = std::env::var_os("TARGET_CC")
    {
        build.env("CC", cc);
    }
    let status = build.status().expect("go build did not run");
    assert!(status.success(), "go build of Bridge/tailnet failed");

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=zettytailnet");
    if os == "macos" {
        for framework in ["CoreFoundation", "Security", "SystemConfiguration"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    println!("cargo:rustc-link-lib=resolv");
}
