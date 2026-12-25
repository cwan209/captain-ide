//! Shows a web page an agent wrote inside the desktop app's window (macOS: the system's `WebKit`).
//!
//! The page is untrusted. It gets no more than a page needs to look right:
//! - files: only web files of its own folder ([`folder`]), through a scheme of its own, never `file:`;
//! - network: `https` on the internet, for the chart libraries reports load; nothing on this machine
//!   or the local network, so neither the daemon's port nor a dev server ([`fence`]);
//! - the window: it stays on its own files. A link is only reported ([`Event::Link`]), and only right
//!   after the person pressed something, for the app to open in the browser;
//! - it keeps nothing (no cookies on disk) and has no way to call the app.

pub mod fence;
pub mod folder;
#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub use mac::WebPage;

/// What a shown page has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The page has begun to show.
    Shown,
    /// The page is now at this place (`#home`; empty for its top), by `go`, a link in it or its script.
    At(String),
    /// The person clicked a link that leads out of the page's folder.
    Link(String),
    /// It could not be shown, or its process ended; the reason in the system's words.
    Failed(String),
}
