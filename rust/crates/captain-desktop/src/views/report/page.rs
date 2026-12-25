//! The 报告 tab as a GPUI entity: reads `task.report` for the task shown and draws it. A report
//! reads agents' session logs, so it is not read on every event: at most every [`EVERY`] while
//! the task's state moves, the last change of a burst always read in the end, and only from a draw
//! ([`ReportTab::catch_up`]): a report left behind reads nothing until it is back. While an agent works
//! and the page is on screen it is also read every [`LIVE`]: a wait for the person is no event.

use std::rc::Rc;
use std::time::{Duration, Instant};

use captain_client::CallOptions;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Render, ScrollAnchor, ScrollHandle,
    Subscription, Task, TestSupportExt as _, Window, div, px, rems,
};
use serde_json::json;

use super::fmt::{dur, epoch_ms};
use super::ledger::{Open, live};
use super::list::{Item, List, Mode, View, build, legend};
use super::list_view::{RowState, Slide, heading, row, total};
use super::model::Report;
use super::summary::{Go, hints};
use super::tips::{how_to_read, tip};
use crate::store::Store;
use crate::ui::tone::Tone;
use crate::ui::{motion, parts, scroll};
use crate::views::improve::block::Improve;
use crate::views::status::Status;
use crate::views::status_mark::StatusMark;
use crate::views::trial::page::moves;
use crate::{t, tf};

/// The shortest time between two reads while events arrive.
const EVERY: Duration = Duration::from_secs(5);
/// How often a report of a working agent is read while it is on screen.
const LIVE: Duration = Duration::from_secs(10);
/// How long the bars take from one view to the next.
const SLIDE: Duration = Duration::from_millis(550);
/// A little longer than a fold takes to open.
const UNFOLD: Duration = Duration::from_millis(320);
const PAGE_W: f32 = 1120.0;
const COSTS: &str = "costs";

type Shown = (Rc<Report>, Rc<List>);

pub struct ReportTab {
    store: Entity<Store>,
    seen: u64,
    _watch: Subscription,
    task: Option<String>,
    /// What could go better in the task's repository: the last block of the page.
    improve: Entity<Improve>,
    report: Option<Result<Shown, String>>,
    last: Option<Instant>,
    /// A read is out, or one is waiting for [`EVERY`] to pass.
    busy: bool,
    /// The task's state moved since the last read began.
    stale: bool,
    /// The timer for the next [`LIVE`] read, while one runs.
    ticking: Option<Task<()>>,
    /// What the person unfolded; reset when the page shows another task.
    open: Open,
    mode: Mode,
    /// The view before this one: where the bars slide from.
    before: Mode,
    /// The row pointed at, and what the bar under the pointer is.
    hot: Option<usize>,
    tip: Option<(usize, usize)>,
    /// The run a hint's button leads to.
    goal: Option<String>,
    scroll: ScrollHandle,
    anchor: ScrollAnchor,
}

impl std::fmt::Debug for ReportTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReportTab")
            .field("task", &self.task)
            .finish_non_exhaustive()
    }
}

impl ReportTab {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&store, |tab: &mut Self, store, cx| {
            let n = moves(&store, cx);
            if n != tab.seen {
                tab.seen = n;
                tab.changed(cx);
            }
        });
        let scroll = ScrollHandle::new();
        Self {
            seen: moves(&store, cx),
            improve: cx.new(|_| Improve::new(store.clone())),
            store,
            _watch: watch,
            task: None,
            report: None,
            last: None,
            busy: false,
            stale: false,
            ticking: None,
            open: Open::default(),
            mode: Mode::default(),
            before: Mode::default(),
            hot: None,
            tip: None,
            goal: None,
            anchor: ScrollAnchor::for_handle(scroll.clone()),
            scroll,
        }
    }

    /// The task page shows `task`.
    pub fn open(&mut self, task: &str, cx: &mut Context<Self>) {
        if self.task.as_deref() == Some(task) {
            return;
        }
        self.task = Some(task.to_owned());
        self.report = None;
        self.open = Open::default();
        (self.hot, self.tip, self.goal) = (None, None, None);
        self.last = None;
        self.stale = false;
        self.improve.update(cx, |b, cx| b.open(task, cx));
        self.read(cx);
    }

    /// Folds or unfolds a row by its key.
    pub fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        self.open.toggle(key);
        cx.notify();
    }

    pub fn show(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if mode != self.mode {
            self.before = std::mem::replace(&mut self.mode, mode);
            self.tip = None;
            cx.notify();
        }
    }

    /// Where a hint's button leads: its run unfolded on the timeline, or the cost detail.
    pub fn go(&mut self, go: &Go, window: &mut Window, cx: &mut Context<Self>) {
        let (view, key) = match go {
            Go::Run(id) => (View::Line, id.as_str()),
            Go::Costs => (View::Cost, COSTS),
        };
        self.show(Mode { view, ..self.mode }, cx);
        self.open.open(key);
        self.goal = Some(key.to_owned());
        cx.notify();
        // Once it is unfolded: before that the page may be too short to scroll there.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UNFOLD).await;
            let _ = this.update_in(cx, |t, window, cx| {
                t.anchor.scroll_to(window, cx);
                // Moving the handle draws nothing by itself.
                cx.on_next_frame(window, |_, _, cx| cx.notify());
                cx.notify();
            });
        })
        .detach();
    }

    /// The pointer came to row `i`, or left it.
    pub fn hover(&mut self, i: usize, on: bool, cx: &mut Context<Self>) {
        if on {
            self.hot = Some(i);
        } else if self.hot == Some(i) {
            (self.hot, self.tip) = (None, None);
        }
        cx.notify();
    }

    /// The pointer is at `x` (0..=1) of row `i`'s bars, which are `wide` pixels.
    pub fn point_at(&mut self, i: usize, x: f64, wide: f64, cx: &mut Context<Self>) {
        let Some(Ok((_, list))) = &self.report else {
            return;
        };
        let hit = list.items.get(i).and_then(|it| it.hit(self.mode, x, wide));
        let tip = hit.map(|b| (i, b));
        if tip != self.tip {
            self.tip = tip;
            cx.notify();
        }
    }

    /// The task's state moved: the next draw reads it.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    /// Reads what moved. Called from the draw only: the task page and the frame keep reports nobody
    /// looks at, and eight of them reading along cost the daemon a tenth of a core (12/23).
    fn catch_up(&mut self, cx: &mut Context<Self>) {
        if !self.stale || self.busy {
            return;
        }
        let wait = self
            .last
            .map_or(Duration::ZERO, |t| EVERY.saturating_sub(t.elapsed()));
        if wait.is_zero() {
            self.read(cx);
            return;
        }
        self.busy = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |t, cx| {
                t.busy = false;
                t.last = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads again in a while if the page is still drawn then: the timer is only started from a
    /// draw, so a page nobody looks at stops by itself.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking.is_some() {
            return;
        }
        self.ticking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LIVE).await;
            let _ = this.update(cx, |t, cx| {
                t.ticking = None;
                t.changed(cx);
            });
        }));
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.task.clone() else {
            return;
        };
        self.busy = true;
        self.stale = false;
        self.last = Some(Instant::now());
        let call = self.store.read(cx).call(
            "task.report",
            // The hints are prose the daemon writes (1.36.0); Chinese is its default, so only
            // English is asked for.
            &if crate::ui::language::english() {
                json!({"id": task, "lang": "en"})
            } else {
                json!({"id": task})
            },
            &CallOptions::default(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |t, cx| {
                t.busy = false;
                if t.task.as_deref() != Some(task.as_str()) {
                    return;
                }
                t.report = Some(match result {
                    Ok(v) => Report::parse(&v).map(|r| {
                        // A live run's line ends at the report's time, else now.
                        let now = epoch_ms(&r.generated_at).unwrap_or_else(now_ms);
                        let list = build(&r, now);
                        (Rc::new(r), Rc::new(list))
                    }),
                    Err(e) => Err(crate::views::problem::reason(&e)),
                });
                // Its rows may be others now.
                (t.hot, t.tip) = (None, None);
                cx.notify();
            });
        })
        .detach();
    }
}

/// A run that has not ended is not always at work (Mac mini 12/23: agents that waited for an answer
/// or were done and waited for the verdict had the same moving mark as the busy one).
fn live_status(state: &str, asked: bool) -> Status {
    match state {
        _ if asked => Status::NeedsYou,
        "waiting_permission" => Status::NeedsYou,
        "idle" | "queued" => Status::Idle,
        "errored" | "stuck" => Status::Failed,
        _ => Status::Running,
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// 时长 can count the idle time too, when there was any.
fn idle_toggle(r: &Report, mode: Mode, tab: &Entity<ReportTab>) -> Option<AnyElement> {
    let idle = r.root().map_or(0, |t| t.subtree.idle_ms);
    if mode.view != View::Time || idle == 0 {
        return None;
    }
    let tab = tab.clone();
    let toggle = Checkbox::new("report-with-idle")
        .label(tf!(
            "把空闲也算进来（{}）",
            "Count idle time too ({})",
            dur(idle)
        ))
        .checked(mode.idle)
        .on_click(move |on: &bool, _, cx| {
            let idle = *on;
            tab.update(cx, |t, cx| t.show(Mode { idle, ..t.mode }, cx));
        });
    Some(toggle.into_any_element())
}

impl ReportTab {
    /// What a live run is doing; else the state of the row's task, and nothing for a run that is
    /// over while its task goes on.
    fn mark(&self, r: &Report, item: &Item, cx: &App) -> Option<StatusMark> {
        let run = r.runs.get(item.run?)?;
        let data = self.store.read(cx).data();
        let task = run.task_id.as_deref().and_then(|id| data.node(id));
        let task = task.map(|n| Status::of(data, n));
        let status = if item.live {
            // The verifier never asks: its task's open card is another run's.
            let asked = task == Some(Status::NeedsYou) && run.role != "verifier";
            live_status(&run.state, asked)
        } else {
            task.filter(|s| !matches!(s, Status::Running | Status::Idle | Status::Verifying))?
        };
        let id = gpui_kit::SharedString::from(format!("report-mark-{}", run.run_id));
        Some(StatusMark::new(id, status))
    }

    /// Which version of an eval a row's run is; the report itself does not say.
    fn variant(&self, r: &Report, item: &Item, cx: &App) -> Option<u32> {
        let id = &r.runs.get(item.run?)?.run_id;
        self.store.read(cx).data().runs.get(id)?.variant
    }

    fn list(&mut self, shown: &Shown, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (r, l) = shown;
        let mode = self.mode;
        let slide = Slide {
            from: self.before,
            to: mode,
            t: motion::once("report-slide", mode, SLIDE, window, cx),
        };
        let line = self
            .tip
            .and_then(|(i, b)| {
                let item = l.items.get(i)?;
                Some(tip(r, l, item, item.bars.get(b)?))
            })
            .unwrap_or_else(|| how_to_read(l, mode.view));
        let tab = cx.entity();
        let pick = tab.clone();
        let views = parts::segmented(
            "report-view",
            [
                t!("时间线", "Timeline"),
                t!("时长", "Time"),
                t!("花费", "Cost"),
            ],
            mode.view.index(),
            move |i, _, cx| {
                if let Some(view) = View::ALL.get(i).copied() {
                    pick.update(cx, |t, cx| t.show(Mode { view, ..t.mode }, cx));
                }
            },
        );
        let mut rows = Vec::new();
        for (i, item) in l.items.iter().enumerate() {
            let key = item.run.and_then(|n| r.runs.get(n)).map(|x| &x.run_id);
            let state = RowState {
                open: key.is_some_and(|k| self.open.is_open(k)),
                dim: self.hot.is_some_and(|h| h != i),
                mark: self.mark(r, item, cx),
                variant: self.variant(r, item, cx),
                report: r,
                list: l,
                slide,
            };
            let goal = key.is_some() && key == self.goal.as_ref();
            rows.extend(
                row(i, state, &tab, window, cx)
                    .map(|d| d.when(goal, |d| d.anchor_scroll(Some(self.anchor.clone())))),
            );
        }
        let cash = mode.view == View::Cost;
        let toggle = idle_toggle(r, mode, &tab);
        let title = if cash {
            t!("钱花在哪", "Where the money went")
        } else {
            t!("时间花在哪", "Where the time went")
        };
        v_flex()
            .gap_6()
            .when(!legend(l, mode).is_empty(), |d| {
                d.child(total(l, slide, title, toggle, cx))
            })
            .child(
                v_flex()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_3()
                            .pb_2()
                            .child(heading(t!("每个 agent", "Each agent")))
                            .child(
                                div()
                                    .id("report-tip")
                                    .test_support()
                                    .aria_label(gpui_kit::SharedString::from(line.clone()))
                                    .flex_1()
                                    .min_w(rems(12.5))
                                    .truncate()
                                    .text_xs()
                                    .text_color(Tone::Muted.hsla(cx))
                                    .child(line),
                            )
                            .child(views),
                    )
                    .children(rows),
            )
            .when(cash, |d| d.children(self.costs(r, window, cx)))
            .into_any_element()
    }

    /// 花费明细: folded until asked for, so that the page stays one list.
    fn costs(
        &mut self,
        r: &Rc<Report>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if super::costs::breakdown(r).is_empty() {
            return None;
        }
        let open = self.open.is_open(COSTS);
        let label = if open {
            t!("收起花费明细", "Hide cost detail")
        } else {
            t!("花费明细", "Cost detail")
        };
        let (tab, keys, report) = (cx.entity(), self.open.clone(), Rc::clone(r));
        let button = parts::secondary("report-costs-toggle", label, cx)
            .on_click(cx.listener(|t, _, _, cx| t.toggle(COSTS, cx)));
        let goal = self.goal.as_deref() == Some(COSTS);
        Some(
            v_flex()
                .id("report-costs-fold")
                .when(goal, |d| d.anchor_scroll(Some(self.anchor.clone())))
                .child(h_flex().child(button))
                .child(motion::fold(
                    "report-costs-body",
                    open,
                    window,
                    cx,
                    move |_, cx| super::costs_view::detail(&report, &keys, &tab, cx),
                ))
                .into_any_element(),
        )
    }
}

impl Render for ReportTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.catch_up(cx);
        let note = |t: String| {
            div()
                .p_4()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(t)
                .into_any_element()
        };
        let shown = match &self.report {
            None => return note(t!("读取报告中…", "Loading report…").into()),
            Some(Err(e)) => return note(tf!("读不了报告：{e}", "Cannot read the report: {e}")),
            Some(Ok(shown)) => shown.clone(),
        };
        let r = &shown.0;
        if live(r) {
            self.tick(cx);
        }
        if shown.1.items.is_empty() {
            return parts::empty(
                t!("还没有运行记录", "No runs yet"),
                t!(
                    "开工以后，时间和钱花在哪会出现在这里",
                    "Once work starts, where the time and money went shows up here"
                ),
                cx,
            )
            .into_any_element();
        }
        let list = self.list(&shown, window, cx);
        let tab = cx.entity();
        scroll::with_bar(
            div()
                .id("report")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(PAGE_W))
                        .mx_auto()
                        .px_6()
                        .pt_6()
                        .pb_12()
                        .gap_6()
                        .children(super::summary_view::head(r, cx))
                        .child(super::summary_view::tiles(r, cx))
                        .children(super::summary_view::hints(
                            &hints(r),
                            self.open.is_open("hints"),
                            &tab,
                            cx,
                        ))
                        .child(list)
                        .child(self.improve.clone()),
                ),
            &self.scroll,
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Status, live_status};

    #[test]
    fn only_a_run_at_work_moves() {
        assert_eq!(live_status("working", false), Status::Running);
        assert_eq!(live_status("working", true), Status::NeedsYou);
        assert_eq!(live_status("waiting_permission", false), Status::NeedsYou);
        // Done, waiting for the verdict or for its subtasks.
        assert_eq!(live_status("idle", false), Status::Idle);
        assert_eq!(live_status("stuck", false), Status::Failed);
    }
}
