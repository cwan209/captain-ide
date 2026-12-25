//! The box under a task's terminal and what a message from it does ([`super::talk`]).

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, TestSupportExt as _, div, rems};

use super::page::TaskPage;
use super::talk::{Talk, line};
use crate::t;
use crate::term::input_box::TermInput;
use crate::ui::parts;
use crate::ui::tone::Tone;

#[must_use]
pub fn view(
    talk: Talk,
    picked: bool,
    input: &Entity<TermInput>,
    page: &Entity<TaskPage>,
    cx: &App,
) -> AnyElement {
    let head = line(talk, picked).map(|text| {
        let says = div()
            .id("talk-line")
            .test_support()
            .aria_label(text)
            // In a narrow pane it takes a line of its own: beside the button it was a column of
            // one or two words a line, and the terminal above it was gone.
            .flex_grow(1.)
            .flex_basis(rems(16.))
            .min_w_0()
            .text_xs()
            .text_color(Tone::Muted.hsla(cx))
            .child(text);
        let (input, page) = (input.clone(), page.clone());
        let (words, asks) = (input.clone(), page.clone());
        h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(says)
            .when(talk == Talk::Ask, |c| {
                c.child(
                    parts::secondary(
                        "talk-reopen",
                        t!("重新打开并发送", "Reopen and send"),
                        cx,
                    )
                    .small()
                    .flex_none()
                    .tooltip(t!(
                        "任务回到待办，它接着原来的对话修改，做完重新验收",
                        "The task goes back to to-do, its agent makes the change, and it is verified again"
                    ))
                    .on_click(move |_, window, cx| {
                        let text = input.update(cx, |i, cx| i.take(window, cx));
                        page.update(cx, |p, cx| match text {
                            Some(text) => p.send_input(text, true, window, cx),
                            None => p.say(
                                t!("先在输入框里写要改什么", "Write what to change in the box first")
                                    .into(),
                                false,
                                cx,
                            ),
                        });
                    }),
                )
            })
            // To go on without a word there was only the right-click menu (real Claude, 12/25).
            .when(talk == Talk::Continue, |c| {
                c.child(
                    parts::secondary("talk-go-on", t!("接着做", "Go on"), cx)
                        .small()
                        .flex_none()
                        .on_click(move |ev, window, cx| {
                            // The second half of a double click told the agent to go on once more.
                            if ev.click_count() > 1 {
                                return;
                            }
                            let text = words.update(cx, |i, cx| i.take(window, cx));
                            let text = text.unwrap_or_else(|| t!("接着做", "Go on").to_owned());
                            asks.update(cx, |p, cx| p.send_input(text, false, window, cx));
                        }),
                )
            })
    });
    v_flex()
        .p_1()
        .gap_1()
        .children(head)
        .child(input.clone())
        .into_any_element()
}

/// A login shell started in `dir` (the run's worktree). The directory is passed as an argument,
/// never spliced into the script, so odd characters in a path can't run as commands.
pub(super) fn shell_in(dir: &str) -> Vec<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_owned());
    if dir.is_empty() {
        return vec![shell, "-l".into()];
    }
    vec![
        "/bin/sh".into(),
        "-c".into(),
        "cd \"$1\" && exec \"$2\" -l".into(),
        "sh".into(),
        dir.to_owned(),
        shell,
    ]
}
