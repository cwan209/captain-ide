//! A task's state as a mark on screen: the state's shape in its tone, except a running task, which
//! spins (Luke 12/21: the still ● did not read as "working").

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, div, px};

use super::status::Status;
use crate::ui::motion;

#[must_use]
pub fn mark(status: Status, cx: &App) -> AnyElement {
    let tone = status.tone().hsla(cx);
    if status == Status::Running {
        motion::spinner(px(12.), tone)
    } else {
        div()
            .text_color(tone)
            .child(status.shape())
            .into_any_element()
    }
}
