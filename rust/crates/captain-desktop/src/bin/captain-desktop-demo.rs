//! G0-b component demo window (the real plan review page over a fake store, diff). Drive it with gpui-kit's driver:
//! `GPUI_KIT_DRIVER=stdin captain-desktop-demo < tests/e2e/demo.driver` (debug build, `driver`).
#[cfg(any(target_os = "macos", captain_desktop_linux))]
fn main() {
    captain_desktop::demo::run();
}

#[cfg(not(any(target_os = "macos", captain_desktop_linux)))]
fn main() {}
