//! The 评测 tab as a GPUI entity: holds [`TrialState`], sends the calls it returns through the
//! app's [`Store`], and feeds each answer back. Trial events are task events: when the store has
//! seen more of them, the tab reads its list again.

use std::time::Duration;

use captain_client::CallOptions;
use gpui_kit::component::input::InputState;
use gpui_kit::{App, AppContext as _, Context, Entity, Subscription, Task, WeakEntity, Window};

use super::req::Req;
use super::state::{Notice, TrialState};
use crate::app::strip;
use crate::store::Store;
use crate::views::problem::{self, was_offline};
use crate::{t, tf};

/// Task and run events seen by the store: trial events count as task events.
pub(crate) fn moves(store: &Entity<Store>, cx: &gpui_kit::App) -> u64 {
    let d = store.read(cx).data();
    d.news("task") + d.news("run")
}

pub struct TrialPage {
    pub(super) state: TrialState,
    store: Entity<Store>,
    seen: u64,
    /// `connects` when the tab last read everything it needs.
    connects: u64,
    _watch: Subscription,
    pub(super) title: String,
    /// The custom-variants form is open.
    pub(super) custom: bool,
    pub(super) variants: Entity<InputState>,
    pub(super) budget: Entity<InputState>,
    /// The task whose half-written form was given back.
    pub(super) resumed: Option<String>,
    _typed: [Subscription; 2],
    /// The race's clock is due to tick.
    ticking: bool,
    pub(super) diff_ui: super::diffview::DiffUi,
}

impl std::fmt::Debug for TrialPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrialPage")
            .field("state", &self.state)
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

impl TrialPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |hint: &str, window: &mut Window, cx: &mut Context<Self>| {
            let hint = hint.to_owned();
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let watch = cx.observe(&store, |page: &mut Self, store, cx| {
            let n = moves(&store, cx);
            if n != page.seen {
                page.seen = n;
                page.changed(cx);
            }
        });
        let variants = input(
            t!(
                "opus:high, sonnet:medium（最多 4 个）",
                "opus:high, sonnet:medium (at most 4)"
            ),
            window,
            cx,
        );
        let budget = input(
            t!("预算美元，比如 2", "Budget in dollars, e.g. 2"),
            window,
            cx,
        );
        let typed = [&variants, &budget]
            .map(|i| cx.observe(i, |page: &mut Self, _, cx| page.keep_open(cx)));
        Self {
            state: TrialState::default(),
            seen: moves(&store, cx),
            connects: store.read(cx).data().connects,
            store,
            _watch: watch,
            title: String::new(),
            custom: false,
            variants,
            budget,
            resumed: None,
            _typed: typed,
            ticking: false,
            diff_ui: super::diffview::DiffUi::default(),
        }
    }

    pub(super) fn data<'a>(&self, cx: &'a gpui_kit::App) -> &'a crate::store::model::Data {
        self.store.read(cx).data()
    }

    /// The task on the page, as the store has it.
    pub(super) fn node<'a>(&self, cx: &'a gpui_kit::App) -> Option<&'a crate::store::model::Node> {
        self.data(cx).node(self.state.task.as_deref()?)
    }

    #[must_use]
    pub fn state(&self) -> &TrialState {
        &self.state
    }

    /// The task page moved to `task`.
    pub fn open(&mut self, task: &str, leaf: bool, title: &str, cx: &mut Context<Self>) {
        if self.state.task.as_deref() != Some(task) {
            self.custom = false;
        }
        title.clone_into(&mut self.title);
        let reqs = self.state.open(task, leaf);
        self.send(reqs, cx);
    }

    /// The store saw the task's trials move.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        let connects = self.store.read(cx).data().connects;
        let again = std::mem::replace(&mut self.connects, connects) != connects;
        let reqs = match self.state.task.clone() {
            // The presets are read once, when the tab opens: offline that failed.
            Some(task) if again => {
                let said = &mut self.state.notice;
                said.take_if(|n| matches!(n, Notice::Error(text) if was_offline(text)));
                self.state.open(&task, self.state.leaf)
            }
            _ => self.state.changed(),
        };
        self.send(reqs, cx);
    }

    /// Keeps the clocks of a running eval going, a second at a time. Called as the page is drawn:
    /// off screen nothing draws it, so nothing ticks.
    pub(super) fn tick(&mut self, cx: &mut Context<Self>) {
        let running = self
            .state
            .shown
            .as_ref()
            .is_some_and(|t| t.state == "running");
        if self.ticking || !running {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |page, cx| {
                page.ticking = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn send(&mut self, reqs: Vec<Req>, cx: &mut Context<Self>) {
        for req in reqs {
            if let Some(b) = req.busy() {
                self.state.busy = Some(b);
            }
            let opts = CallOptions {
                confirmed: req.confirmed(),
                dry_run: req.dry_run(),
                ..CallOptions::default()
            };
            let task = self
                .store
                .read(cx)
                .call(req.method(), &req.params(), &opts, cx);
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |page, cx| {
                    let next = page.state.reply(&req, result);
                    page.sync_diff(cx);
                    page.send(next, cx);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Runs an action on the state and sends what it asks for.
    pub(super) fn act(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut TrialState) -> Vec<Req>,
    ) {
        self.state.notice = None;
        let reqs = f(&mut self.state);
        self.sync_diff(cx);
        self.send(reqs, cx);
    }

    /// One press picks: the merge and the clean-up cannot be taken back, so they wait for 撤销.
    pub(super) fn pick(&mut self, variant: u32, cx: &mut Context<Self>) {
        if let Some(req) = self.state.pick(variant) {
            let said = tf!(
                "已选 #{variant}，其他几份的文件会清理",
                "Picked #{variant}; the other versions' files will be cleaned up"
            );
            self.hold(said, req, cx);
        }
    }

    pub(super) fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(req) = self.state.stop() {
            let said = t!(
                "停止评测，已经花的钱不退",
                "Stopping the eval; what was spent is spent"
            );
            self.hold(said.to_owned(), req, cx);
        }
    }

    fn hold(&mut self, said: String, req: Req, cx: &mut Context<Self>) {
        self.state.notice = None;
        let (page, undone, back) = (cx.weak_entity(), cx.weak_entity(), req.clone());
        let store = self.store.clone();
        let act = move |cx: &mut App| send_held(&store, page, req, cx);
        let undo = move |cx: &mut App| {
            let _ = undone.update(cx, |p, cx| {
                p.state.let_go(&back);
                cx.notify();
            });
        };
        // What the strip held before goes out now and may be this page's own: not while the page
        // is being updated.
        cx.defer(move |cx| strip::hold(said, act, undo, cx));
        cx.notify();
    }

    pub(super) fn submit_custom(&mut self, cx: &mut Context<Self>) {
        let typed = self.variants.read(cx).value().to_string();
        let budget = self
            .budget
            .read(cx)
            .value()
            .trim()
            .trim_start_matches('$')
            .parse::<f64>()
            .unwrap_or(0.0);
        match self.state.eval_custom(&typed, None, budget) {
            Ok(reqs) => {
                self.custom = false;
                self.send(reqs, cx);
            }
            Err(e) => {
                self.state.notice = Some(Notice::Error(e));
                cx.notify();
            }
        }
    }
}

/// Sends a held pick or stop. The page may show something else by now, or be gone: the call goes
/// out all the same, and a refusal is said on the strip.
fn send_held(
    store: &Entity<Store>,
    page: WeakEntity<TrialPage>,
    req: Req,
    cx: &mut App,
) -> Task<()> {
    let _ = page.update(cx, |p, cx| {
        if p.state.holds(&req) {
            p.state.busy = req.busy();
            cx.notify();
        }
    });
    let opts = CallOptions {
        confirmed: req.confirmed(),
        ..CallOptions::default()
    };
    let call = store.read(cx).call(req.method(), &req.params(), &opts, cx);
    cx.spawn(async move |cx| {
        let result = call.await;
        if let Err(e) = &result {
            let why = problem::reason(e);
            let said = if matches!(req, Req::Stop { .. }) {
                tf!("评测没停下来：{why}", "The eval was not stopped: {why}")
            } else {
                tf!("没选成：{why}", "The pick did not go through: {why}")
            };
            cx.update(|cx| strip::failed(said, cx));
        }
        let _ = page.update(cx, |p, cx| {
            let next = p.state.reply(&req, result);
            p.sync_diff(cx);
            p.send(next, cx);
        });
    })
}
