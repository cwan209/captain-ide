//! What a text box is in the middle of, for keys that send or start something.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::{App, Entity, EntityInputHandler, Styled as _, Window, px};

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

/// The key context of a web page an agent made: it has text boxes of its own, and what it does with a
/// key is not known here.
pub const PAGE: &str = "WebPage";

/// A text box or a web page has the keyboard: a key pressed now is meant for it, not for the page
/// around it.
#[must_use]
pub fn in_box(window: &Window) -> bool {
    let stack = window.context_stack();
    stack
        .iter()
        .any(|c| c.contains("Input") || c.contains(PAGE))
}

/// The box of `state`, as tall as a one-line `Input` while it holds one line. A `Textarea` of the
/// normal size is 6 px taller, so the small one gets the missing padding; the text is the same size.
#[must_use]
pub fn one_line_tall(state: &Entity<TextareaState>) -> Textarea {
    Textarea::new(state).small().px(px(2.)).py(px(3.))
}
