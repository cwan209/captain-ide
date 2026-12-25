//! A web page an agent made, shown in place: Luke 12/25, so that a report or a site needs no switch to
//! the browser. What the page may do is `captain_web`'s part.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod host;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
