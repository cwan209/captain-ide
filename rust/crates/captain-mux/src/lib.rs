//! `captain-mux`: a pty, the terminal emulator that reads it, and the status reports programs send
//! through it. The daemon runs every agent on these and the desktop app paints its panes from them.
//! It knows nothing about tasks: the daemon decides what runs in a pty.

pub mod pty;
pub mod screen;
pub mod status;
mod style;
