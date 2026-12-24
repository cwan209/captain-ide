//! The plan page's bar while the plan's writer has something of the person's to deal with
//! (`round.rs`): that it is at work and since when, or that it stopped, with a button to set it
//! going again.

use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, Task, TestSupportExt as _, div};

use super::page::PlanPage;
use super::round::{Round, Stage, Writer, go_on, round};
use crate::t;
use crate::ui::parts;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;

/// How often the bar looks at the clock: comments go over, and a stop shows, by time alone.
const TICK: Duration = Duration::from_secs(5);
/// After the button was pressed, until the writer shows that it goes on.
const TOLD: i64 = 30;

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// The bar's clock, and when the person last set the writer going.
#[derive(Debug)]
pub(super) struct Watch {
    told_at: i64,
    _clock: Task<()>,
}

impl Watch {
    pub(super) fn new(cx: &Context<PlanPage>) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let gone = this.update(cx, |p: &mut PlanPage, cx| {
                    if p.round(cx).is_some() {
                        cx.notify();
                    }
                });
                if gone.is_err() {
                    return;
                }
            }
        });
        Self {
            told_at: 0,
            _clock: clock,
        }
    }
}

impl PlanPage {
    pub(super) fn round(&self, cx: &Context<Self>) -> Option<Round> {
        let now = now();
        let writer = Writer::of(self.store.read(cx).data(), &self.data.root_id);
        let mut round = round(&self.data, writer, now)?;
        // Told to go on, it takes a while to begin. Without a round the bar offered the old plan for
        // approval meanwhile, and said that the comments had answers (real leader, 12/24).
        if round.stage == Stage::Stopped && now - self.watch.told_at < TOLD {
            round.stage = Stage::Handing;
        }
        Some(round)
    }

    pub(super) fn round_lines(&self, r: &Round, cx: &Context<Self>) -> Vec<String> {
        let writer = Writer::of(self.store.read(cx).data(), &self.data.root_id);
        r.lines(&writer, now())
    }

    pub(super) fn go_on_button(cx: &Context<Self>) -> AnyElement {
        parts::secondary("plan-go-on", t!("让它继续", "Let it go on"), cx)
            .flex_none()
            .on_click(cx.listener(|p, _, _, cx| {
                p.watch.told_at = now();
                let leader = {
                    let d = p.store.read(cx).data();
                    d.node(&p.data.root_id)
                        .and_then(|n| n.leader_run_id.clone())
                };
                p.run(go_on(&p.data, leader.as_deref()), cx);
            }))
            .into_any_element()
    }

    /// The whole bar while no plan waits for the person: nothing to approve, only how it stands.
    pub(super) fn standing_bar(lines: &[String], stage: Stage, cx: &Context<Self>) -> AnyElement {
        let stopped = stage == Stage::Stopped;
        let tone = if stopped {
            Tone::Waiting
        } else {
            Tone::Running
        }
        .hsla(cx);
        let mut each = lines.iter().cloned();
        let head = each.next().unwrap_or_default();
        h_flex()
            .id("plan-bar")
            .test_support()
            .aria_label(SharedString::from(lines.join("\n")))
            .w_full()
            .flex_none()
            .px_5()
            .py_3()
            .gap_4()
            .bg(tone.opacity(0.08))
            .border_b_1()
            .border_color(tone)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(bar_head(head, !stopped, tone))
                    .children(each.map(|l| div().text_sm().child(l))),
            )
            .children(stopped.then(|| Self::go_on_button(cx)))
            .into_any_element()
    }
}

/// The bar's first line, with the turning mark of work going on.
pub(super) fn bar_head(text: String, at_work: bool, tone: gpui_kit::Hsla) -> AnyElement {
    h_flex()
        .gap_2()
        .text_color(tone)
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .children(at_work.then(|| StatusRing::new("plan-at-work", Ring::Running)))
        .child(div().min_w_0().child(text))
        .into_any_element()
}
