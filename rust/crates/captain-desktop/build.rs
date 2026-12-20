//! Declares the opt-in cfg that builds the GPUI app on Linux (cloud containers); macOS builds it always.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(captain_desktop_linux)");
}
