//! The dialog for [`super::leftovers`]: what would be lost, and the ways on. Ids are `leftovers-*`
//! for the driver.

use std::rc::Rc;

use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, SharedString, TestSupportExt as _, Window, div};

use super::forms_view::Send;
use super::leftovers::{Left, forced, words};
use super::menu::calls::Call;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

/// Asks about `left`, which the daemon named when it refused `call`; `send` gets the forced call.
pub fn open(left: Vec<Left>, call: &Call, send: Send, window: &mut Window, cx: &mut App) {
    let words = words(call);
    let again = forced(call);
    // Its code tab lists the uncommitted files with their diffs; an archived task has no page.
    let look = left
        .iter()
        .find(|l| nav::store(cx).read(cx).data().node(&l.task_id).is_some())
        .map(|l| l.task_id.clone());
    window.open_dialog(cx, move |dialog, _, cx| {
        let muted = Tone::Muted.hsla(cx);
        let tasks = left.iter().map(|l| {
            v_flex()
                .id(SharedString::from(format!("leftovers-{}", l.task_id)))
                .test_support()
                .aria_label(SharedString::from(format!(
                    "{}: {}",
                    l.title,
                    l.lines().join(", ")
                )))
                .child(div().child(l.title.clone()))
                .children(
                    l.lines()
                        .into_iter()
                        .map(|f| div().pl_3().text_sm().text_color(muted).child(f)),
                )
        });
        let (send, again) = (Rc::clone(&send), again.clone());
        let look = look.clone().map(|id| {
            parts::primary("leftovers-look", t!("先看改动", "Look at the changes")).on_click(
                move |_, window, cx| {
                    window.close_dialog(cx);
                    let id = id.clone();
                    nav::look(
                        Route::Task {
                            id,
                            tab: TaskTab::Code,
                        },
                        cx,
                    );
                },
            )
        });
        dialog
            .title(words.title)
            .child(
                v_flex()
                    .gap_3()
                    .child(div().text_sm().child(words.text))
                    .child(
                        v_flex()
                            .id("leftovers-files")
                            .max_h_64()
                            .overflow_y_scroll()
                            .gap_2()
                            .children(tasks),
                    ),
            )
            .footer(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        parts::secondary("leftovers-cancel", t!("取消", "Cancel"), cx)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        parts::secondary("leftovers-discard", words.discard, cx).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                send(vec![again.clone()], window, cx);
                            },
                        ),
                    )
                    .children(look),
            )
    });
}
