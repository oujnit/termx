use std::{env, error::Error, path::PathBuf, process::Command};

use vergen_gitcl::{Emitter, Gitcl};

fn main() -> Result<(), Box<dyn Error>> {
    Emitter::default()
        .default_on_error()
        .add_instructions(&Gitcl::builder().branch(true).sha(true).dirty(true).build())?
        .emit()?;

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    let refresh = out_dir.join("refresh-git-metadata");
    println!("cargo:rerun-if-changed={}", refresh.display());
    println!("cargo:rerun-if-changed=extension/manifest.json");
    println!("cargo:rerun-if-changed=extension/background.js");
    println!("cargo:rerun-if-changed=extension/content.js");
    println!("cargo:rerun-if-changed=extension/page_bridge.js");
    println!("cargo:rerun-if-changed=extension/popup.html");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/macos_card.m");
        let obj_path = out_dir.join("macos_card.o");
        let lib_path = out_dir.join("libmacos_card.a");

        let status = Command::new("clang")
            .args([
                "-c",
                "-fobjc-arc",
                "-O2",
                "-Wall",
                "-Wextra",
                "src/macos_card.m",
                "-o",
            ])
            .arg(&obj_path)
            .status()?;
        if !status.success() {
            return Err("Failed to compile src/macos_card.m with clang".into());
        }

        let _ = std::fs::remove_file(&lib_path);
        let ar_status = Command::new("ar")
            .arg("crus")
            .arg(&lib_path)
            .arg(&obj_path)
            .status()?;
        if !ar_status.success() {
            return Err("Failed to archive libmacos_card.a with ar".into());
        }

        println!("cargo:rustc-link-search=native={}", out_dir.display());
        println!("cargo:rustc-link-lib=static=macos_card");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rustc-link-lib=framework=CoreImage");
    }

    let number = Command::new("git")
        .args(["rev-list", "--first-parent", "--count", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|number| number.trim().parse::<u64>().ok());
    let source_version = number.map_or_else(
        || env!("CARGO_PKG_VERSION").to_owned(),
        |height| format!("0.1.{height}"),
    );
    let number = number.map_or_else(|| "unknown".to_owned(), |number| number.to_string());
    println!("cargo:rustc-env=TERMX_BUILD_NUMBER={number}");
    println!("cargo:rustc-env=TERMX_SOURCE_VERSION={source_version}");
    Ok(())
}
