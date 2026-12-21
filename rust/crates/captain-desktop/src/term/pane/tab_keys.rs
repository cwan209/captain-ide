//! Tab and Shift+Tab belong to the program in the pane (Claude Code completes on Tab and switches
//! modes on Shift+Tab). gpui-kit's window root binds both to moving focus, and GPUI runs key
//! bindings before any key-down listener, so the pane's encoder never saw them. A `NoAction`
//! binding in the pane's own key context out-ranks the root's, and the keys fall through to
//! `TermPane::key_down` like any other.

use gpui_kit::{App, Global, KeyBinding, NoAction};

/// The pane's key context.
pub(super) const CONTEXT: &str = "TermPane";

struct Bound;
impl Global for Bound {}

/// Binds once per app, on the first pane: every window that can show a pane (the app, the old
/// pane window, tests) gets it without its own setup step.
pub(super) fn ensure(cx: &mut App) {
    if cx.has_global::<Bound>() {
        return;
    }
    cx.set_global(Bound);
    cx.bind_keys([
        KeyBinding::new("tab", NoAction, Some(CONTEXT)),
        KeyBinding::new("shift-tab", NoAction, Some(CONTEXT)),
    ]);
}
