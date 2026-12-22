//! Sends what an edit of the task table asks for.

use captain_client::CallOptions;
use gpui_kit::{Context, Window};

use super::actions::refusal;
use super::page::PlanPage;
use super::table::Typed;
use super::table::ops::Edit;
use crate::tf;

impl PlanPage {
    /// Sends a task table edit's calls one after another, stopping at the first refusal. A refusal
    /// after the first step says the edit stopped halfway, so the person knows to look.
    /// Words typed for an edit that was refused go back where they were typed (12/22).
    pub(super) fn run_edit(
        &mut self,
        e: Edit,
        typed: Option<Typed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(m) = e.merges {
            return self.run_merge(m, cx);
        }
        let store = self.store.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut steps = e.steps.clone();
            let mut outcome = None;
            let mut i = 0;
            while let Some(a) = steps.get(i).cloned() {
                let total = steps.len();
                let opts = CallOptions {
                    confirmed: a.call.confirmed,
                    ..CallOptions::default()
                };
                let Ok(reply) = cx.update(|_, cx| {
                    store
                        .read(cx)
                        .call(a.call.method, &a.call.params, &opts, cx)
                }) else {
                    return;
                };
                let answer = reply.await;
                // The new task's id, once it exists, carries the waits it takes over.
                if let (Ok(v), "task.create") = (&answer, a.call.method)
                    && let Some(id) = v["task"]["id"].as_str()
                {
                    steps.extend(e.wires.calls(id));
                }
                if let Err(err) = answer {
                    let why = refusal(&a, &err);
                    outcome = Some((
                        if i == 0 {
                            why
                        } else {
                            tf!(
                                "做到第 {} 步（共 {total} 步）停了：{why}",
                                "Stopped at step {} of {total}: {why}",
                                i + 1
                            )
                        },
                        true,
                    ));
                    break;
                }
                i += 1;
            }
            let ok = e.steps.last().map(|a| a.ok.clone()).unwrap_or_default();
            let _ = this.update_in(cx, |p, window, cx| {
                if let (Some((why, _)), Some(typed), 0) = (&mut outcome, typed, i) {
                    let text = typed.text.clone();
                    if !p.table.update(cx, |t, cx| t.put_back(typed, window, cx)) {
                        why.push_str(&tf!("（没存下的：{text}）", " (not saved: {text})"));
                    }
                }
                p.say(outcome.unwrap_or((ok, false)), cx);
                p.reread(cx);
            });
        })
        .detach();
    }
}
