//! The app shell: routes and navigation ([`routes`]); the window frame is built on them.
//! `captain-desktop --panes [RUN_ID…]` keeps G0's terminal-grid window as a debugging entry.

pub mod routes;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod panes;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub fn main() -> std::process::ExitCode {
    panes::main()
}
