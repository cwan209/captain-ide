//! Files dragged in from another app.

use gpui_kit::{App, DragMoveEvent, ExternalPaths, InputEvent as _, Window};

/// Makes a file dragged in from another app count as mouse input. gpui 0.3 leaves the window in
/// keyboard mode when a key was its last input (typing, then ⌘Tab to Finder); nothing counts as
/// hovered in that mode, so the drop would be lost without a word. A plain mouse move at the same
/// place ends it.
pub fn wake_mouse(e: &DragMoveEvent<ExternalPaths>, window: &mut Window, cx: &mut App) {
    if window.last_input_was_keyboard() {
        let moved = e.event.clone();
        window.defer(cx, move |window, cx| {
            window.dispatch_event(moved.to_platform_input(), cx);
        });
    }
}
