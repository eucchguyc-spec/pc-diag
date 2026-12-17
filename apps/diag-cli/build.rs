#[path = "../diag-ui/brand.rs"]
mod brand;
#[path = "../windows_resources.rs"]
mod windows_resources;
fn main() {
    println!("cargo:rerun-if-changed=../diag-ui/brand.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        windows_resources::embed("diag-cli", "pc-diag command-line diagnostics");
    }
}
