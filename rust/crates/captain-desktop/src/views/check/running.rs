//! The check commands on the page: followed while they run, and kept with their verifier.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, div};
use serde_json::json;

use super::commands::{Check, State, checks};
use super::draw::{end_of, now, output};
use super::entries::Entry;
use super::view::{CheckView, EVERY};
use crate::t;
use crate::ui::parts;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;

/// Lines of its output a command shows: the one that runs, and one that is over.
const LIVE: usize = 12;
const OVER: usize = 3;

impl CheckView {
    /// Whether commands may be running: the task is being checked and no verifier has started.
    fn before_the_verifier(&self, cx: &Context<Self>) -> bool {
        let data = self.store.read(cx).data();
        let verify = data.node(&self.task).is_some_and(|n| n.intent == "verify");
        verify && !super::entries::going_on(data, &self.task)
    }

    /// Looks at the running commands, then again every second.
    pub(super) fn follow_commands(&mut self, cx: &mut Context<Self>) {
        if !self.shown || !self.before_the_verifier(cx) {
            self.now.clear();
            self.following = None;
            return;
        }
        if self.following.is_some() {
            return;
        }
        let reply = self.call("verdict.checks", &json!({"taskId": self.task}), cx);
        self.following = Some(cx.spawn(async move |this, cx| {
            let got = checks(&reply.await).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                // Also when nothing changed: the time goes on.
                if !got.is_empty() || !this.now.is_empty() {
                    this.now = got;
                    this.stick();
                    cx.notify();
                }
            });
            cx.background_executor().timer(EVERY).await;
            let _ = this.update(cx, |this, cx| {
                this.following = None;
                this.follow_commands(cx);
            });
        }));
    }

    /// Reads once what ran before the verifier on screen.
    pub(super) fn read_commands(&mut self, run: &str, cx: &mut Context<Self>) {
        if self.before.contains_key(run) {
            return;
        }
        self.before.insert(run.to_owned(), Vec::new());
        let params = json!({"taskId": self.task, "runId": run});
        let (reply, run) = (self.call("verdict.checks", &params, cx), run.to_owned());
        cx.spawn(async move |this, cx| {
            let got = checks(&reply.await);
            let _ = this.update(cx, |this, cx| {
                // A verifier's first news can come before the daemon has put them beside it.
                if got.as_ref().is_none_or(Vec::is_empty) && this.just_started(&run) {
                    this.before.remove(&run);
                } else if let Some(got) = got {
                    this.stick();
                    this.before.insert(run, got);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn just_started(&self, run: &str) -> bool {
        let seen = self.logs.get(run);
        seen.is_none_or(|s| s.log.items.is_empty() && !s.whole)
    }

    /// The commands of the check on screen, where the daemon kept them.
    pub(super) fn commands_of(&self, e: &Entry) -> &[Check] {
        match &e.run {
            Some(run) => self.before.get(run).map_or(&[], Vec::as_slice),
            None if e.live => &self.now,
            None => &[],
        }
    }

    pub(super) fn command_rows(all: &[Check], cx: &Context<Self>) -> Option<AnyElement> {
        let (now, muted) = (now(), Tone::Muted.hsla(cx));
        let row = |(i, c): (usize, &Check)| {
            let running = c.state == State::Running;
            let mark = match c.state {
                State::Running => {
                    StatusRing::new(("check-command-ring", i), Ring::Running).into_any_element()
                }
                State::Passed => div().text_color(muted).child("✓").into_any_element(),
                State::Failed => {
                    let red = Tone::NeedsYou.hsla(cx);
                    div().text_color(red).child("✗").into_any_element()
                }
                State::Waiting => div().text_color(muted).child("○").into_any_element(),
            };
            let words = c.at_the_right(now);
            let out = end_of(&c.output, if running { LIVE } else { OVER });
            v_flex()
                .id(("check-command", i))
                .test_support()
                .aria_label(SharedString::from(format!("{} · {words}", c.command)))
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .child(h_flex().flex_none().w_4().justify_center().child(mark))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_family(crate::ui::mono(cx))
                                .when(!running, |d| d.text_color(muted))
                                .child(c.command.clone()),
                        )
                        .child(div().flex_none().text_xs().text_color(muted).child(words)),
                )
                .when(!out.is_empty(), |d| {
                    d.child(div().pl_6().child(output(out, cx)))
                })
        };
        (!all.is_empty()).then(|| {
            parts::card(cx)
                .id("check-commands")
                .test_support()
                .gap_2()
                .child(div().text_sm().child(t!("检查命令", "Check commands")))
                .children(all.iter().enumerate().map(row))
                .into_any_element()
        })
    }
}
