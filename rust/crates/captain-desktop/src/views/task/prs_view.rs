//! The PR strip under the task page's tabs, on every tab: one line per PR with its state, checks,
//! review, conflicts and what Captain is doing about it. Nothing at all for a task without PRs.
//! What it says is [`super::prs`]'s.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use captain_client::CallOptions;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, SharedString, Task, TestSupportExt as _, Window, div, px,
    rems,
};
use serde_json::json;

use super::menu::calls::Call;
use super::pr_track;
use super::prs::{self, Act, Prs, Row, Words};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::t;
use crate::ui::tone::Tone;
use crate::ui::{motion, parts};

/// A poll that finds nothing new sends no event, and "checked 1 min ago" goes stale by itself.
const AGAIN: Duration = Duration::from_secs(60);
/// Unfolded, a long list scrolls instead of pushing the page out (rems: it grows with the text).
const MOST_HIGH: f32 = 15.;

pub struct PrStrip {
    store: Entity<Store>,
    /// The page's task.
    task: String,
    prs: Prs,
    open: bool,
    /// Its page is on screen.
    here: bool,
    /// Counts the reads, so a slow one never lands on a newer one.
    reads: u64,
    /// The store's news when it was last read.
    at: Option<u64>,
    _clock: Task<()>,
}

impl std::fmt::Debug for PrStrip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrStrip")
            .field("task", &self.task)
            .field("prs", &self.prs)
            .finish_non_exhaustive()
    }
}

fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

impl PrStrip {
    #[must_use]
    pub fn new(store: Entity<Store>, task: String, cx: &mut Context<Self>) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AGAIN).await;
                let read = this.update(cx, |this, cx| {
                    if this.here && !this.prs.items.is_empty() {
                        this.fetch(cx);
                    }
                });
                if read.is_err() {
                    return;
                }
            }
        });
        Self {
            store,
            task,
            prs: Prs::default(),
            open: false,
            here: true,
            reads: 0,
            at: None,
            _clock: clock,
        }
    }

    /// The store changed, or the page came or went: reads again if something about PRs did.
    pub fn follow(&mut self, here: bool, cx: &mut Context<Self>) {
        self.here = here;
        if !here {
            return;
        }
        let data = self.store.read(cx).data();
        // A new PR comes with a subscription; "task" is a note about one, or a subtask's title.
        let news = ["source", "subscription", "ask", "run", "task"]
            .into_iter()
            .map(|kind| data.news(kind))
            .sum();
        if self.at.replace(news) != Some(news) {
            self.fetch(cx);
        }
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        self.reads += 1;
        let read = self.reads;
        let c = prs::fetch(&self.task);
        let got = self
            .store
            .read(cx)
            .call(c.method, &c.params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            // What is up stays up when the daemon does not answer.
            let Ok(v) = got.await else { return };
            let _ = this.update(cx, |this, cx| {
                let next = prs::read(&v);
                if this.reads == read && this.prs != next {
                    this.prs = next;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 刷新状态 on a PR no source has read: follows it ([`pr_track`]), polls and reads again.
    fn track(url: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let call = |c: Call, cx: &mut gpui_kit::AsyncApp| {
                this.update(cx, |this, cx| {
                    let store = this.store.read(cx);
                    store.call(c.method, &c.params, &CallOptions::default(), cx)
                })
            };
            if let Ok(list) = call(Call::new("source.list", json!({}), ""), cx)
                && let Ok(list) = list.await
                && let Some(add) = pr_track::follow_call(&list, &url)
                && let Ok(added) = call(add, cx)
            {
                let _ = added.await;
            }
            if let Ok(polled) = call(pr_track::poll_call(), cx) {
                let _ = polled.await;
            }
            let _ = this.update(cx, Self::fetch);
        })
        .detach();
    }

    fn row(n: usize, r: &Row, cx: &mut Context<Self>) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("pr-{what}-{n}"));
        let state = r.state.1.hsla(cx);
        let edge = if r.state.1.is_status() {
            state
        } else {
            Tone::Muted.hsla(cx)
        };
        let pill = div()
            .flex_none()
            .min_w(rems(4.25))
            .px_2()
            .rounded_full()
            .border_1()
            .border_color(edge)
            .text_xs()
            .text_center()
            .text_color(state)
            .child(r.state.0.clone());
        let name = h_flex()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(r.title.clone()),
            )
            .child(
                div()
                    .flex_shrink(3.)
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(r.place.clone()),
            );
        let facts = h_flex()
            .gap_3()
            .min_w_0()
            .children(r.facts.iter().map(|f| words(f, cx)));
        let doing = r.doing.as_ref().map(|d| {
            h_flex()
                .flex_none()
                .gap_1()
                .children(r.busy.then(|| motion::spinner(px(12.), d.1.hsla(cx))))
                .child(words(d, cx))
        });
        let refresh = r.unread.clone().map(|url| {
            parts::secondary(id("refresh"), t!("刷新状态", "Refresh status"), cx)
                .xsmall()
                .on_click(cx.listener(move |_, _, _, cx| Self::track(url.clone(), cx)))
        });
        let act = match r.act.clone() {
            Act::Open(url) => parts::secondary(id("open"), t!("打开", "Open"), cx)
                .on_click(move |_, _, cx| cx.open_url(&url)),
            Act::Handle(task) => parts::secondary(id("handle"), t!("去处理", "Handle"), cx)
                .on_click(move |_, _, cx| {
                    let to = Route::Task {
                        id: task.clone(),
                        tab: TaskTab::Work,
                    };
                    nav::go(to, cx);
                }),
        };
        h_flex()
            .id(id("row"))
            .test_support()
            .aria_label(SharedString::from(r.label()))
            .gap_2()
            .py_1()
            .child(pill)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .when(!r.facts.is_empty(), |c| c.child(facts)),
            )
            .children(doing)
            .children(refresh)
            .child(act.xsmall())
            .into_any_element()
    }
}

fn words((text, tone): &Words, cx: &App) -> impl IntoElement + use<> {
    div()
        .min_w_0()
        .truncate()
        .text_xs()
        .text_color(tone.hsla(cx))
        .child(text.clone())
}

impl Render for PrStrip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.store.read(cx).data();
        let title = |id: &str| data.node(id).map(|n| n.title.clone());
        let rows = prs::rows(&self.prs, &self.task, &title, now_s());
        if rows.is_empty() {
            return div().into_any_element();
        }
        let few = prs::shown(&rows);
        let hidden = rows.len() - few;
        let up = if self.open { rows.len() } else { few };
        let summary = prs::summary(&rows);
        let lines: Vec<AnyElement> = rows[..up]
            .iter()
            .enumerate()
            .map(|(n, r)| Self::row(n, r, cx))
            .collect();
        let fold = (hidden > 0).then(|| {
            let label = if self.open {
                t!("收起", "Fold").to_owned()
            } else {
                prs::more(&rows[few..])
            };
            parts::quiet("pr-more", label)
                .xsmall()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open = !this.open;
                    cx.notify();
                }))
        });
        v_flex()
            .id("pr-strip")
            .test_support()
            .flex_none()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Surface.hsla(cx).opacity(0.6))
            .when(!summary.is_empty(), |c| {
                c.child(
                    h_flex()
                        .gap_3()
                        .children(summary.iter().map(|w| words(w, cx))),
                )
            })
            .child(
                v_flex()
                    .id("pr-rows")
                    .max_h(rems(MOST_HIGH))
                    .overflow_y_scroll()
                    .children(lines),
            )
            .children(fold.map(|f| h_flex().child(f)))
            .into_any_element()
    }
}
