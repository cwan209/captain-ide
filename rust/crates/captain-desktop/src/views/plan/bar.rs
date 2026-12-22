//! The red "计划等你批准" bar across the top of the plan tab (TUI review card, #138): the only red
//! on the page, because it is the one thing waiting on the person.

use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, div};

use super::comments::Draft;
use super::model::bar;
use super::page::PlanPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// The page's approve key (`PlanPage::key`), shown on the approve button.
const APPROVE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

impl PlanPage {
    /// A plan check still reading this tree: the daemon refuses approval until it reports (#806),
    /// so the bar says so instead of offering a button that fails.
    pub(super) fn checking(&self, cx: &Context<Self>) -> bool {
        let d = self.store.read(cx).data();
        d.runs.values().any(|r| {
            r.purpose.as_deref() == Some("plan_check")
                && r.ended_at.is_none()
                && r.task_id
                    .as_deref()
                    .is_some_and(|t| d.root_of(t) == self.data.root_id)
        })
    }

    /// Its writer is at work with a comment of the person's unanswered: about 20 seconds passed
    /// after sending one with nothing on the page moving (Mac mini 12/22).
    fn answering(&self, cx: &Context<Self>) -> Option<String> {
        let waits = self
            .data
            .threads
            .iter()
            .any(|t| !t.resolved() && t.comments.last().is_some_and(|c| c.author == "user"));
        if !waits {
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
                    "负责人正在处理你的评论，等它停下来再批准",
                    "The leader is working on your comments; approve once it stops"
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
                // The daemon gathers comments for 8 seconds before it hands them over.
                t!(
                    "你的评论还没有回复；发出几秒后会一起交给写计划的 agent",
                    "No reply to your comments yet; they go to the plan's writer together after a few seconds"
                )
            }
            .to_owned(),
        )
    }

    /// Its leader is still changing the plan: right after an answer the bar offered the old plan for
    /// approval, with no word of the change under way (Mac mini 12/22).
    fn reworking(&self, cx: &Context<Self>) -> bool {
        let d = self.store.read(cx).data();
        self.data.root().is_some_and(|r| r.phase == "draft")
            && d.node(&self.data.root_id)
                .and_then(|n| d.runs.get(n.leader_run_id.as_ref()?))
                .is_some_and(|r| r.ended_at.is_none() && r.at_work())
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
        let mut b = bar(&self.data)?;
        let checking = self.checking(cx);
        if checking {
            // Nothing for the person to do yet, so nothing red asks them to.
            let head = t!(
                "计划还在检查，先不用你批准",
                "The plan is being checked; no need to approve yet"
            );
            head.clone_into(&mut b.lines[0]);
            b.lines.insert(
                1,
                t!(
                    "检查完按钮就能点，意见会出现在评论里",
                    "The button works once the check is done; its findings show as comments"
                )
                .to_owned(),
            );
        }
        let answering = self.answering(cx);
        if let Some(line) = answering.clone().filter(|_| !checking) {
            b.lines.insert(1, line);
        }
        if answering.is_none() && self.reworking(cx) && !checking {
            b.lines.insert(
                1,
                t!(
                    "负责人还在改这份计划，等它停下来再批准",
                    "The leader is still changing this plan; approve once it stops"
                )
                .to_owned(),
            );
        }
        let asked = self.questions(cx);
        if asked > 0 && !checking {
            b.lines.insert(
                1,
                tf!(
                    "还有 {asked} 个问题等你回答，就在下面；现在批准，就按计划现在写的开始",
                    "Still waiting for your answer, below: {asked}. Approve now and it starts as the plan is written"
                ),
            );
        }
        let red = if checking {
            Tone::Muted
        } else {
            Tone::NeedsYou
        }
        .hsla(cx);
        let approve = b.approve.clone();
        let ask = b.ask_id.clone();
        let mut lines = b.lines.iter();
        let head = lines.next().cloned().unwrap_or_default();
        Some(
            h_flex()
                .id("plan-bar")
                .test_support()
                .aria_label(SharedString::from(b.lines.join("\n")))
                .w_full()
                .px_5()
                .py_3()
                .gap_4()
                .bg(red.opacity(0.08))
                .border_b_1()
                .border_color(red)
                .child(
                    v_flex()
                        .flex_1()
                        // Long lines wrap here; the buttons keep their size and stay on screen.
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_color(red)
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child(head),
                        )
                        .children(lines.map(|l| div().text_sm().child(l.clone())))
                        .children(
                            matches!(self.drafting, Draft::SendBack(_)).then(|| self.composer(cx)),
                        ),
                )
                .child(parts::with_keys(
                    "plan-approve-keys",
                    parts::primary("plan-approve", t!("批准并开始", "Approve and start"))
                        .disabled(checking)
                        .on_click(cx.listener(move |p, _, _, cx| p.run(approve.clone(), cx))),
                    t!(
                        "批准这份计划，开始跑",
                        "Approve this plan and start the run"
                    ),
                    parts::key(APPROVE_KEY),
                ))
                .children(b.can_send_back.then(|| {
                    parts::secondary("plan-send-back", t!("要求修改", "Request changes"), cx)
                        .flex_none()
                        .on_click(cx.listener(move |p, _, window, cx| {
                            p.start(Draft::SendBack(ask.clone()), window, cx);
                        }))
                }))
                .into_any_element(),
        )
    }
}
