//! The 结果 tab as a GPUI entity: reads what [`super::model`] needs for the task shown, again
//! when a task or run changed, and draws one column of text wide enough to read.

use std::path::Path;
use std::time::Duration;

use captain_client::CallOptions;
use gpui_kit::base::text::TextView;
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Entity, FontWeight, SharedString, Subscription, Task,
    TestSupportExt as _, WeakEntity, Window, base::MarkdownExtensions, div, px, rems,
};
use serde_json::Value;

use super::dropped;
use super::made::Made;
use super::model::{self, Criterion, Replies, Sub};
use super::shots::Shots;
use super::shots_view;
use super::tables::Drawn;
use super::tables_view::{self, TablesView};
use super::web::MadePage;
use super::words::split;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::store::model::{Data, Node};
use crate::ui::diagram::with_diagrams;
use crate::ui::meant::as_meant;
use crate::ui::parts;
use crate::ui::scroll;
use crate::ui::tone::Tone;
use crate::views::asks::verdict::Mark;
use crate::views::captain::bubbles::{now_secs, text_style};
use crate::views::captain::links;
use crate::views::problem::reason;
use crate::views::sidebar::menu::Say;
use crate::views::status_mark::StatusMark;
use crate::views::task::menu::calls::Call;
use crate::views::task::prs_view::PrStrip;
use crate::views::task::shipped::Item;
use crate::views::task::{shipped, verdicts};
use crate::{t, tf};

/// Between two reads: news comes in bursts, and a read opens the agents' logs.
const PAUSE: Duration = Duration::from_secs(3);
/// About 45 Chinese characters a line.
const WIDTH: f32 = 760.;

/// What the last read found.
#[derive(Debug, Default)]
struct Read {
    replies: Replies,
    verdicts: Value,
    /// The worker's evidence note, when no last words are left.
    note: Option<String>,
    /// Where the work went when no PR has it, e.g. straight onto main.
    shipped: Option<(String, Tone)>,
    /// The subtasks an agent dropped, in one line.
    dropped: Option<String>,
    /// The task was reopened after its verdict, which is then an earlier round's.
    old_verdict: bool,
    tables: Option<Drawn>,
    shots: Shots,
    failed: Option<String>,
}

struct Body {
    words: String,
    first: Entity<TextViewState>,
    rest: Option<Entity<TextViewState>>,
}

pub struct ResultTab {
    store: Entity<Store>,
    say: Say,
    task: String,
    made: Entity<Made>,
    web: Option<MadePage>,
    read: Option<Read>,
    /// The words shown, laid out.
    body: Option<Body>,
    /// The tables it made, drawn.
    tables: Option<TablesView>,
    /// Why the last check did not pass, laid out.
    why: Option<(String, Entity<TextViewState>)>,
    /// What the person unfolded.
    all_words: bool,
    all_checks: bool,
    read_at: Option<u64>,
    /// The cancelled subtasks that read looked at.
    cancelled: Vec<(String, String)>,
    reading: Option<Task<()>>,
    _subs: [Subscription; 2],
}

impl std::fmt::Debug for ResultTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResultTab")
            .field("task", &self.task)
            .finish_non_exhaustive()
    }
}

impl ResultTab {
    pub fn new(
        store: Entity<Store>,
        prs: Entity<PrStrip>,
        say: Say,
        cx: &mut Context<Self>,
    ) -> Self {
        let made = cx.new(|cx| Made::new(store.clone(), prs, say.clone(), cx));
        let subs = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&made, |_, _, cx| cx.notify()),
        ];
        Self {
            store,
            say,
            task: String::new(),
            made,
            web: None,
            read: None,
            body: None,
            tables: None,
            why: None,
            all_words: false,
            all_checks: false,
            read_at: None,
            cancelled: Vec::new(),
            reading: None,
            _subs: subs,
        }
    }

    /// The page went away.
    pub fn rest(&mut self, cx: &mut Context<Self>) {
        self.made.update(cx, Made::rest);
    }

    /// The page shows `task`. Called on every draw, so a tab nobody looks at reads nothing.
    pub fn open(&mut self, task: &str, cx: &mut Context<Self>) {
        if self.task != task {
            task.clone_into(&mut self.task);
            self.read = None;
            self.body = None;
            self.tables = None;
            self.why = None;
            self.all_words = false;
            self.all_checks = false;
            self.read_at = None;
            self.reading = None;
        }
        self.made.update(cx, |m, cx| m.follow(task, cx));
        let page = self.made.read(cx).page(cx).map(Path::to_owned);
        MadePage::follow(&mut self.web, task, page, cx);
        let data = self.store.read(cx).data();
        let news = Self::news(data);
        // The tree arrives after its news: those of a task that just finished come with it.
        let cancelled = dropped::cancelled(data, task);
        if self.reading.is_some() || (self.read_at == Some(news) && self.cancelled == cancelled) {
            return;
        }
        self.read_at = Some(news);
        self.cancelled = cancelled;
        self.fetch(cx);
    }

    fn news(data: &Data) -> u64 {
        data.news("task") + data.news("run")
    }

    fn call(&self, c: &Call, cx: &App) -> Task<crate::store::live::Reply> {
        let store = self.store.read(cx);
        store.call(c.method, &c.params, &CallOptions::default(), cx)
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let result = self.call(&model::result_call(&self.task), cx);
        let (method, params) = verdicts::fetch(&self.task);
        let judged = self.call(&Call::new(method, params, ""), cx);
        let (store, task) = (self.store.clone(), self.task.clone());
        let cancelled = self.cancelled.clone();
        self.reading = Some(cx.spawn(async move |this, cx| {
            let mut read = Read::default();
            match result.await {
                Ok(v) => read.replies = model::replies(&v),
                Err(e) => {
                    let why = reason(&e);
                    read.failed =
                        Some(tf!("读不到结果：{why}", "Could not read the result: {why}"));
                }
            }
            read.verdicts = judged.await.unwrap_or_default();
            let Some(items) = Self::history(&this, &task, cx).await else {
                return;
            };
            let mut by_agents = Vec::new();
            for (id, title) in cancelled {
                let Some(items) = Self::history(&this, &id, cx).await else {
                    return;
                };
                by_agents.extend(dropped::by_agent(&title, &items));
            }
            read.dropped = dropped::line(&by_agents);
            if read.replies.reply.is_none() {
                read.note = model::evidence_note(&items);
            }
            read.old_verdict = shipped::verdict_is_old(&items);
            let way = shipped::read(&items);
            read.shipped = way
                .outcome
                .filter(|_| !way.outcome_old)
                .map(|(text, tone, _)| (text, tone));
            read.tables = tables_view::read(&store, &task, cx).await;
            read.shots = shots_view::read(&store, &task, cx).await;
            let _ = this.update(cx, |this, cx| this.show(read, cx));
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                // Drawn again, `open` looks for news that came meanwhile.
                cx.notify();
            });
        }));
    }

    /// The whole history of `task`; `None` when the page is gone.
    async fn history(this: &WeakEntity<Self>, task: &str, cx: &mut AsyncApp) -> Option<Vec<Item>> {
        let (mut items, mut cursor) = (Vec::new(), None::<String>);
        for _ in 0..shipped::MAX_PAGES {
            let call = shipped::history_call(task, cursor.as_deref());
            let page = this.update(cx, |this, cx| this.call(&call, cx)).ok()?;
            let (more, next) = page
                .await
                .map(|v| shipped::read_page(&v))
                .unwrap_or_default();
            items.extend(more);
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }
        Some(items)
    }

    fn show(&mut self, mut read: Read, cx: &mut Context<Self>) {
        self.tables = TablesView::next(self.tables.take(), read.tables.take(), cx);
        let words = match &read.replies.reply {
            Some(r) => Some(&r.text),
            None => read.note.as_ref(),
        };
        let words = words.map(|w| model::without_images(w));
        let named = words.as_deref().unwrap_or_default();
        let below = &read.replies.subtasks;
        self.made.update(cx, |m, cx| m.read(named, below, cx));
        // The same words stay laid out, so a selection in them survives a read.
        if self.body.as_ref().map(|b| &b.words) != words.as_ref() {
            self.body = words.map(|words| {
                let mut md = |text: &str| cx.new(|cx| TextViewState::markdown(&as_meant(text), cx));
                let (first, rest) = split(&words);
                let (first, rest) = (md(first), (!rest.is_empty()).then(|| md(rest)));
                Body { words, first, rest }
            });
        }
        let why = model::why(&read.verdicts);
        if self.why.as_ref().map(|(w, _)| w) != why.as_ref() {
            self.why = why.map(|w| {
                // Each line of a command's output on its own.
                let lines = w.replace('\n', "  \n");
                let md = cx.new(|cx| TextViewState::markdown(&as_meant(&lines), cx));
                (w, md)
            });
        }
        self.read = Some(read);
        cx.notify();
    }

    /// A link the agent wrote: an address in the browser, anything else as a file of the task.
    fn follow_link(&self, url: &str, cx: &mut Context<Self>) {
        let (done, say) = (links::open_in_task(url, &self.task, cx), self.say.clone());
        cx.spawn(async move |_, cx| {
            if let Some((text, tone)) = done.await {
                cx.update(|cx| say(text, tone == Tone::Failed, cx));
            }
        })
        .detach();
    }

    fn answer(&self, state: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let read = self.read.as_ref()?;
        let done = matches!(state, "done" | "cancelled");
        if state == "draft" {
            // A leader has only spoken about its plan so far, perhaps one word to Captain.
            let text = t!(
                "计划还没批准，还没有结果",
                "The plan is not approved yet, so there is no result"
            );
            return Some(muted("result-none", text.into(), cx));
        }
        let Some(body) = &self.body else {
            if self.store.read(cx).data().waits_for_pick(&self.task) {
                return Some(self.to_pick(cx));
            }
            let data = self.store.read(cx).data();
            let part = data
                .node(&self.task)
                .is_some_and(|n| model::is_part(data, n));
            if part && read.failed.is_none() {
                return None;
            }
            let text = match (&read.failed, done) {
                (Some(e), _) => e.clone(),
                (None, true) => t!(
                    "没有找到 agent 最后写的话",
                    "The agent's last words were not found"
                )
                .into(),
                (None, false) if self.made.read(cx).is_empty(cx) => t!(
                    "还没有产出。做出来的网站、PR 和文件会出现在这里。",
                    "Nothing yet. The pages, PRs and files it makes will show here."
                )
                .into(),
                (None, false) => t!(
                    "agent 还没写结果",
                    "The agent has not written its result yet"
                )
                .into(),
            };
            return Some(muted("result-none", text, cx));
        };
        let from = read.replies.reply.as_ref().map_or_else(
            || {
                t!(
                    "没有找到 agent 最后写的话，这是它交活时记下的依据",
                    "The agent's last words were not found: this is the evidence it noted"
                )
                .to_owned()
            },
            |r| model::signature(r, done, now_secs()),
        );
        let first = Self::words("result-answer", &body.first, cx);
        let Some(rest) = &body.rest else {
            let from = muted("result-from", from, cx);
            return Some(v_flex().gap_2().child(first).child(from).into_any_element());
        };
        let title = t!("它写的其余部分", "The rest of what it wrote");
        let open = self.all_words;
        let line = fold_line("result-more", title, (from, Tone::Muted), open, cx).on_click(
            cx.listener(|this, _, _, cx| {
                this.all_words = !this.all_words;
                cx.notify();
            }),
        );
        let rest = open.then(|| Self::words("result-rest", rest, cx));
        Some(
            v_flex()
                .gap_3()
                .child(first)
                .child(line)
                .children(rest)
                .into_any_element(),
        )
    }

    /// Its versions are done and none is picked yet: they are on the page beside this one.
    fn to_pick(&self, cx: &Context<Self>) -> AnyElement {
        let id = self.task.clone();
        let text = t!(
            "评测的几个版本做完了。选一个，它的结果就会显示在这里。",
            "The versions of the eval are done. Pick one, and its result shows here."
        );
        let go = parts::primary("result-pick", t!("去选", "Pick one")).on_click(move |_, _, cx| {
            let (id, tab) = (id.clone(), TaskTab::Trial);
            nav::go(Route::Task { id, tab }, cx);
        });
        v_flex()
            .gap_3()
            .child(muted("result-none", text.into(), cx))
            .child(h_flex().child(go))
            .into_any_element()
    }

    fn words(id: &'static str, md: &Entity<TextViewState>, cx: &Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let view = TextView::new(md)
            .style(text_style(cx))
            .selectable(true)
            .markdown_extensions(with_diagrams(MarkdownExtensions::default().raw_html(false)))
            .on_link_click(move |url, ev, _, cx| {
                if !ev.is_right_click() {
                    let _ = this.update(cx, |t, cx| t.follow_link(url, cx));
                }
            });
        div().id(id).test_support().child(view).into_any_element()
    }

    /// The criteria in one line; what did not hold shows without a press.
    fn checks(&self, list: &[Criterion], by: Option<String>, cx: &Context<Self>) -> AnyElement {
        let (count, tone) = model::tally(list);
        let note = by.map_or_else(|| count.clone(), |by| format!("{count} · {by}"));
        let open = self.all_checks;
        let rows = list
            .iter()
            .enumerate()
            .filter(|(_, c)| open || matches!(c.mark, Some(Mark::Fail | Mark::Unchecked)))
            .map(|(i, c)| criterion(i, c, cx));
        v_flex()
            .gap_2()
            .child(
                fold_line(
                    "result-checks",
                    "Acceptance Criteria",
                    (note, tone),
                    open,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.all_checks = !this.all_checks;
                    cx.notify();
                })),
            )
            .children(rows)
            .into_any_element()
    }
}

/// A title that opens what is under it, with what to know of that beside it.
fn fold_line(
    id: &'static str,
    title: &'static str,
    (note, tone): (String, Tone),
    open: bool,
    cx: &App,
) -> impl StatefulInteractiveElement + IntoElement + use<> {
    let mark = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    parts::row(id, false, cx)
        .test_support()
        .aria_label(SharedString::from(format!("{title} {note}")))
        .aria_expanded(open)
        .gap_2()
        .child(Icon::new(mark).small().text_color(Tone::Muted.hsla(cx)))
        .child(
            div()
                .flex_none()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(tone.hsla(cx))
                .child(note),
        )
}

fn muted(id: &'static str, text: String, cx: &App) -> AnyElement {
    line(id, text, Tone::Muted, cx)
}

fn line(id: &'static str, text: String, tone: Tone, cx: &App) -> AnyElement {
    let text = SharedString::from(text);
    div()
        .id(id)
        .test_support()
        .aria_label(text.clone())
        .text_xs()
        .text_color(tone.hsla(cx))
        .child(text)
        .into_any_element()
}

fn section(title: &'static str, rows: Vec<AnyElement>, cx: &App) -> Option<AnyElement> {
    (!rows.is_empty()).then(|| {
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Tone::Text.hsla(cx))
                    .child(title),
            )
            .children(rows)
            .into_any_element()
    })
}

fn criterion(i: usize, c: &Criterion, cx: &App) -> AnyElement {
    let (sign, word) = c.mark.map_or(("·", ""), Mark::sign);
    let tone = match sign {
        "✓" => Tone::Success,
        "✗" => Tone::Caution,
        _ => Tone::Muted,
    };
    h_flex()
        .id(SharedString::from(format!("result-check-{i}")))
        .test_support()
        .aria_label(SharedString::from(format!("{word} {}", c.text)))
        .items_start()
        .gap_2()
        .text_sm()
        .child(div().w_4().text_color(tone.hsla(cx)).child(sign))
        .child(div().flex_1().min_w_0().child(c.text.clone()))
        .into_any_element()
}

fn subtask(s: &Sub, cx: &App) -> AnyElement {
    let id = s.id.clone();
    parts::row(
        SharedString::from(format!("result-sub-{}", s.id)),
        false,
        cx,
    )
    .test_support()
    .aria_label(SharedString::from(s.title.clone()))
    .items_start()
    .on_click(move |_, _, cx| {
        let id = id.clone();
        let tab = TaskTab::Result;
        nav::go(Route::Task { id, tab }, cx);
    })
    // The mark beside the title's line, not above it.
    .child(div().pt(rems(0.25)).child(StatusMark::new(
        SharedString::from(format!("result-ring-{}", s.id)),
        s.status,
    )))
    .child(
        v_flex()
            .flex_1()
            .min_w_0()
            .child(div().text_sm().truncate().child(s.title.clone()))
            .children(s.said.clone().map(|said| {
                div()
                    .text_xs()
                    .truncate()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(said)
            })),
    )
    .into_any_element()
}

impl Render for ResultTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = v_flex().id("result-tab");
        let data = self.store.read(cx).data();
        let Some(n) = data.node(&self.task) else {
            return v_flex().size_full().child(page);
        };
        // Finished again since that read: the verdict is the new one, and the next read says so.
        let stale = self.reading.is_some() || self.read_at != Some(Self::news(data));
        let old = self.read.as_ref().is_some_and(|r| r.old_verdict)
            && !(stale && n.display_state == "done");
        let judged = Node {
            verdict: n.verdict.clone().filter(|_| !old),
            ..n.clone()
        };
        let n = &judged;
        let head = model::headline(data, n);
        let replies = self.read.as_ref().map(|r| &r.replies.subtasks[..]);
        let subs = model::subtasks(data, &self.task, replies.unwrap_or_default());
        let none = Value::Null;
        let checks = model::criteria(n, self.read.as_ref().map_or(&none, |r| &r.verdicts));
        let way = self.read.as_ref().and_then(|r| r.shipped.clone());
        let dropped = self.read.as_ref().and_then(|r| r.dropped.clone());
        // Beside the criteria when they all hold, which is where the count is.
        let folded = head.tone == Tone::Success && !checks.is_empty();
        let judge = head.by.clone().filter(|_| !folded);
        let title = SharedString::from(head.text.clone());
        let answer = self.answer(&n.display_state, cx);
        // What did not pass is what the person has to act on: it may not wait under a long answer.
        let wrong = checks
            .iter()
            .any(|c| matches!(c.mark, Some(Mark::Fail | Mark::Unchecked)));
        let passed = head.tone == Tone::Success;
        let why = (self.why.as_ref())
            .filter(|_| n.verdict.as_ref().is_some_and(|v| v.result != "pass"))
            .map(|(_, md)| Self::words("result-why", md, cx));
        let by = head.by.clone().filter(|_| passed);
        let checks = (!checks.is_empty()).then(|| self.checks(&checks, by, cx));
        let (first, checks) = if wrong {
            (checks, None)
        } else {
            (None, checks)
        };
        let made = (!self.made.read(cx).is_empty(cx)).then(|| self.made.clone());
        let tables = self.tables.as_ref().map(TablesView::show);
        // Of a task with parts they are one thing among others.
        let (tables, more_tables) = if subs.is_empty() {
            (tables, None)
        } else {
            (None, tables)
        };
        let subs = subs.iter().map(|s| subtask(s, cx)).collect();
        let head = v_flex()
            .gap_1()
            .child(
                div()
                    .id("result-head")
                    .test_support()
                    .aria_label(title.clone())
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(head.tone.hsla(cx))
                    .child(title),
            )
            .children(judge.map(|by| muted("result-by", by, cx)))
            .children(way.map(|(text, tone)| line("result-shipped", text, tone, cx)))
            .children(dropped.map(|text| muted("result-dropped", text, cx)));
        let web = self.web.as_ref().map(|w| w.draw(cx));
        // The page itself says more than its picture.
        let shots = self.read.as_ref().filter(|_| web.is_none());
        let shots = shots.and_then(|r| shots_view::show(&r.shots, cx));
        let (above, head) = match &web {
            Some(_) => (Some(head), None),
            None => (None, Some(head)),
        };
        let words = v_flex()
            .w_full()
            .max_w(px(WIDTH))
            .mx_auto()
            .px_6()
            .py_6()
            .gap_6()
            .children(head)
            .children(why)
            .children(first)
            .children(shots)
            .children(tables)
            .children(made)
            .children(answer)
            .children(more_tables)
            .children(checks)
            .children(section(t!("子任务", "Subtasks"), subs, cx));
        let words = scroll::page("result-scroll", page.child(words));
        v_flex()
            .size_full()
            .children(above.map(|head| head.flex_none().px_6().pt_4().pb_3()))
            .children(web)
            .child(div().flex_1().min_h_0().w_full().child(words))
    }
}
