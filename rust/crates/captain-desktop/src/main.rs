//! `captain-desktop [RUN_ID…]`: opens the window and attaches the given runs (or the live ones).

use std::process::ExitCode;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
fn main() -> ExitCode {
    captain_desktop::app::main()
}

#[cfg(not(any(target_os = "macos", captain_desktop_linux)))]
fn main() -> ExitCode {
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "captain-desktop runs on macOS (on Linux, build with RUSTFLAGS=\"--cfg captain_desktop_linux\")"
    );
    ExitCode::FAILURE
}
