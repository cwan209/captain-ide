//! A check of finished work as it goes on, and afterwards: what its verifier says and runs, read
//! from the verifier's own log (Luke 12/24: "verifier session is not visible?"). It has no terminal,
//! and nobody can write to it: a word from outside would bend its judgement.

pub mod commands;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod draw;
pub mod entries;
pub mod log;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod running;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod watch;
