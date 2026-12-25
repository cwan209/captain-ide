//! Shows a web page an agent wrote inside the desktop app's window (macOS: the system's `WebKit`).
//!
//! The page is untrusted. It gets no more than a page needs to look right:
//! - files: only web files of its own folder ([`folder`]), through a scheme of its own, never `file:`;
//! - network: `https` on the internet, for the chart libraries reports load; nothing on this machine
//!   or the local network, so neither the daemon's port nor a dev server ([`fence`]);
//! - the window: it stays on its own files. A link is only reported ([`Event::Link`]), and only right
//!   after the person pressed something, for the app to open in the browser;
//! - it keeps nothing (no cookies on disk) and has no way to call the app. The one script of ours that
//!   talks to the app runs in a world the page cannot reach ([`pick`]).

pub mod fence;
pub mod folder;
#[cfg(target_os = "macos")]
mod mac;
pub mod pick;

#[cfg(target_os = "macos")]
pub use mac::{WebPage, picture};

/// What a shown page has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The page has begun to show.
    Shown,
    /// All it names is there.
    Loaded,
    /// The page is now at this place (`#home`; empty for its top), by `go`, a link in it or its script.
    At(String),
    /// The person clicked a link that leads out of the page's folder.
    Link(String),
    /// The person clicked an element while picking was on; the page did not get the click.
    Picked(pick::Pick),
    /// It could not be shown, or its process ended; the reason in the system's words.
    Failed(String),
}
