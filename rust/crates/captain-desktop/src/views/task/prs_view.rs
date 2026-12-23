//! The PR strip under the task page's tabs, on every tab: one line per PR with its state, checks,
//! review, conflicts and what Captain is doing about it. Nothing at all for a task without PRs.
//! What it says is [`super::prs`]'s.

use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use captain_client::CallOptions;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Entity, SharedString, Task, TestSupportExt as _,
    WeakEntity, Window, div, px, rems,
};
use serde_json::{Value, json};

use super::menu::calls::Call;
use super::pr_track;
use super::prs::{self, Act, Look, Pr, Prs, Row, Words};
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
/// The state's column, so the titles of all rows start at one line (rems).
const STATE_WIDE: f32 = 5.25;

pub struct PrStrip {
    store: Entity<Store>,
    /// The page's task.
    task: String,
    prs: Prs,
    look: Look,
    /// The PRs it already looked for by itself since the page opened.
    looked: HashSet<String>,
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
            look: Look::default(),
            looked: HashSet::new(),
            open: false,
            here: true,
            reads: 0,
            at: None,
            _clock: clock,
        }
    }

    /// The store changed, or the page came or went: reads again if something about PRs did.
    pub fn follow(&mut self, here: bool, cx: &mut Context<Self>) {
        let came = here && !self.here;
        self.here = here;
        if !here {
            self.looked.clear();
            return;
        }
        let data = self.store.read(cx).data();
        // A new PR comes with a subscription; "task" is a note about one, or a subtask's title.
        let news = ["source", "subscription", "ask", "run", "task"]
            .into_iter()
            .map(|kind| data.news(kind))
            .sum();
        if self.at.replace(news) != Some(news) || came {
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
                if this.reads != read {
                    return;
                }
                let next = prs::read(&v);
                if this.prs != next {
                    let whys = |p: &prs::Prs| -> Vec<Option<String>> {
                        p.items.iter().map(|p| p.source_error.clone()).collect()
                    };
                    // The daemon has read again since: what it says is newer than our own try.
                    if whys(&this.prs) != whys(&next) {
                        this.look.failed = None;
                    }
                    this.prs = next;
                    cx.notify();
                }
                if this.unread().any(|p| !this.looked.contains(&p.url)) {
                    this.look(cx);
                }
            });
        })
        .detach();
    }

    /// Looks at GitHub for the PRs nobody has read: with the sources that read the person's own PRs,
    /// then, for one they say nothing about, by following it ([`pr_track`]). Once per PR for each
    /// time the page opens; 刷新状态 does it again.
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.look.busy {
            return;
        }
        self.look = Look {
            busy: true,
            failed: None,
        };
        let unread: Vec<String> = self.unread().map(|p| p.url.clone()).collect();
        self.looked.extend(unread);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let failed = Self::read_github(&this, cx).await.err();
            let _ = this.update(cx, |this, cx| {
                this.look = Look {
                    busy: false,
                    failed,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// `Err` is why nothing could be read.
    async fn read_github(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> Result<(), String> {
        let list = Self::ask(this, Call::new("source.list", json!({}), ""), cx).await?;
        let mut failed = Ok(());
        for source in pr_track::mine(&list) {
            if let Err(e) = Self::ask(this, pr_track::poll_call(&source), cx).await {
                failed = Err(e);
            }
        }
        let left = Self::reread(this, cx).await?;
        if left.is_empty() || failed.is_err() {
            return failed;
        }
        for url in left {
            // Read again for each: following one PR changes what the next has to be added to.
            let list = Self::ask(this, Call::new("source.list", json!({}), ""), cx).await?;
            if let Some(add) = pr_track::follow_call(&list, &url) {
                Self::ask(this, add, cx).await?;
            }
        }
        let polled = Self::ask(this, pr_track::poll_call(pr_track::SOURCE), cx).await;
        Self::reread(this, cx).await?;
        polled.map(|_| ())
    }

    /// Reads `task.prs` again: the URLs still without a state or a reason.
    async fn reread(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> Result<Vec<String>, String> {
        let task = this
            .update(cx, |this, _| this.task.clone())
            .map_err(|e| e.to_string())?;
        let v = Self::ask(this, prs::fetch(&task), cx).await?;
        this.update(cx, |this, cx| {
            this.reads += 1;
            this.prs = prs::read(&v);
            cx.notify();
            this.unread()
                .filter(|p| p.source_error.is_none())
                .map(|p| p.url.clone())
                .collect()
        })
        .map_err(|e| e.to_string())
    }

    async fn ask(this: &WeakEntity<Self>, c: Call, cx: &mut AsyncApp) -> Result<Value, String> {
        let got = this.update(cx, |this, cx| {
            let store = this.store.read(cx);
            store.call(c.method, &c.params, &CallOptions::default(), cx)
        });
        got.map_err(|e| e.to_string())?
            .await
            .map_err(|e| e.to_string())
    }

    fn unread(&self) -> impl Iterator<Item = &Pr> {
        self.prs
            .items
            .iter()
            .filter(|p| p.status.is_none() && p.key.is_some())
    }

    fn row(n: usize, r: &Row, cx: &mut Context<Self>) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("pr-{what}-{n}"));
        let state = r.state.1.hsla(cx);
        let edge = if r.state.1 == Tone::Text {
            Tone::Muted.hsla(cx)
        } else {
            state
        };
        let pill = div()
            .flex_none()
            .w(rems(STATE_WIDE))
            .rounded_full()
            .border_1()
            .border_color(edge)
            .text_xs()
            .text_center()
            .text_color(state)
            .child(r.state.0.clone());
        let doing = r.doing.as_ref().map(|d| {
            h_flex()
                .flex_none()
                .gap_1()
                .children(r.busy.then(|| motion::spinner(px(12.), d.1.hsla(cx))))
                .child(words(d, cx))
        });
        let refresh = (r.refresh && !r.busy).then(|| {
            parts::secondary(id("refresh"), t!("刷新状态", "Refresh status"), cx)
                .xsmall()
                .on_click(cx.listener(|this, _, _, cx| this.look(cx)))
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
        // The state, the title and the buttons share the first line; what is known about the PR is
        // under the title.
        let first = h_flex()
            .gap_2()
            .child(pill)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(r.title.clone()),
            )
            .children(doing)
            .children(
                (r.refresh && r.busy && r.doing.is_none())
                    .then(|| motion::spinner(px(12.), Tone::Muted.hsla(cx))),
            )
            .children(refresh)
            .child(act.xsmall());
        let known = (!r.place.is_empty() || !r.facts.is_empty()).then(|| {
            h_flex()
                .gap_3()
                .min_w_0()
                .children((!r.place.is_empty()).then(|| words(&(r.place.clone(), Tone::Muted), cx)))
                // How the PR stands stays whole; where it is gives way (a small window or large text).
                .children(r.facts.iter().map(|f| words(f, cx).flex_none()))
        });
        let note = r.note.as_ref().map(|(text, tone)| {
            div()
                .w_full()
                .whitespace_normal()
                .text_xs()
                .text_color(tone.hsla(cx))
                .child(text.clone())
        });
        v_flex()
            .id(id("row"))
            .test_support()
            .aria_label(SharedString::from(r.label()))
            .py_1()
            .child(first)
            .child(
                v_flex()
                    .pl(rems(STATE_WIDE + 0.5))
                    .min_w_0()
                    .children(known)
                    .children(note),
            )
            .into_any_element()
    }
}

fn words((text, tone): &Words, cx: &App) -> gpui_kit::Div {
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
        let rows = prs::rows(&self.prs, &self.task, &title, &self.look, now_s());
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
