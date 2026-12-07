use std::{env, error::Error, path::PathBuf, process::Command};

use vergen_gitcl::{Emitter, Gitcl};

fn main() -> Result<(), Box<dyn Error>> {
    Emitter::default()
        .default_on_error()
        .add_instructions(&Gitcl::builder().branch(true).sha(true).dirty(true).build())?
        .emit()?;

    let refresh = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?)
        .join("refresh-git-metadata");
    println!("cargo:rerun-if-changed={}", refresh.display());
    println!("cargo:rerun-if-changed=extension/manifest.json");
    println!("cargo:rerun-if-changed=extension/background.js");
    println!("cargo:rerun-if-changed=extension/content.js");
    println!("cargo:rerun-if-changed=extension/page_bridge.js");
    println!("cargo:rerun-if-changed=extension/popup.html");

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
