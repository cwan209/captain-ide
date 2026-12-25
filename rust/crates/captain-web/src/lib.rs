//! What a web page an agent wrote may do when the desktop app shows it in its window. The view itself
//! comes next.
//!
//! The page is untrusted. It gets no more than a page needs to look right:
//! - files: only web files of its own folder ([`folder`]), through a scheme of its own, never `file:`;
//! - network: `https` on the internet, for the chart libraries reports load; nothing on this machine
//!   or the local network, so neither the daemon's port nor a dev server ([`fence`]);
//! - the window: it stays on its own files. A link is opened in the browser, and only when the
//!   person clicked it;
//! - it keeps nothing (no cookies on disk) and has no way to call the app.

pub mod fence;
pub mod folder;
