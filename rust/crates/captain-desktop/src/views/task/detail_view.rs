//! The task's detail beside its terminal, drawn from [`super::detail::Detail`]. Only the status
//! mark and the verdict take a colour; text is body or muted grey.
//!
//! Luke 12/21: design A. Title, then the verdict as a badge (who gave it beside it; a click opens
//! the verdicts), then key-figure tiles (progress, cost), then one grey line of the rest;
//! tasks named here open their page on a click; the brief and done-when are sections that fold
//! to a few lines with 展开. The page scrolls this panel; it only lays it out.

use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, SharedString, TestSupportExt as _,
    Window, div,
};

use super::detail::{Detail, Evidence, TaskRef, folded, from_last_round, is_long, line_chars};
use super::detail_card::{pill, tiles};
use super::files_view::FilesPanel;
use super::verdicts::{self, VerdictRow};
use super::{requests, shipped};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::ui::marks;
use crate::ui::menu::{MenuExt, Pick};
use crate::ui::tone::Tone;
use crate::views::lessons::given::GivenPanel;
use crate::views::sidebar::menu::{self, Say};
use crate::views::standing::tone;
use crate::views::status::Status;
use crate::views::status_mark::{FADED, StatusMark};
use crate::views::task::menu::Item;
use crate::{t, tf};
use captain_client::CallOptions;

/// A folded brief or done-when shows this many lines.
const FOLDED_LINES: usize = 4;

/// The verdict list under the verdict line, once asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdicts {
    Loading,
    Rows(Vec<VerdictRow>),
    Failed,
}

/// What the panel reads from the task's history.
#[derive(Debug, Default, PartialEq, Eq)]
struct FromHistory {
    /// What the person asked for later.
    requests: String,
    /// Reopened after its newest verdict (Y25).
    old_verdict: bool,
}

/// The detail block; `id`s are `detail-*` for the driver.
pub struct DetailPanel {
    store: Entity<Store>,
    detail: Option<Detail>,
    /// What it made, once there is a task.
    files: Option<Entity<FilesPanel>>,
    lessons: Entity<GivenPanel>,
    brief_open: bool,
    done_open: bool,
    /// Shown under the verdict line; `None` = folded.
    verdicts: Option<Verdicts>,
    /// What the task's history says, and the history events it was read at.
    read: FromHistory,
    requests_at: Option<u64>,
    /// The store's `connects` when the detail was last set.
    connects: u64,
    requests_open: bool,
    /// Where the title's right-click menu reports; no menu until the page sets it.
    say: Option<Say>,
    /// How many characters a line of the column holds, from its width ([`line_chars`]).
    chars: usize,
}

impl std::fmt::Debug for DetailPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DetailPanel")
            .field("detail", &self.detail)
            .finish_non_exhaustive()
    }
}

impl DetailPanel {
    #[must_use]
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let lessons = cx.new(|cx| GivenPanel::new(store.clone(), cx));
        // The first lesson makes room for the list.
        cx.observe(&lessons, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            lessons,
            detail: None,
            files: None,
            brief_open: false,
            done_open: false,
            verdicts: None,
            read: FromHistory::default(),
            requests_at: None,
            connects: 0,
            requests_open: false,
            say: None,
            chars: line_chars(super::side_width::DEFAULT),
        }
    }

    /// The column's width, so a long text folds to what four lines hold at that width.
    pub fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let chars = line_chars(width);
        if chars != self.chars {
            self.chars = chars;
            cx.notify();
        }
    }

    /// The list of files this column shows, once a task is open.
    #[must_use]
    pub fn files(&self) -> Option<&Entity<FilesPanel>> {
        self.files.as_ref()
    }

    /// The task's title, as last shown.
    #[must_use]
    pub fn title(&self) -> &str {
        self.detail.as_ref().map_or("", |d| &d.title)
    }

    /// The title gets the task menu, as in the sidebar; picks report through `say`.
    pub fn set_say(&mut self, say: Say) {
        self.say = Some(say);
    }

    /// The task menu on the title (the sidebar's), when the page gave a `say`.
    fn with_menu<E: MenuExt + IntoElement + 'static>(
        &self,
        title: E,
        id: &str,
        cx: &App,
    ) -> AnyElement {
        let known = self.store.read(cx).data().node(id).is_some();
        let Some(say) = self.say.clone().filter(|_| known) else {
            return title.into_any_element();
        };
        let menu = menu::of(&self.store, id);
        let (store, id) = (self.store.clone(), id.to_owned());
        let pick: Pick = Rc::new(move |picked, window, cx| {
            if let Some(item) = Item::from_id(picked) {
                menu::pick(&say, &store, &id, item, window, cx);
            }
        });
        title.captain_menu_with(menu, pick).into_any_element()
    }

    /// The task's detail, redrawn from the store. A new verdict refreshes an open list.
    pub fn set(&mut self, next: Option<Detail>, cx: &mut Context<Self>) {
        let same_task = self.detail.as_ref().map(|d| &d.id) == next.as_ref().map(|d| &d.id);
        let new_verdict =
            self.detail.as_ref().map(|d| &d.evidence) != next.as_ref().map(|d| &d.evidence);
        if !same_task {
            self.brief_open = false;
            self.done_open = false;
            self.verdicts = None;
            self.read = FromHistory::default();
            self.requests_at = None;
            self.requests_open = false;
        }
        let connects = self.store.read(cx).data().connects;
        let again = std::mem::replace(&mut self.connects, connects) != connects;
        let refetch = same_task && (new_verdict || again) && self.verdicts.is_some();
        if self.detail != next {
            self.detail = next;
            cx.notify();
        }
        if refetch {
            self.fetch_verdicts(cx);
        }
        self.follow_lists(cx);
        // A reopening and a verdict change what the history says about the verdict too.
        let data = self.store.read(cx).data();
        let logged = data.news("task.logged")
            + data.news("task.updated")
            + data.news("task.verdict_recorded");
        if self.detail.is_some() && self.requests_at != Some(logged) {
            self.requests_at = Some(logged);
            self.fetch_requests(cx);
        }
    }

    fn follow_lists(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.detail.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        let files = self.files.clone().unwrap_or_else(|| {
            let files = cx.new(|_| FilesPanel::new(self.store.clone(), self.say.clone()));
            // The first file makes room for the list.
            cx.observe(&files, |_, _, cx| cx.notify()).detach();
            self.files = Some(files.clone());
            files
        });
        files.update(cx, |f, cx| f.follow(&id, cx));
        self.lessons.update(cx, |l, cx| l.follow(&id, cx));
    }

    fn fetch_requests(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.detail.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let (mut history, mut cursor) = (Vec::new(), None);
            for _ in 0..shipped::MAX_PAGES {
                let call = shipped::history_call(&id, cursor.as_deref());
                let Ok(page) = this.update(cx, |this, cx| {
                    let store = this.store.read(cx);
                    store.call(call.method, &call.params, &CallOptions::default(), cx)
                }) else {
                    return;
                };
                let Ok(page) = page.await else { return };
                let (items, next) = shipped::read_page(&page);
                history.extend(items);
                cursor = next;
                if cursor.is_none() {
                    break;
                }
            }
            let read = FromHistory {
                requests: requests::text(&requests::requests(&history)),
                old_verdict: shipped::verdict_is_old(&history),
            };
            let _ = this.update(cx, |this, cx| {
                let same = this.detail.as_ref().is_some_and(|d| d.id == id);
                if same && this.read != read {
                    this.read = read;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_verdicts(&mut self, cx: &mut Context<Self>) {
        if self.verdicts.take().is_none() {
            self.fetch_verdicts(cx);
        }
        cx.notify();
    }

    fn fetch_verdicts(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.detail.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        self.verdicts = Some(Verdicts::Loading);
        let (method, params) = verdicts::fetch(&id);
        let task = self
            .store
            .read(cx)
            .call(method, &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let got = task.await;
            let _ = this.update(cx, |this, cx| {
                // Folded, or another task, while it loaded: drop the answer.
                if this.verdicts.is_none() || this.detail.as_ref().map(|d| &d.id) != Some(&id) {
                    return;
                }
                let data = this.store.read(cx).data().clone();
                this.verdicts = Some(match got {
                    Ok(v) => Verdicts::Rows(verdicts::rows(&v, &data, now_s())),
                    Err(_) => Verdicts::Failed,
                });
                cx.notify();
            });
        })
        .detach();
    }
}

fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn line(id: &'static str, text: String, tone: Tone, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(SharedString::from(text.clone()))
        .text_xs()
        .text_color(tone.hsla(cx))
        .whitespace_normal()
        .child(text)
        .into_any_element()
}

/// Text that acts on a click: underlined on hover, as the links column's entries. A `link` is
/// underlined all the time: a bare white name did not read as clickable (Mac mini check 12/21).
fn clickable(
    id: impl Into<ElementId>,
    text: String,
    (tone, link): (Tone, bool),
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .text_xs()
        .text_color(tone.hsla(cx))
        .cursor_pointer()
        .when(link, gpui_kit::Styled::underline)
        .hover(gpui_kit::Styled::underline)
        .on_click(on_click)
        .test_support()
        .aria_label(SharedString::from(text.clone()))
        .child(text)
        .into_any_element()
}

fn open_task(id: &str, cx: &mut App) {
    let to = Route::Task {
        id: id.to_owned(),
        tab: TaskTab::Work,
    };
    nav::go(to, cx);
}

/// What it waits for and who waits for it; once nobody waits any more, only the order.
fn dependencies(x: &Detail, cx: &App) -> Vec<AnyElement> {
    let waiting = if x.holds.len() == 1 {
        t!(" 在等它", " waits for it")
    } else {
        t!(" 在等它", " wait for it")
    };
    [
        ("detail-waits", t!("⇠ 等 ", "⇠ waits for "), "", &x.waits),
        ("detail-holds", "⇢ ", waiting, &x.holds),
        (
            "detail-before",
            t!("⇠ 前一步 ", "⇠ comes after "),
            "",
            &x.before,
        ),
        (
            "detail-after",
            t!("⇢ 后一步 ", "⇢ comes before "),
            "",
            &x.after,
        ),
    ]
    .into_iter()
    .filter(|(.., refs)| !refs.is_empty())
    .map(|(id, head, tail, refs)| task_refs(id, head.into(), tail.into(), refs, cx))
    .collect()
}

/// `⇠ 等 [A]、[B]` with each task a link to its page. With one task the whole row opens it: a
/// click on 在等它 or the gap missed before.
fn task_refs(
    id: &'static str,
    head: String,
    tail: String,
    refs: &[TaskRef],
    cx: &App,
) -> AnyElement {
    let only = (refs.len() == 1).then(|| refs[0].id.clone());
    let mut row = h_flex()
        .id(id)
        .when_some(only, |row, to| {
            row.cursor_pointer()
                .on_click(move |_: &ClickEvent, _, cx| open_task(&to, cx))
        })
        .test_support()
        .aria_label(SharedString::from(format!(
            "{head}{}{tail}",
            refs.iter()
                .map(|r| r.title.as_str())
                .collect::<Vec<_>>()
                .join(t!("、", ", "))
        )))
        .flex_wrap()
        .gap_x_1()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(head);
    for (i, r) in refs.iter().enumerate() {
        let to = r.id.clone();
        let sep = if i + 1 < refs.len() {
            t!("、", ",")
        } else {
            ""
        };
        row = row.child(clickable(
            SharedString::from(format!("{id}-{}", r.id)),
            format!("{}{sep}", r.title),
            (Tone::Text, true),
            cx,
            move |_: &ClickEvent, _, cx| {
                // The row may open a task too: this click is the name's alone.
                cx.stop_propagation();
                open_task(&to, cx);
            },
        ));
    }
    if !tail.is_empty() {
        row = row.child(tail);
    }
    row.into_any_element()
}

impl DetailPanel {
    /// `仓库 x ▾`: a click opens 换仓库…. Plain text where the page has no menu.
    fn repo(&self, x: &Detail, cx: &App) -> Option<AnyElement> {
        let text = x.repo.clone()?;
        let Some(say) = self.say.clone() else {
            return Some(line("detail-repo", text, Tone::Muted, cx));
        };
        let (store, id) = (self.store.clone(), x.id.clone());
        Some(clickable(
            "detail-repo",
            format!("{text} ▾"),
            (Tone::Muted, false),
            cx,
            move |_: &ClickEvent, window, cx| {
                menu::pick(&say, &store, &id, Item::Repo, window, cx);
            },
        ))
    }

    /// The brief, the done-when, and what the person asked for after that.
    fn sections(&self, x: &Detail, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let asked = t!(
            "你后来的要求（和完成条件不一样时，按这里的算）",
            "Asked later (wins over the criteria)"
        );
        [
            (
                "detail-brief",
                t!("任务说明", "Brief"),
                &x.brief,
                self.brief_open,
            ),
            (
                "detail-acceptance",
                t!("Acceptance Criteria", "Acceptance Criteria"),
                &x.acceptance,
                self.done_open,
            ),
            (
                "detail-requests",
                asked,
                &self.read.requests,
                self.requests_open,
            ),
        ]
        .into_iter()
        .filter_map(|(id, head, body, open)| Self::section(self.chars, id, head, body, open, cx))
        .collect()
    }

    /// A heading and its text, folded to a few lines when long.
    fn section(
        chars: usize,
        id: &'static str,
        head: &str,
        body: &str,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if body.is_empty() {
            return None;
        }
        let long = is_long(body, FOLDED_LINES, chars);
        let text = div()
            .id(id)
            .test_support()
            .aria_label(SharedString::from(body.to_owned()))
            .text_sm()
            .text_color(Tone::Text.hsla(cx))
            .whitespace_normal()
            .child(if long && !open {
                marks::styled(&folded(body, FOLDED_LINES, chars), cx)
            } else {
                marks::styled(body, cx)
            });
        let toggle = long.then(|| {
            let label = if open {
                t!("收起 ▴", "Show less ▴")
            } else {
                t!("展开 ▾", "Show more ▾")
            };
            clickable(
                SharedString::from(format!("{id}-toggle")),
                label.to_owned(),
                (Tone::Muted, false),
                cx,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let open = match id {
                        "detail-brief" => &mut this.brief_open,
                        "detail-requests" => &mut this.requests_open,
                        _ => &mut this.done_open,
                    };
                    *open = !*open;
                    cx.notify();
                }),
            )
        });
        Some(
            v_flex()
                .gap_1()
                .mt_1()
                .pt_2()
                .border_t_1()
                .border_color(Tone::Border.hsla(cx))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(Tone::Text.hsla(cx))
                        .child(head.to_owned()),
                )
                .child(text)
                .children(toggle)
                .into_any_element(),
        )
    }

    /// `✓ 验收 PASS 6/6 · 验收者 · opus ▾`, and the verdicts under it once clicked.
    fn verdict(
        &self,
        kind: Evidence,
        text: &str,
        by: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tone = match kind {
            Evidence::Pass => Tone::Success,
            Evidence::Bad => Tone::Caution,
            Evidence::Checking | Evidence::Old => Tone::Muted,
        };
        if kind == Evidence::Checking {
            return div()
                .id("detail-evidence")
                .test_support()
                .aria_label(SharedString::from(text.to_owned()))
                .child(pill(text.to_owned(), tone, cx))
                .into_any_element();
        }
        let mark = if self.verdicts.is_some() {
            "▴"
        } else {
            "▾"
        };
        let sign = match kind {
            Evidence::Pass => "✓",
            Evidence::Old => "↺",
            _ => "⚠",
        };
        let by = by.map_or_else(String::new, |b| tf!("{b} 判定", "by {b}"));
        let head = h_flex()
            .id("detail-evidence")
            .gap_2()
            .flex_wrap()
            .cursor_pointer()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_verdicts(cx)))
            .test_support()
            .aria_label(SharedString::from(format!("{text} {by} {mark}")))
            .child(pill(format!("{sign} {text}"), tone, cx))
            .child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .hover(gpui_kit::Styled::underline)
                    .child(format!("{by} {mark}")),
            );
        let mut col = v_flex().gap_1().child(head);
        match &self.verdicts {
            None => {}
            Some(Verdicts::Loading) => {
                col = col.child(line(
                    "detail-verdicts",
                    t!("读取中…", "Loading…").into(),
                    Tone::Muted,
                    cx,
                ));
            }
            Some(Verdicts::Failed) => {
                col = col.child(line(
                    "detail-verdicts",
                    verdicts::none_text(true),
                    Tone::Muted,
                    cx,
                ));
            }
            Some(Verdicts::Rows(rows)) if rows.is_empty() => {
                col = col.child(line(
                    "detail-verdicts",
                    verdicts::none_text(false),
                    Tone::Muted,
                    cx,
                ));
            }
            Some(Verdicts::Rows(rows)) => {
                let items = rows.iter().enumerate().map(|(i, r)| {
                    v_flex()
                        .id(SharedString::from(format!("detail-verdict-{i}")))
                        .test_support()
                        .aria_label(SharedString::from(format!("{}\n{}", r.head, r.summary)))
                        .gap_0p5()
                        .pl_2()
                        .border_l_1()
                        .border_color(Tone::Border.hsla(cx))
                        .child(
                            div()
                                .text_xs()
                                .text_color(
                                    if r.pass { Tone::Success } else { Tone::Caution }.hsla(cx),
                                )
                                .child(r.head.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(Tone::Text.hsla(cx))
                                .whitespace_normal()
                                .child(marks::styled(&r.summary, cx)),
                        )
                });
                col = col.child(v_flex().id("detail-verdicts").gap_1().children(items));
            }
        }
        col.into_any_element()
    }
}

impl Render for DetailPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(x) = self.detail.clone() else {
            return v_flex().id("task-detail").into_any_element();
        };
        let mut rows: Vec<AnyElement> = vec![
            h_flex()
                .gap_1()
                .when(x.status == Status::Archiving, |r| r.opacity(FADED))
                // The verdict badge under it carries its own mark: two ✓ stacked read twice.
                .children(x.evidence.is_none().then(|| {
                    StatusMark::new(
                        SharedString::from(format!("detail-mark-{}", x.id)),
                        x.status,
                    )
                }))
                .child(
                    // Without a width to wrap in, a long title ran out of the column.
                    div().flex_1().min_w_0().child(
                        self.with_menu(
                            div()
                                .id("detail-title")
                                .test_support()
                                .aria_label(SharedString::from(format!(
                                    "{} {}",
                                    x.title,
                                    x.status.label()
                                )))
                                .text_lg()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .whitespace_normal()
                                .child(x.title.clone()),
                            &x.id,
                            cx,
                        ),
                    ),
                )
                .into_any_element(),
        ];
        rows.extend((x.standing.clone()).map(|s| line("detail-standing", s, tone(x.status), cx)));
        let evidence = if self.read.old_verdict {
            from_last_round(x.evidence.clone())
        } else {
            x.evidence.clone()
        };
        if let Some((kind, text)) = &evidence {
            rows.push(self.verdict(*kind, text, x.judged_by.as_deref(), cx));
        }
        // Above the figures and the brief: what the task was for (Luke 12/23).
        rows.extend(
            self.files
                .clone()
                .filter(|f| !f.read(cx).is_empty())
                .map(IntoElement::into_any_element),
        );
        rows.extend(tiles(&x.tiles, cx));
        if !x.meta.is_empty() {
            rows.push(line("detail-meta", x.meta.clone(), Tone::Muted, cx));
        }
        rows.extend(self.repo(&x, cx));
        rows.extend(dependencies(&x, cx));
        if !x.reshaped.is_empty() {
            let all = x.reshaped.join("\n");
            rows.push(line("detail-reshaped", all, Tone::Muted, cx));
        }
        if x.options > 0 {
            let t = tf!(
                "{} 个拆法待选：在计划页选一个",
                "{} splits to choose from: pick one on the plan page",
                x.options
            );
            rows.push(line("detail-options", t, Tone::Text, cx));
        }
        rows.extend(self.sections(&x, cx));
        if !self.lessons.read(cx).is_empty() {
            rows.push(self.lessons.clone().into_any_element());
        }
        v_flex()
            .id("task-detail")
            .gap_2()
            .p_3()
            .children(rows)
            .into_any_element()
    }
}
