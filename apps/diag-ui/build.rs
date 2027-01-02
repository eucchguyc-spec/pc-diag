mod brand;
#[path = "../windows_resources.rs"]
mod windows_resources;
use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=diag-ui.manifest");
    println!("cargo:rerun-if-changed=brand.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        panic!("diag-ui requires the x86_64-pc-windows-msvc toolchain for manifest embedding");
    }
    // The OS processes requireAdministrator before main or argument parsing.
    // Debug builds retain an asInvoker manifest for automated UI verification.
    windows_resources::embed("diag-ui", "pc-diag desktop diagnostics");
    let template = include_str!("diag-ui.manifest");
    let xml = if env::var("PROFILE").as_deref() == Ok("release") && !cfg!(feature = "standard-user")
    {
        template.to_string()
    } else {
        template.replace("requireAdministrator", "asInvoker")
    };
    let xml = xml.replace(
        "version=\"1.0.0.0\"",
        &format!("version=\"{}.0\"", env!("CARGO_PKG_VERSION")),
    );
    let path =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR")).join("pc-diag.manifest");
    std::fs::write(&path, xml).expect("write UAC manifest");
    for arg in ["/MANIFEST:EMBED", "/MANIFESTUAC:NO"] {
        println!("cargo:rustc-link-arg-bin=diag-ui={arg}");
    }
    println!(
        "cargo:rustc-link-arg-bin=diag-ui=/MANIFESTINPUT:{}",
        path.display()
    );
}
