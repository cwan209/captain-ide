//! The amber "计划等你批准" bar across the top of the plan tab (TUI review card, #138): the only amber
//! on the page, because it is the one thing waiting on the person.

use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, div, relative};

use super::actions::Action;
use super::comments::Draft;
use super::model::{bar, waits_for_reply};
use super::page::PlanPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// The page's approve key (`approve.rs`), shown on the approve button.
const APPROVE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

impl PlanPage {
    /// A plan check still reading this tree: the daemon refuses approval until it reports (#806),
    /// so the bar says so instead of offering a button that fails.
    pub(super) fn checking(&self, cx: &Context<Self>) -> bool {
        self.store.read(cx).data().plan_checking(&self.data.root_id)
    }

    /// Its writer is at work with a comment of the person's unanswered: about 20 seconds passed
    /// after sending one with nothing on the page moving (Mac mini 12/22).
    fn answering(&self, cx: &Context<Self>) -> Option<String> {
        if !waits_for_reply(&self.data) {
            return None;
        }
        let d = self.store.read(cx).data();
        let root = d.node(&self.data.root_id)?;
        let leader = root
            .leader_run_id
            .as_ref()
            .and_then(|id| d.runs.get(id))
            .is_some_and(|r| r.ended_at.is_none() && r.at_work());
        if leader {
            return Some(
                t!(
                    "负责人正在处理你的评论",
                    "The leader is working on your comments"
                )
                .to_owned(),
            );
        }
        Some(
            if crate::views::captain::chat::reports_working(d) {
                t!(
                    "Captain 正在工作，会处理你的评论",
                    "Captain is at work and will take up your comments"
                )
            } else {
                // The daemon gathers them while the plan is under review (`plans/comments.rs`).
                t!(
                    "你的评论还没有回复；你停写一分钟后，会一起交给写计划的 agent。点「要求修改」马上交",
                    "No reply to your comments yet; they go to the plan's writer together once you pause for a minute, or now with “Request changes”"
                )
            }
            .to_owned(),
        )
    }

    /// Its leader is still changing the plan: right after an answer the bar offered the old plan for
    /// approval, with no word of the change under way (Mac mini 12/22).
    pub(super) fn reworking(&self, cx: &Context<Self>) -> bool {
        self.store.read(cx).data().plan_in_work(&self.data.root_id)
    }

    /// The questions shown under the bar: only while the plan is a draft. Once it runs, the task
    /// page has them.
    pub(super) fn questions(&self, cx: &Context<Self>) -> usize {
        let draft = self.data.root().is_some_and(|r| r.phase == "draft");
        if draft || self.data.review().is_some() {
            self.asks.read(cx).cards(cx).len()
        } else {
            0
        }
    }

    pub(super) fn bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let checking = self.checking(cx);
        let Some(mut b) = bar(&self.data) else {
            // Sent back, or never handed in: without a word here the page looked abandoned while
            // the leader worked on it (Mac mini 12/22).
            return (self.reworking(cx) && !checking).then(|| in_work(cx));
        };
        // Approving now would start a plan its leader is about to replace.
        let approving = self.approving(cx);
        let wait = checking || self.reworking(cx) || approving;
        if checking {
            // Nothing for the person to do yet, so no colour asks them to.
            let head = t!(
                "计划还在检查，先不用你批准",
                "The plan is being checked; no need to approve yet"
            );
            head.clone_into(&mut b.lines[0]);
            b.lines.insert(
                1,
                t!(
                    "检查完按钮就能点；检查出的问题由负责人处理",
                    "The button works once the check is done; the leader deals with what it finds"
                )
                .to_owned(),
            );
        }
        let answering = self.answering(cx);
        if let Some(line) = answering.clone().filter(|_| !checking) {
            b.lines.insert(1, line);
        }
        if approving {
            t!("已批准，马上开始", "Approved, starting now").clone_into(&mut b.lines[0]);
        } else if self.reworking(cx) && !checking {
            t!(
                "负责人还在改这份计划，它停下来后就能批准",
                "The leader is still changing this plan; you can approve once it stops"
            )
            .clone_into(&mut b.lines[0]);
        }
        // While its writer is at work there is more to come.
        let changed = !wait && !self.unread.changes.is_empty();
        if changed {
            b.lines[0] = self.unread_head();
        }
        let asked = self.questions(cx);
        if asked > 0 && !checking {
            b.lines.insert(1, asked_line(asked, wait));
        }
        let tone = if wait { Tone::Muted } else { Tone::Waiting }.hsla(cx);
        let ask = b.ask_id.clone();
        let mut lines = b.lines.iter();
        let head = lines.next().cloned().unwrap_or_default();
        Some(
            h_flex()
                .id("plan-bar")
                .test_support()
                .aria_label(SharedString::from(b.lines.join("\n")))
                .w_full()
                .flex_none()
                // A long note scrolls in here: in a small window it left no room for the plan (P18).
                .max_h(relative(0.4))
                .px_5()
                .py_3()
                .gap_4()
                .bg(tone.opacity(0.08))
                .border_b_1()
                .border_color(tone)
                .child(
                    v_flex()
                        .id("plan-bar-text")
                        .flex_1()
                        .max_h_full()
                        .overflow_y_scroll()
                        // Long lines wrap here; the buttons keep their size and stay on screen.
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_color(tone)
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child(head),
                        )
                        .children(lines.map(|l| div().text_sm().child(l.clone())))
                        .children(changed.then(|| self.unread_list(cx)))
                        .children(
                            matches!(self.drafting, Draft::SendBack(_)).then(|| self.composer(cx)),
                        ),
                )
                .child(if changed {
                    self.seen_button(cx)
                } else {
                    self.main_button(b.approve.clone(), wait, cx)
                })
                .children((b.can_send_back && !approving).then(|| {
                    parts::secondary("plan-send-back", t!("要求修改", "Request changes"), cx)
                        .flex_none()
                        .on_click(cx.listener(move |p, _, window, cx| {
                            p.start(Draft::SendBack(ask.clone()), window, cx);
                        }))
                }))
                .into_any_element(),
        )
    }

    /// 批准并开始; with decisions to change, handing those over comes first. Approving would start
    /// the plan as it is written and drop the picks without a word.
    fn main_button(&self, approve: Action, wait: bool, cx: &mut Context<Self>) -> AnyElement {
        let n = self.swapped();
        if n > 0 {
            let label = tf!(
                "交给负责人改 {n} 处",
                "Send the leader changes to make: {n}"
            );
            return parts::with_keys(
                "plan-hand-over-keys",
                parts::primary("plan-hand-over", label)
                    .disabled(wait)
                    .on_click(cx.listener(|p, _, _, cx| p.hand_over(cx))),
                t!(
                    "负责人改好后会再交上来；想直接批准，先选回推荐的",
                    "The leader changes the plan and submits it again; to approve as it is, pick the recommended options again"
                ),
                parts::key(APPROVE_KEY),
            )
            .into_any_element();
        }
        parts::with_keys(
            "plan-approve-keys",
            parts::primary("plan-approve", t!("批准并开始", "Approve and start"))
                .disabled(wait)
                .on_click(cx.listener(move |p, ev, _, cx| {
                    p.approve_pressed(approve.clone(), ev, cx);
                })),
            t!(
                "批准这份计划，开始跑",
                "Approve this plan and start the run"
            ),
            parts::key(APPROVE_KEY),
        )
        .into_any_element()
    }
}

fn asked_line(asked: usize, wait: bool) -> String {
    if wait {
        tf!(
            "还有 {asked} 个问题等你回答，就在下面",
            "Still waiting for your answer, below: {asked}"
        )
    } else {
        tf!(
            "还有 {asked} 个问题等你回答，就在下面；现在批准，就按计划现在写的开始",
            "Still waiting for your answer, below: {asked}. Approve now and it starts as the plan is written"
        )
    }
}

/// The bar of a draft whose leader is at work and has handed nothing in yet.
fn in_work(cx: &Context<PlanPage>) -> AnyElement {
    let line = t!(
        "负责人正在写这份计划，写好会交给你批准",
        "The leader is working on this plan and will hand it to you for approval"
    );
    let tone = Tone::Muted.hsla(cx);
    div()
        .id("plan-bar")
        .test_support()
        .aria_label(line)
        .w_full()
        .px_5()
        .py_3()
        .bg(tone.opacity(0.08))
        .border_b_1()
        .border_color(tone)
        .text_color(tone)
        .child(line)
        .into_any_element()
}
