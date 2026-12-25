//! 撤回: under the person's newest message while Captain has not answered it. What Captain never
//! read goes away; when it had already started, it is stopped and the message stays with a note,
//! because it did read it.

use std::sync::Arc;

use gpui_kit::component::{Disableable as _, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, SharedString, TestSupportExt as _, Window, div};

use super::attach;
use super::chat::{Line, Sent};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Characters of a message named on the button.
const NAMED: usize = 12;

/// Takes back the message with this text.
pub type OnRecall = Arc<dyn Fn(String, &mut Window, &mut App)>;

#[allow(missing_debug_implementations)] // holds a closure
pub struct Recall {
    /// The message that can be taken back, by its place in the conversation, and its words.
    pub at: Option<(usize, String)>,
    /// How many messages there are.
    pub messages: usize,
    pub busy: bool,
    pub on: OnRecall,
}

impl Recall {
    /// What goes under message `i`, if anything.
    pub fn under(&self, i: usize, line: &Line, cx: &App) -> Option<AnyElement> {
        if line.sent == Sent::Stopped {
            // What it had written by then never reaches the history.
            let text = t!(
                "已停下；Quoll 读过这条，没写完的回答在「终端」里",
                "Stopped; Quoll had read this, its unfinished answer is under “Terminal”"
            );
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
        // Under the last message, where the person looks: the answer to an earlier one can push
        // theirs out of sight (Mac mini 12/22).
        if i + 1 != self.messages {
            return None;
        }
        let (at, text) = self.at.clone()?;
        let on = Arc::clone(&self.on);
        let label = if self.busy {
            t!("撤回中…", "Taking back…").to_owned()
        } else if at == i {
            t!("撤回", "Take back").to_owned()
        } else {
            tf!("撤回「{}」", "Take back “{}”", start_of(&text))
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
                            "撤回这条，文字放回输入框。Quoll 已经开始做的话会停下，做过的事不会撤销",
                            "Take this message back into the input box. If Quoll has started on it, it stops; what it already did stays done"
                        ))
                        .on_click(move |ev: &ClickEvent, window, cx| {
                            // The second half of a double click: the message before this one has
                            // the button by then, and Captain may be at work on it.
                            if ev.click_count() == 1 {
                                on(text.clone(), window, cx);
                            }
                        }),
                )
                .into_any_element(),
        )
    }
}

/// Enough of a message to know it by.
fn start_of(text: &str) -> String {
    let (words, images) = attach::pictures(text);
    let quoted = |l: &&str| l.is_empty() || l.starts_with('>');
    let own = words.lines().map(str::trim).find(|l| !quoted(l));
    let Some(line) = own else {
        let only = if images.is_empty() {
            t!("引用", "quote")
        } else {
            t!("图片", "image")
        };
        return only.to_owned();
    };
    let start: String = line.chars().take(NAMED).collect();
    if words.ends_with(&start) {
        start
    } else {
        format!("{start}…")
    }
}

/// The text back in the box, in front of what the person typed since.
#[must_use]
pub fn back_in_box(text: &str, typed: &str) -> String {
    if typed.trim().is_empty() {
        text.to_owned()
    } else {
        let lines = text.contains('\n') || typed.contains('\n');
        let gap = if lines { '\n' } else { ' ' };
        format!("{text}{gap}{typed}")
    }
}

/// The same for a message that could not be sent: behind `earlier`, the ones that came back before
/// it. Two that waited for a daemon that hung stood in the box in reverse order (real Claude, 12/24).
/// Gives the box and how much of it is messages that were not sent.
#[must_use]
pub fn not_sent_in_box(text: &str, earlier: &str, typed: &str) -> (String, usize) {
    match typed.strip_prefix(earlier).filter(|_| !earlier.is_empty()) {
        Some(rest) => {
            let all = back_in_box(earlier, text);
            let len = all.len();
            let rest = rest.trim_start();
            (back_in_box(&all, rest), len)
        }
        None => (back_in_box(text, typed), text.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::{back_in_box, not_sent_in_box, start_of};

    #[test]
    fn messages_that_were_not_sent_keep_their_order() {
        let (one, len) = not_sent_in_box("一", "", "三");
        assert_eq!((one.as_str(), &one[..len]), ("一 三", "一"));
        let (two, len) = not_sent_in_box("二", &one[..len], &one);
        assert_eq!((two.as_str(), &two[..len]), ("一 二 三", "一 二"));
        // Changed since: nobody knows any more where the first one ends.
        assert_eq!(not_sent_in_box("二", "一", "壹").0, "二 壹");
    }

    #[test]
    fn what_was_typed_since_stays() {
        assert_eq!(back_in_box("改 README", ""), "改 README");
        assert_eq!(back_in_box("改 README", "标题"), "改 README 标题");
        assert_eq!(back_in_box("一\n二", "三"), "一\n二\n三");
        // A new task's words came back on the end of the line that was typed.
        assert_eq!(back_in_box("一", "二\n三"), "一\n二\n三");
    }

    #[test]
    fn a_long_message_is_named_by_its_start() {
        assert_eq!(start_of("改 README"), "改 README");
        assert_eq!(start_of("第一行\n第二行"), "第一行…");
        assert_eq!(
            start_of("一二三四五六七八九十一二三"),
            "一二三四五六七八九十一二…"
        );
        // By the person's own words, not by the quote above them or an image's path.
        assert_eq!(start_of("> Quoll: 开始吗？\n\n先别"), "先别");
        assert_eq!(start_of("看图\n\n![image](/tmp/a.png)"), "看图");
        assert_eq!(start_of("![image](/tmp/a.png)"), "图片");
    }
}
