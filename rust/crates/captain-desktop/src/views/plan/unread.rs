//! The plan page and a plan that changed after the person read it (`changed.rs`): the bar says in a few
//! lines what changed (`facts.rs`) and how their comments were answered. No click says "seen": that
//! led nowhere (Luke 12/24). An approval counts for the plan as it has stood for a moment.

use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, div, relative};

use super::breakdown::said;
use super::changed::{Change, Read};
use super::comments::in_one;
use super::facts::facts;
use super::page::PlanPage;
use super::read_plans::ReadPlans;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// A click on its way when the plan changed was meant for the plan before that.
const SETTLES: Duration = Duration::from_secs(1);
/// Answered comments shown in the bar; more are counted.
const ANSWERS: usize = 3;

/// What changed since the person read the plan.
#[derive(Debug, Default)]
pub(super) struct Unread {
    pub changes: Vec<Change>,
    /// The changes in a few words.
    facts: Vec<String>,
    /// They came with a plan handed in again, not under the person's eyes.
    again: bool,
    /// The changes have stood on the page long enough to be what a click means.
    settled: bool,
    /// Counts the sets of changes shown, so that an older one's timer settles nothing.
    turn: u64,
    /// What the plan was when the person last answered it is known, so "did not change" is true.
    known: bool,
}

impl PlanPage {
    /// Compares what was just read with what the person read before. `whole`: no part of the page
    /// is still on its way.
    pub(super) fn compare(&mut self, whole: bool, cx: &mut Context<Self>) {
        let kept = ReadPlans::get(&self.data.root_id, cx).filter(|_| self.data.review().is_some());
        let before = kept.as_ref();
        let hands = &self.store.read(cx).data().hands;
        let now = Read::of(&self.data, hands);
        let changes = before.map_or_else(Vec::new, |r| r.changes(&self.data, hands));
        let facts = before.map_or_else(Vec::new, |r| facts(r, &self.data, &changes));
        let first = before.is_none();
        // What a plan sent back came back with is news as well: the page showed it like any new plan,
        // and nothing said what had become of the person's words (Luke 12/24).
        let again = before.is_some_and(|r| !r.is_for(&self.data));
        let settled = before.is_some_and(|r| whole && changes.is_empty() && !r.expects_more());
        if (first || settled)
            && let Some(mut now) = now
        {
            now.answered = before.is_some_and(|r| r.answered);
            self.keep_read(now, cx);
        }
        self.unread.known = before.is_some_and(|r| r.answered);
        self.mark_changes(before, &changes, cx);
        if changes == self.unread.changes {
            return;
        }
        self.unread.again = again;
        self.unread.turn += 1;
        self.unread.settled = false;
        self.unread.changes = changes;
        self.unread.facts = facts;
        let turn = self.unread.turn;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLES).await;
            let _ = this.update(cx, |p, cx| {
                if p.unread.turn == turn {
                    p.unread.settled = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn keep_read(&self, now: Read, cx: &mut Context<Self>) {
        ReadPlans::keep(&self.data.root_id, now, cx);
    }

    /// The person answered the plan as it stands, by approving it or with something to change: what
    /// comes next is news against this one.
    pub(super) fn looked(&mut self, cx: &mut Context<Self>) {
        if let Some(mut now) = Read::of(&self.data, &self.store.read(cx).data().hands) {
            now.answered = true;
            self.keep_read(now, cx);
        }
        self.unread = Unread {
            turn: self.unread.turn,
            known: true,
            ..Unread::default()
        };
        // "Not approved: look first" is done with.
        self.notice.take_if(|(_, bad)| *bad);
        cx.notify();
    }

    /// The person wrote about the plan. While its writer is at work on earlier words, what it does is
    /// still an answer to those.
    pub(super) fn spoke(&mut self, cx: &mut Context<Self>) {
        if self.round(cx).is_none() {
            self.looked(cx);
        }
    }

    /// The plan changed this very moment.
    pub(super) fn just_changed(&self) -> bool {
        !self.unread.changes.is_empty() && !self.unread.settled
    }

    /// Why nothing approves now: the plan is not the one that was read.
    pub(super) fn unread(&self) -> Option<&'static str> {
        self.just_changed().then_some(t!(
            "没有批准：计划刚刚又改过，看一眼上面改了什么再批准",
            "Not approved: the plan has just changed. See above what changed, then approve"
        ))
    }

    /// The bar's first line when there is news about the plan.
    pub(super) fn news_head(&self) -> Option<String> {
        let changed = !self.unread.changes.is_empty();
        if self.new_answers() > 0 && !changed {
            let words = if self.unread.known {
                t!(
                    "你的评论有了回答，计划这次没有改，等你批准",
                    "Your comments have answers; the plan did not change this time and awaits your approval"
                )
            } else {
                t!(
                    "你的评论有了回答，等你批准",
                    "Your comments have answers; the plan awaits your approval"
                )
            };
            return Some(words.to_owned());
        }
        changed.then(|| {
            if self.unread.again || self.new_answers() > 0 {
                t!(
                    "新计划写好了，等你批准",
                    "The new plan is ready and awaits your approval"
                )
            } else {
                t!(
                    "你看过以后计划又改过，等你批准",
                    "The plan changed after you read it and awaits your approval"
                )
            }
            .to_owned()
        })
    }

    /// The same on one line.
    pub(super) fn news_brief(&self) -> Option<String> {
        let facts = &self.unread.facts;
        if !facts.is_empty() {
            return Some(facts.join(" · "));
        }
        let n = self.new_answers();
        (n > 0).then(|| {
            tf!(
                "回答了你的 {n} 条评论，在右边",
                "Comments answered, at the right: {n}"
            )
        })
    }

    /// What changed, then each comment that was answered, with the start of the answer.
    pub(super) fn news(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let answered: Vec<(String, String, String)> = self
            .newest_answers()
            .into_iter()
            .filter_map(|c| {
                let you = self.data.author("user");
                let asked = c.comments.iter().rev().find(|(who, _)| *who == you)?;
                let (_, answer) = c.comments.last()?;
                Some((c.id.clone(), said(&asked.1), in_one(answer)))
            })
            .collect();
        if self.unread.facts.is_empty() && answered.is_empty() {
            return None;
        }
        let more = answered.len().saturating_sub(ANSWERS);
        let more =
            (more > 0).then(|| tf!("还回答了 {more} 条评论", "{more} more comments answered"));
        let words = self.unread.facts.iter().cloned();
        let told = answered
            .iter()
            .take(ANSWERS)
            .map(|(_, asked, answer)| tf!("{asked}：{answer}", "{asked}: {answer}"));
        let label: Vec<String> = words.chain(told).chain(more.clone()).collect();
        let muted = Tone::Muted.hsla(cx);
        let answered = answered
            .into_iter()
            .take(ANSWERS)
            .map(|(id, asked, answer)| {
                h_flex()
                    .id(SharedString::from(format!("plan-news-{id}")))
                    .test_support()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |p, _, window, cx| {
                        p.open_thread(id.clone(), None, window, cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.4))
                            .truncate()
                            .text_color(muted)
                            .child(asked),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(answer))
            });
        Some(
            v_flex()
                .id("plan-changed")
                .test_support()
                .aria_label(SharedString::from(label.join("\n")))
                .gap_1()
                .text_sm()
                .children(self.unread.facts.iter().map(|f| div().child(f.clone())))
                .children(answered)
                .children(more.map(|m| div().text_color(muted).child(m)))
                .into_any_element(),
        )
    }

    /// The daemon refused an approval because the plan had changed.
    pub(super) fn approval_missed(
        root: &str,
        e: &captain_protocol::CaptainError,
        cx: &mut gpui_kit::App,
    ) {
        ReadPlans::change(root, cx, |r| r.refused(root, e));
    }

    /// Tests that feed the page one plan after another start each from the beginning.
    #[cfg(test)]
    pub(super) fn forget_read(&mut self, cx: &mut Context<Self>) {
        cx.set_global(ReadPlans::default());
        self.unread = Unread::default();
        self.marks = super::marked::Marks::default();
    }
}
