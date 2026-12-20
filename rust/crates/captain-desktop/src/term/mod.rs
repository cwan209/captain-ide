//! The terminal pane: a daemon run's raw pty bytes, parsed by `captain_mux::screen::Screen`, painted
//! cell by cell. The painter and keyboard are ours (alacritty has no kitty encoder; Zed's are GPL).
//!
//! # Using it (line T's API for the task page, the Captain panel and the home page)
//!
//! - **A pane**: `cx.new(|cx| TermPane::new(title, connect, cx))`, where `connect` is a
//!   [`pane::Connect`] called once with the pane's measured size (attaching at a guessed size
//!   left stale rows):
//!   - an agent's run: `Box::new(move |c, r| Source::attach(&opts, &run_id, c, r))`. The first
//!     key takes the run over, leaving the pane hands it back (TECH_DESIGN §6.2);
//!   - Captain's own terminal: [`source::Source::attach_direct`]: keys go straight in, no
//!     take-over (Captain's pty is direct input);
//!   - a program of our own: `Source::local(&argv, c, r)` (killed with the pane);
//!   - output the owner supplies (a replay): `Source::fed()`, then `pane.feed(TermEvent, cx)`.
//!
//!   Runs attach with credit flow control (protocol 1.26.0): a pane that can't keep up gets the
//!   latest screen, never a backlog. Focus the pane with `pane.read(cx).focus_handle()`.
//! - **Inside a pane**: ⌘C / ⌘V, select with the mouse (⇧ forces selection when the program
//!   wants the mouse), wheel scrollback, ⌘F find, ⌘-click a link (http/https/mailto), OSC 52
//!   clipboard writes while focused, input methods with preedit at the caret.
//! - **Splits**: `cx.new(|_| TermSplits::new(first).with_factory(f))`; ⌘D / ⇧⌘D / ⌘W. The factory
//!   makes what a new split shows; without it splitting is off.
//! - **Input box** (optional, under a terminal): [`input_box::TermInput`] with an `OnSend` that
//!   calls `run.send` (agents) or types into the pane (local).
//! - **Closing**: drop the entity. A run detaches and is handed back; nothing keeps running for
//!   a pane nobody shows. A window GPUI doesn't draw (hidden, occluded) is not painted; output is
//!   still parsed so the screen is current when it shows again.
//! - `CAPTAIN_DESKTOP_PERF=<file>` (debug window) appends per-pane paint/echo numbers.

pub mod boxes;
pub mod cells;
pub mod holder;
pub mod keys;
pub mod link;
pub mod mouse;
pub mod palette;
pub mod perf;
pub mod reconnect;
pub mod search;
pub mod source;
pub mod split;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod input_box;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod paint;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod pane;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod splits;
