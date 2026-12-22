//! Chat or terminal in the Captain panel, and ⌘J asking for the switch from anywhere. The key is
//! app-level (`app::shell`) and has no window, so it leaves a [`Wanted`] that the panel takes:
//! at once when Home is showing, or as Home is built when it was not.

use gpui_kit::{App, BorrowAppContext as _, Global};

use crate::app::nav;
use crate::app::routes::Route;
use crate::t;

/// What ⌘J asked for, until the panel takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// Pressed on Home: the other view.
    Toggle,
    /// Pressed on another page, where the panel is out of sight: the terminal, whatever it showed.
    Terminal,
}

#[derive(Debug, Default)]
pub struct Wanted(Option<Switch>);

impl Global for Wanted {}

/// ⌘J: goes Home if need be, and asks the panel there to switch.
pub fn ask(cx: &mut App) {
    let home = *nav::navigator(cx).read(cx).current() == Route::Home;
    // Home first: coming back to it focuses the cards, and the switch must focus after that.
    nav::go(Route::Home, cx);
    cx.update_default_global(|w: &mut Wanted, _| {
        w.0 = Some(if home {
            Switch::Toggle
        } else {
            Switch::Terminal
        });
    });
}

/// Taken once. Reads before it writes: writing notifies the panel that calls this.
pub fn take(cx: &mut App) -> Option<Switch> {
    let wanted = cx.try_global::<Wanted>()?.0?;
    cx.set_global(Wanted(None));
    Some(wanted)
}

/// The button switches to the other view, so it names that one.
#[must_use]
pub fn label(terminal: bool) -> &'static str {
    if terminal {
        t!("对话", "Chat")
    } else {
        t!("终端", "Terminal")
    }
}

/// The button's tooltip.
#[must_use]
pub fn tip(terminal: bool) -> &'static str {
    if terminal {
        t!("切换到对话", "Switch to the chat")
    } else {
        t!("切换到终端", "Switch to the terminal")
    }
}
