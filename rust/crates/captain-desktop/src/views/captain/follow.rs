//! The chat keeps its newest message in view until the person scrolls up to read.

use gpui_kit::{ScrollHandle, px};

/// Within a line of the newest message's end.
#[must_use]
pub fn at_end(scroll: &ScrollHandle) -> bool {
    scroll.offset().y <= -scroll.max_offset().y + px(40.)
}

/// Before each frame: at the end is following, however it got there. A scrollbar drag or a
/// fling sends no scroll event that lands near the end, and the chat then stayed where it was in
/// pixels when a Needs-you card narrowed the panel, in the middle of the talk (Mac mini 12/22).
/// Following goes to the end with this frame's layout: Markdown grows after it first lays out.
pub fn each_frame(scroll: &ScrollHandle, follow: &mut bool, shown: bool) {
    if !*follow && at_end(scroll) {
        *follow = true;
    }
    if *follow && shown {
        scroll.scroll_to_bottom();
    }
}
