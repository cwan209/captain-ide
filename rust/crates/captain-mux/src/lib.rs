//! `captain-mux`: Captain's terminal multiplexer. Every pane is a real pty with its own emulator;
//! the server owns ptys, emulation and layout, and clients only relay bytes (as tmux and herdr do).
//! It knows nothing about tasks: the daemon decides what runs in a pane.

pub mod client;
pub mod control;
pub mod input;
pub mod layout;
pub mod pane;
pub mod persist;
pub mod proto;
pub mod pty;
pub mod render;
pub mod screen;
pub mod server;
pub mod status;
