//! 撤回: under the person's newest message while Captain has not answered it. What Captain never
//! read goes away; when it had already started, it is stopped and the message stays with a note,
//! because it did read it.

use std::sync::Arc;

use gpui_kit::component::{Disableable as _, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, TestSupportExt as _, Window, div};

use super::chat::{Line, Sent};
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

/// Takes back the message with this text.
pub type OnRecall = Arc<dyn Fn(String, &mut Window, &mut App)>;

#[allow(missing_debug_implementations)] // holds a closure
pub struct Recall<'a> {
    /// The message that can be taken back, by its place in the conversation.
    pub at: Option<usize>,
    pub busy: bool,
    pub on: &'a OnRecall,
}

impl Recall<'_> {
    /// What goes under message `i`, if anything.
    pub fn under(&self, i: usize, line: &Line, cx: &App) -> Option<AnyElement> {
        if line.sent == Sent::Stopped {
            let text = t!("已停下；Captain 读过这条", "Stopped; Captain had read this");
            return Some(
                h_flex()
                    .w_full()
                    .justify_end()
                    .child(
                        div()
                            .id(SharedString::from(format!("captain-stopped-{i}")))
                            .test_support()
                            .aria_label(text)
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(text),
                    )
                    .into_any_element(),
            );
        }
        if self.at != Some(i) {
            return None;
        }
        let (on, text) = (Arc::clone(self.on), line.text.clone());
        let label = if self.busy {
            t!("撤回中…", "Taking back…")
        } else {
            t!("撤回", "Take back")
        };
        Some(
            h_flex()
                .w_full()
                .justify_end()
                .child(
                    parts::secondary("captain-recall", label, cx)
                        .xsmall()
                        .disabled(self.busy)
                        .tooltip(t!(
                            "撤回这条，文字放回输入框。Captain 已经开始做的话会停下，做过的事不会撤销",
                            "Take this message back into the input box. If Captain has started on it, it stops; what it already did stays done"
                        ))
                        .on_click(move |_, window, cx| on(text.clone(), window, cx)),
                )
                .into_any_element(),
        )
    }
}

/// The text back in the box, in front of what the person typed since.
#[must_use]
pub fn back_in_box(text: &str, typed: &str) -> String {
    if typed.trim().is_empty() {
        text.to_owned()
    } else {
        format!("{text} {typed}")
    }
}

#[cfg(test)]
mod tests {
    use super::back_in_box;

    #[test]
    fn what_was_typed_since_stays() {
        assert_eq!(back_in_box("改 README", ""), "改 README");
        assert_eq!(back_in_box("改 README", "标题"), "改 README 标题");
    }
}
