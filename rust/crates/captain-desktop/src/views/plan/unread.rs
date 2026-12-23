//! The plan page and a plan that changed after the person read it (`changed.rs`): the bar shows what
//! changed, and nothing approves before the person has said they saw it.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Global, SharedString, TestSupportExt as _, div};

use super::changed::{Change, Mark, Read};
use super::page::PlanPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// The button that says "seen" takes the place of the one that approves: a click already on its way
/// to that one must not count.
const SETTLES: Duration = Duration::from_secs(1);

/// The plans as last read, by top-level task. They belong to the app: the page is made anew each
/// time the person comes back to it, and what changed while they were away is news too.
#[derive(Default)]
struct ReadPlans(HashMap<String, Read>);

impl Global for ReadPlans {}

/// What changed since the person read the plan.
#[derive(Debug, Default)]
pub(super) struct Unread {
    pub changes: Vec<Change>,
    /// The changes have stood on the page long enough to be what a click means.
    settled: bool,
    /// Counts the sets of changes shown, so that an older one's timer settles nothing.
    turn: u64,
}

impl PlanPage {
    /// Compares what was just read with what the person read before. `whole`: no part of the page
    /// is still on its way.
    pub(super) fn compare(&mut self, whole: bool, cx: &mut Context<Self>) {
        let hands = &self.store.read(cx).data().hands;
        let now = Read::of(&self.data, hands);
        let before = cx
            .try_global::<ReadPlans>()
            .and_then(|r| r.0.get(&self.data.root_id))
            .filter(|r| r.is_for(&self.data));
        let changes = before.map_or_else(Vec::new, |r| r.changes(&self.data, hands));
        let first = before.is_none();
        let settled = before.is_some_and(|r| whole && changes.is_empty() && !r.expects_more());
        if (first || settled)
            && let Some(now) = now
        {
            self.keep_read(now, cx);
        }
        if changes == self.unread.changes {
            return;
        }
        self.unread.turn += 1;
        self.unread.settled = false;
        self.unread.changes = changes;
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
        let root = self.data.root_id.clone();
        cx.default_global::<ReadPlans>().0.insert(root, now);
    }

    /// The person saw the changes: the plan as it stands is the one they read.
    fn looked(&mut self, cx: &mut Context<Self>) {
        if let Some(now) = Read::of(&self.data, &self.store.read(cx).data().hands) {
            self.keep_read(now, cx);
        }
        self.unread.changes.clear();
        // "Not approved: look first" is done with.
        self.notice.take_if(|(_, bad)| *bad);
        cx.notify();
    }

    /// Why nothing approves now: the plan is not the one that was read.
    pub(super) fn unread(&self) -> Option<&'static str> {
        (!self.unread.changes.is_empty()).then_some(t!(
            "没有批准：你看过以后计划又改过。看一下上面的改动，点「看过改动了」",
            "Not approved: the plan changed after you read it. Look at the changes above and press “I’ve seen the changes”"
        ))
    }

    pub(super) fn unread_head(&self) -> String {
        tf!(
            "你看过以后，计划又改了 {} 处。看过再批准",
            "The plan changed after you read it ({} places). Look before you approve",
            self.unread.changes.len()
        )
    }

    pub(super) fn seen_button(&self, cx: &Context<Self>) -> AnyElement {
        parts::primary("plan-seen", t!("看过改动了", "I’ve seen the changes"))
            .disabled(!self.unread.settled)
            .on_click(cx.listener(|p, _, _, cx| p.looked(cx)))
            .into_any_element()
    }

    /// The changes, under the bar's own lines.
    pub(super) fn unread_list(&self, cx: &Context<Self>) -> AnyElement {
        let words: Vec<String> = self
            .unread
            .changes
            .iter()
            .flat_map(|c| {
                let lines = c.lines.iter().map(|(m, l)| format!("{}{l}", sign(*m)));
                std::iter::once(c.what.clone()).chain(lines)
            })
            .collect();
        v_flex()
            .id("plan-changed")
            .test_support()
            .aria_label(SharedString::from(words.join("\n")))
            .gap_2()
            .pt_1()
            .text_sm()
            .children(self.unread.changes.iter().map(|c| {
                v_flex()
                    .gap_0p5()
                    .child(
                        div()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(c.what.clone()),
                    )
                    .children(c.lines.iter().map(|(m, l)| {
                        let line = h_flex()
                            .items_start()
                            .px_1()
                            .child(div().w_4().flex_none().child(sign(*m)))
                            .child(div().flex_1().min_w_0().child(l.clone()));
                        match m {
                            Mark::Added => line.bg(Tone::DiffAdd.hsla(cx)),
                            Mark::Removed => line.bg(Tone::DiffDelete.hsla(cx)),
                            Mark::Note => line,
                        }
                    }))
            }))
            .into_any_element()
    }

    /// The daemon refused an approval because the plan had changed.
    pub(super) fn approval_missed(
        root: &str,
        e: &captain_protocol::CaptainError,
        cx: &mut gpui_kit::App,
    ) {
        if let Some(r) = cx.default_global::<ReadPlans>().0.get_mut(root) {
            r.refused(root, e);
        }
    }

    /// Tests that feed the page one plan after another start each from the beginning.
    #[cfg(test)]
    pub(super) fn forget_read(&mut self, cx: &mut Context<Self>) {
        cx.default_global::<ReadPlans>().0.clear();
        self.unread = Unread::default();
    }
}

const fn sign(m: Mark) -> &'static str {
    match m {
        Mark::Added => "+",
        Mark::Removed => "−",
        Mark::Note => "",
    }
}
