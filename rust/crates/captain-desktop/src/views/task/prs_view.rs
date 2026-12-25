//! The PR strip under the task page's tabs, on every tab: one line per PR: where it stands,
//! its title, what else is known and who is on it. Nothing at all for a task without PRs.
//! What it says is [`super::prs`]'s.

use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use captain_client::CallOptions;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Entity, SharedString, Subscription, Task,
    TestSupportExt as _, WeakEntity, Window, div, rems,
};
use serde_json::{Value, json};

use super::menu::calls::Call;
use super::pr_track;
use super::prs::{self, Act, Look, Pr, Prs, Row, Words};
use super::prs_buttons::Pressed;
use super::prs_failed::Cards;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::t;
use crate::ui::parts;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;
use crate::views::asks::held;

/// A poll that finds nothing new sends no event, and "checked 1 min ago" goes stale by itself.
const AGAIN: Duration = Duration::from_secs(60);
/// Unfolded, a long list scrolls instead of pushing the page out (rems: it grows with the text).
const MOST_HIGH: f32 = 15.;
/// The mark and the gap after it, so that a note starts under the state (rems).
const MARK_WIDE: f32 = 1.375;

pub struct PrStrip {
    pub(super) store: Entity<Store>,
    /// The page's task.
    pub(super) task: String,
    pub(super) prs: Prs,
    look: Look,
    /// The PRs it already looked for by itself since the page opened.
    looked: HashSet<String>,
    open: bool,
    /// Among what the task made, which draws the frame, instead of across the page.
    boxed: bool,
    /// Its page is on screen.
    pub(super) here: bool,
    pub(super) cards: Cards,
    pub(super) pressed: Pressed,
    /// Counts the reads, so a slow one never lands on a newer one.
    reads: u64,
    /// The store's news when it was last read.
    at: Option<u64>,
    _clock: Task<()>,
    _answers: Subscription,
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
        // An answer that did not go through brings its buttons back.
        let answers = held::answers(cx);
        let answers = cx.observe(&answers, |this, _, cx| {
            this.take_cards(cx);
            cx.notify();
        });
        // A page closed while its strip had a card must not hide that card for ever.
        let strip = cx.entity_id();
        cx.on_release(move |_, cx| held::in_strip(strip, [], cx))
            .detach();
        Self {
            store,
            task,
            prs: Prs::default(),
            look: Look::default(),
            looked: HashSet::new(),
            open: false,
            boxed: false,
            here: true,
            cards: Cards::default(),
            pressed: Pressed::default(),
            reads: 0,
            at: None,
            _clock: clock,
            _answers: answers,
        }
    }

    /// The store changed, or the page came or went: reads again if something about PRs did.
    pub fn follow(&mut self, here: bool, cx: &mut Context<Self>) {
        let came = here && !self.here;
        self.here = here;
        if !here {
            self.looked.clear();
            return self.take_cards(cx);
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
        self.take_cards(cx);
    }

    pub fn set_boxed(&mut self, boxed: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.boxed, boxed) != boxed {
            cx.notify();
        }
    }

    #[must_use]
    pub fn has_rows(&self, cx: &App) -> bool {
        !self.rows(cx).is_empty()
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
                let mut next = prs::read(&v);
                this.pressed.apply(&mut next);
                if this.prs != next {
                    let whys = |p: &prs::Prs| -> Vec<Option<String>> {
                        p.items.iter().map(|p| p.source_error.clone()).collect()
                    };
                    // The daemon has read again since: what it says is newer than our own try.
                    if whys(&this.prs) != whys(&next) {
                        this.look.failed = None;
                    }
                    this.prs = next;
                    this.take_cards(cx);
                    cx.notify();
                }
                if this.unread().any(|p| !this.looked.contains(&p.url)) {
                    this.look(cx);
                }
            });
        })
        .detach();
    }

    /// Looks at GitHub for the PRs nobody has read: with the sources that may read them,
    /// then, for one they say nothing about, by following it ([`pr_track`]). Once per PR for each
    /// time the page opens; 刷新状态 does it again.
    pub(super) fn look(&mut self, cx: &mut Context<Self>) {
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
                this.pressed.read_again();
                cx.notify();
            });
        })
        .detach();
    }

    /// `Err` is why nothing could be read.
    async fn read_github(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> Result<(), String> {
        let list = Self::ask(this, Call::new("source.list", json!({}), ""), cx).await?;
        let mut failed = Ok(());
        for source in pr_track::readers(&list) {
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
            this.take_cards(cx);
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

    pub(super) fn rows(&self, cx: &App) -> Vec<Row> {
        let data = self.store.read(cx).data();
        let title = |id: &str| data.node(id).map(|n| n.title.clone());
        prs::rows(&self.prs, &self.task, &title, &self.look, now_s())
    }

    /// How many of `rows` are on screen.
    pub(super) fn up(&self, rows: &[Row]) -> usize {
        if self.open {
            rows.len()
        } else {
            prs::shown(rows)
        }
    }

    pub(super) fn row(&self, n: usize, r: &Row, cx: &mut Context<Self>) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("pr-{what}-{n}"));
        let going = self.pressed.under_way(r);
        let r = going.as_ref().unwrap_or(r);
        let place = (r.place.clone(), Tone::Muted);
        let facts: Vec<_> = std::iter::once(&place)
            .chain(&r.facts)
            .filter(|(text, _)| !text.is_empty())
            .map(|f| words(f, cx))
            .collect();
        // Across the window there is room beside the title, and they give way before it does. In
        // the box a common title left "C…" of them, next to the button that merges.
        let (beside, below) = if self.boxed {
            let below = h_flex().pl(rems(MARK_WIDE)).flex_wrap().gap_x_3();
            let some = !facts.is_empty();
            let below = below.id(id("facts")).test_support().children(facts);
            (None, some.then_some(below))
        } else {
            let beside = h_flex().min_w_0().flex_shrink(8.).gap_3();
            (Some(beside.children(facts)), None)
        };
        let doing = r
            .doing
            .as_ref()
            .map(|d| h_flex().flex_none().gap_1().child(words(d, cx)));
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
        let first = h_flex()
            .gap_2()
            .child(StatusRing::new(id("mark"), mark(r)))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(r.state.1.hsla(cx))
                    .child(r.state.0.clone()),
            )
            .child(div().min_w_0().truncate().text_sm().child(r.title.clone()))
            .children(beside)
            .child(div().flex_1())
            .children(doing)
            .children(refresh)
            .children(self.press_buttons(n, r, cx))
            .child(act.xsmall());
        let note = r.note.as_ref().map(|(text, tone)| {
            div()
                .w_full()
                .pl(rems(MARK_WIDE))
                .whitespace_normal()
                .text_xs()
                .text_color(tone.hsla(cx))
                .child(text.clone())
        });
        v_flex()
            .id(id("row"))
            .test_support()
            .aria_label(SharedString::from(r.label()))
            .px_1()
            .py_1()
            .when(n > 0, |d| {
                d.border_t_1().border_color(Tone::Border.hsla(cx))
            })
            .child(first)
            .children(below)
            .children(note)
            .into_any_element()
    }
}

/// The shape of a row's state, by what its colour means.
pub(super) fn mark(r: &Row) -> Ring {
    match r.state.1 {
        _ if r.busy => Ring::Running,
        Tone::Failed => Ring::Failed,
        Tone::Waiting => Ring::NeedsYou,
        Tone::Success => Ring::Done,
        Tone::Running => Ring::Running,
        _ => Ring::Todo,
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
        let rows = self.rows(cx);
        if rows.is_empty() {
            return div().into_any_element();
        }
        let few = prs::shown(&rows);
        let hidden = rows.len() - few;
        let up = self.up(&rows);
        let lines: Vec<AnyElement> = rows[..up]
            .iter()
            .enumerate()
            .map(|(n, r)| self.block(n, r, cx).unwrap_or_else(|| self.row(n, r, cx)))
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
                    this.take_cards(cx);
                    cx.notify();
                }))
        });
        v_flex()
            .id("pr-strip")
            .test_support()
            .flex_none()
            .when(!self.boxed, |d| {
                d.px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(Tone::Border.hsla(cx))
                    .bg(Tone::Surface.hsla(cx).opacity(0.6))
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
