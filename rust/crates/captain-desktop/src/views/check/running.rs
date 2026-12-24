//! The check commands on the page: followed while they run, and kept with their verifier.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, div};
use serde_json::json;

use super::commands::{Check, State, checks};
use super::draw::{end_of, last_rows, now, output};
use super::entries::{Entry, Verdict};
use super::view::{CheckView, EVERY};
use crate::t;
use crate::ui::parts;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;

/// Lines of its output a command shows without a click: the one that runs, one that passed, and one
/// that failed, few enough that its name stays in view.
const LIVE: usize = 12;
const PASSED: usize = 3;
const FAILED: usize = 5;

impl CheckView {
    /// Whether commands may be running: the task is being checked and no verifier has started. A
    /// task whose failed check runs again stays "to do": the page went on showing the failure, for
    /// minutes with a long test suite (12/24). [`super::watch`] knows of those.
    fn before_the_verifier(&self, cx: &Context<Self>) -> bool {
        let data = self.store.read(cx).data();
        (self.handed_over(cx) || data.checking.contains_key(&self.task))
            && !super::entries::going_on(data, &self.task)
    }

    fn handed_over(&self, cx: &Context<Self>) -> bool {
        let node = self.store.read(cx).data().node(&self.task);
        node.is_some_and(|n| n.intent == "verify")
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
            let mut got = checks(&reply.await).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                // Else these are the commands of a check that is over.
                if !this.handed_over(cx) && !got.iter().any(|c| c.state == State::Running) {
                    got.clear();
                }
                // Also when nothing changed: the time goes on.
                if !got.is_empty() || !this.now.is_empty() {
                    this.now = got;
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

    /// Reads once the commands of the check on screen, unless they run now.
    pub(super) fn read_commands(&mut self, e: &Entry, cx: &mut Context<Self>) {
        match (&e.run, &e.commands) {
            (Some(run), _) => self.read_before(run, cx),
            (None, Some(v)) => self.read_failed(&e.key, v, cx),
            (None, None) => {}
        }
    }

    /// All commands of a round that failed. The daemon keeps the worker's last such round; of an
    /// earlier one, and from an older daemon, only the failure in the verdict is left.
    fn read_failed(&mut self, key: &str, v: &Verdict, cx: &mut Context<Self>) {
        if self.before.contains_key(key) {
            return;
        }
        let told = Check::of_verdict(&v.summary);
        self.before
            .insert(key.to_owned(), told.iter().cloned().collect());
        let (Some(told), Some(run)) = (told, &v.run_id) else {
            return;
        };
        let params = json!({"taskId": self.task, "runId": run});
        let (reply, key) = (self.call("verdict.checks", &params, cx), key.to_owned());
        cx.spawn(async move |this, cx| {
            let got = checks(&reply.await).unwrap_or_default();
            if got.iter().any(|c| c.same_failure(&told)) {
                let _ = this.update(cx, |this, cx| {
                    this.before.insert(key, got);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// What ran before a verifier.
    fn read_before(&mut self, run: &str, cx: &mut Context<Self>) {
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
            None => self.before.get(&e.key).map_or(&[], Vec::as_slice),
        }
    }

    pub(super) fn command_rows(&self, e: &Entry, cx: &Context<Self>) -> Option<AnyElement> {
        let all = self.commands_of(e);
        let (now, muted) = (now(), Tone::Muted.hsla(cx));
        // The round ends with the first that fails.
        let ended = all.iter().any(|c| c.state == State::Failed);
        let row = |(i, c): (usize, &Check)| {
            let running = c.state == State::Running;
            let mark = match c.state {
                State::Running => {
                    StatusRing::new(("check-command-ring", i), Ring::Running).into_any_element()
                }
                State::Passed => div().text_color(muted).child("✓").into_any_element(),
                State::Failed => {
                    let red = Tone::Failed.hsla(cx);
                    div().text_color(red).child("✗").into_any_element()
                }
                State::Waiting => div().text_color(muted).child("○").into_any_element(),
            };
            let words = match c.state {
                State::Waiting if ended => t!("没有跑", "not run").to_owned(),
                _ => c.at_the_right(now),
            };
            // A verifier's steps have its run's id.
            let key = (format!("commands of {}", e.key), i);
            let over = matches!(c.state, State::Passed | State::Failed);
            let out = match c.state {
                _ if over && self.open.contains(&key) => output(c.said().0, cx),
                State::Passed => last_rows(&c.output, PASSED, cx),
                State::Failed => output(&end_of(c.said().0, FAILED), cx),
                State::Running | State::Waiting => output(&end_of(&c.output, LIVE), cx),
            };
            v_flex()
                .id(("check-command", i))
                .test_support()
                .aria_label(SharedString::from(format!("{} · {words}", c.command)))
                .gap_1()
                .when(over, |d| {
                    d.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), cx)))
                })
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
                .when(!c.said().0.is_empty(), |d| d.child(div().pl_6().child(out)))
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
