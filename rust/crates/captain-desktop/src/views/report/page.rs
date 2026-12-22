//! The 报告 tab as a GPUI entity: reads `task.report` for the task shown and draws it. A report
//! reads agents' session logs, so it is not read on every event: at most every [`EVERY`] while
//! the task's state moves, the last change of a burst always read in the end. While an agent works
//! and the page is on screen it is also read every [`LIVE`]: a wait for the person is no event.

use std::time::{Duration, Instant};

use captain_client::CallOptions;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, IntoElement, Render, Subscription, Task, Window, div};
use serde_json::json;

use super::chart::ReportChart;
use super::fmt::epoch_ms;
use super::ledger::{Open, live};
use super::model::Report;
use super::timeline::layout;
use crate::store::Store;
use crate::ui::tone::Tone;
use crate::views::trial::page::moves;
use crate::{t, tf};

/// The shortest time between two reads while events arrive.
const EVERY: Duration = Duration::from_secs(5);
/// How often a report of a working agent is read while it is on screen.
const LIVE: Duration = Duration::from_secs(10);

pub struct ReportTab {
    store: Entity<Store>,
    seen: u64,
    _watch: Subscription,
    task: Option<String>,
    report: Option<Result<Report, String>>,
    last: Option<Instant>,
    /// A read is out, or one is waiting for [`EVERY`] to pass.
    busy: bool,
    due: bool,
    /// The timer for the next [`LIVE`] read, while one runs.
    ticking: Option<Task<()>>,
    /// Rows of the ledger the person unfolded; reset when the page shows another task.
    open: Open,
    /// The time split counts idle too (off: working time only).
    with_idle: bool,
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
        Self {
            seen: moves(&store, cx),
            store,
            _watch: watch,
            task: None,
            report: None,
            last: None,
            busy: false,
            due: false,
            ticking: None,
            open: Open::default(),
            with_idle: false,
        }
    }

    #[must_use]
    pub fn report(&self) -> Option<&Result<Report, String>> {
        self.report.as_ref()
    }

    /// The task page shows `task`.
    pub fn open(&mut self, task: &str, cx: &mut Context<Self>) {
        if self.task.as_deref() == Some(task) {
            return;
        }
        self.task = Some(task.to_owned());
        self.report = None;
        self.open = Open::default();
        self.last = None;
        self.due = false;
        self.read(cx);
    }

    /// Folds or unfolds a table row; `by_default` is whether it starts open.
    pub fn toggle(&mut self, key: &str, by_default: bool, cx: &mut Context<Self>) {
        self.open.toggle(key, by_default);
        cx.notify();
    }

    pub fn set_with_idle(&mut self, on: bool, cx: &mut Context<Self>) {
        self.with_idle = on;
        cx.notify();
    }

    /// The task's state moved.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            self.due = true;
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
                t.read(cx);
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
                    Ok(v) => Report::parse(&v),
                    Err(e) => Err(crate::views::problem::reason(&e)),
                });
                if std::mem::take(&mut t.due) {
                    t.changed(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Render for ReportTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(&self.report, Some(Ok(r)) if live(r)) {
            self.tick(cx);
        }
        let note = |t: String| {
            div()
                .p_4()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(t)
                .into_any_element()
        };
        match &self.report {
            None => note(t!("读取报告中…", "Loading report…").into()),
            Some(Err(e)) => note(tf!("读不了报告：{e}", "Cannot read the report: {e}")),
            Some(Ok(r)) => {
                // A live run's lane runs to the report's time, else to now.
                let now = epoch_ms(&r.generated_at).unwrap_or_else(now_ms);
                ReportChart::new(
                    r.clone(),
                    layout(r, now),
                    cx.entity(),
                    self.open.clone(),
                    self.with_idle,
                )
                .into_any_element()
            }
        }
    }
}
