//! What a text box is in the middle of, for keys that send or start something.

use gpui_kit::component::input::InputEvent;
use gpui_kit::{App, Entity, EntityInputHandler, Window};

/// `ev` is an Enter that sends the box: any Enter, but not ⌘↵ (Ctrl+↵) while an input method still
/// composes. A plain Enter then goes to the input method, but ⌘↵ comes through, and the box would
/// send the letters typed so far ("xianbie") instead of the words. ⇧↵ is a new line, never a send.
pub fn sends<I: EntityInputHandler>(
    ev: &InputEvent,
    input: &Entity<I>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let InputEvent::PressEnter {
        secondary,
        shift: false,
    } = ev
    else {
        return false;
    };
    !(*secondary && input.update(cx, |i, cx| i.marked_text_range(window, cx).is_some()))
}

/// A text box has the keyboard: a key pressed now is meant for it, not for the page around it.
#[must_use]
pub fn in_box(window: &Window) -> bool {
    window.context_stack().iter().any(|c| c.contains("Input"))
}
