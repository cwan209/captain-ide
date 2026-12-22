//! The plan tab (TUI plan tab, mockup screen 3): PLAN.md rendered with open comments highlighted,
//! the review bar, the comment column and the task table. This file holds the state and the
//! document; `bar.rs` and `comments.rs` draw the rest. All decisions live in the platform-free modules beside it.

use std::ops::Range;

use captain_client::CallOptions;
use gpui_kit::base::MarkdownExtensions;
use gpui_kit::base::text::TextView;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::text::{RangeHighlight, TextViewState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, FocusHandle, MouseButton, Pixels, Point, ScrollHandle, SharedString,
    Subscription, TestSupportExt as _, Window, div,
};

use super::actions::{Action, refusal};
use super::anchor::{highlights, spans};
use super::comments::Draft;
use super::data::{Field, PlanData};
use super::fetch::{apply, reads};
use super::labels::{Shown, shown_plain};
use super::popover::Pop;
use super::table::ops::Edit;
use super::table::{TableEvent, TaskTable};
use crate::app::nav;
use crate::store::Store;
use crate::store::live::Reply;
use crate::ui::diagram::with_diagrams;
use crate::ui::menu::{Menu, MenuExt as _};
use crate::ui::tone::Tone;
use crate::ui::typing::sends;
use crate::views::asks::view::Cards;
use crate::views::problem::was_offline;
use crate::{t, tf};

/// How long a notice that something worked stays up.
const NOTICE_FADES: std::time::Duration = std::time::Duration::from_secs(6);

pub struct PlanPage {
    pub(super) task: String,
    pub(super) data: PlanData,
    /// (root, sum of the store's event counts) last read: reads again when either moves.
    seen: Option<(String, u64)>,
    pub(super) doc: Entity<TextViewState>,
    shown: String,
    /// `shown` as the rendered page reads it; selections and highlights map through it.
    pub(super) labels: Shown,
    highlights_stale: bool,
    /// The last selection, kept while the person clicks into the comment box.
    pub(super) pending: Option<Range<usize>>,
    pub(super) draft: Entity<InputState>,
    pub(super) drafting: Draft,
    /// The comment popover, when open, and where the click that opened it was.
    pub(super) pop: Option<Pop>,
    pub(super) pop_at: Option<Point<Pixels>>,
    pub(super) pop_input: Entity<InputState>,
    /// The thread's list, and how many comments it showed: a new one scrolls it to the bottom.
    pub(super) pop_scroll: ScrollHandle,
    pub(super) pop_seen: usize,
    /// Where the left button went down in the document: a press that barely moved is a click.
    pub(super) down_at: Option<Point<Pixels>>,
    /// The last notice: (text, is an error).
    pub(super) notice: Option<(String, bool)>,
    /// Bumped by every notice, so a fading one only clears itself if nothing replaced it.
    said: u64,
    /// A box's text is on its way to the daemon; it leaves the box when that worked.
    pub(super) sending: Option<Draft>,
    pub(super) source: bool,
    /// The person opened the folded brief (`fold.rs`).
    unfolded: bool,
    /// What is folded now, in file offsets.
    folded: Option<Range<usize>>,
    /// Lets ⌘↵ reach the page while nothing inside it has focus.
    pub(super) focus: FocusHandle,
    pub(super) store: Entity<Store>,
    /// The subtasks, edited in place under the plan prose.
    pub(super) table: Entity<TaskTable>,
    /// The questions its writer still has for the person.
    pub(super) asks: Entity<Cards>,
    _store: Subscription,
    _enter: Subscription,
    _pop_enter: Subscription,
    _table: Subscription,
}

impl std::fmt::Debug for PlanPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanPage")
            .field("task", &self.task)
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}

impl PlanPage {
    pub fn new(task: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let sub = cx.observe(&store, |p, _, cx| p.sync(cx));
        let draft = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!(
                "选中计划里的文字，写评论",
                "Select plan text to comment"
            ))
        });
        // #658: Enter in the comment box did nothing; only the 发送 button sent.
        let enter = cx.subscribe_in(&draft, window, |p, input, ev: &InputEvent, window, cx| {
            if sends(ev, input, window, cx) {
                p.submit(window, cx);
            }
        });
        let pop_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("写评论，回车发送", "Comment, Enter sends"))
        });
        let pop_enter = cx.subscribe_in(
            &pop_input,
            window,
            |p, input, ev: &InputEvent, window, cx| {
                if sends(ev, input, window, cx) {
                    p.submit(window, cx);
                }
            },
        );
        let table = cx.new(|cx| TaskTable::new(window, cx));
        let on_table = cx.subscribe_in(
            &table,
            window,
            |p, _, ev: &TableEvent, window, cx| match ev {
                TableEvent::Edit(e) => {
                    // The last edit's notice must not stand for this one while it runs.
                    p.notice = None;
                    p.run_edit(e.clone(), cx);
                }
                TableEvent::Notice(text, bad) => p.say((text.clone(), *bad), cx),
                TableEvent::Comment(id) => p.start(Draft::Node(id.clone()), window, cx),
            },
        );
        let task = task.into();
        let mut page = Self {
            asks: cx.new(|cx| Cards::of_plan(task.clone(), cx)),
            task,
            data: PlanData::default(),
            seen: None,
            doc: cx.new(|cx| TextViewState::markdown("", cx).hit_testable(true)),
            shown: String::new(),
            labels: Shown::default(),
            highlights_stale: false,
            pending: None,
            draft,
            drafting: Draft::Comment,
            pop: None,
            pop_at: None,
            pop_input,
            pop_scroll: ScrollHandle::new(),
            pop_seen: 0,
            down_at: None,
            notice: None,
            said: 0,
            sending: None,
            source: false,
            unfolded: false,
            folded: None,
            focus: cx.focus_handle(),
            store,
            table,
            _store: sub,
            _enter: enter,
            _pop_enter: pop_enter,
            _table: on_table,
        };
        page.sync(cx);
        page
    }

    /// Lets ⌘↵ work as soon as the page shows: a page reached from a card's 去计划页 had no focus
    /// anywhere (#649).
    #[must_use]
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// The rendered PLAN.md, for tests and driver scripts that place the pointer on its text.
    #[must_use]
    pub fn text(&self) -> &Entity<TextViewState> {
        &self.doc
    }

    /// Reads the tree again when the store's state moved, as the TUI's `Feed` does.
    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).data().connected {
            self.notice.take_if(|(text, _)| was_offline(text));
        }
        let (root, bumps) = {
            let d = self.store.read(cx).data();
            (
                d.root_of(&self.task).to_owned(),
                d.connects + d.bumps.values().sum::<u64>(),
            )
        };
        if self.seen.as_ref() == Some(&(root.clone(), bumps)) {
            // Nothing to read again, but a run may have started or ended: the bar shows whether
            // a plan check still runs.
            cx.notify();
            return;
        }
        if self.data.root_id != root {
            self.data = PlanData {
                root_id: root.clone(),
                ..PlanData::default()
            };
        }
        self.seen = Some((root.clone(), bumps));
        for (part, method, params) in reads(&root) {
            let reply = self
                .store
                .read(cx)
                .call(method, &params, &CallOptions::default(), cx);
            cx.spawn(async move |this, cx| {
                let r = reply.await;
                let _ = this.update(cx, |p, cx| {
                    apply(&mut p.data, part, r);
                    p.landed(cx);
                });
            })
            .detach();
        }
    }

    /// Shows `data` as if it had just been read (tests feed the page this way).
    #[cfg(test)]
    pub(super) fn show(&mut self, data: PlanData, cx: &mut Context<Self>) {
        self.data = data;
        self.landed(cx);
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        // The plan was answered some other way: an empty 要求修改 box has nothing left to ask.
        if let Draft::SendBack(ask) = &self.drafting
            && !self.data.reviews.iter().any(|r| r.id == *ask)
            && self.draft.read(cx).value().trim().is_empty()
        {
            self.drafting = Draft::Comment;
        }
        let data = self.data.clone();
        self.table.update(cx, |t, cx| t.set(data, cx));
        let md = self.data.doc.as_ref().map_or("", |d| d.markdown.as_str());
        let folded = (!self.unfolded)
            .then(|| super::fold::region(&self.data))
            .flatten();
        if md != self.shown || folded != self.folded {
            self.folded = folded;
            self.shown = md.to_owned();
            // Titles, briefs and acceptance are plain words; only the plan's prose is Markdown.
            let mut plain: Vec<Range<usize>> = self
                .data
                .doc
                .as_ref()
                .map(|doc| spans(&self.data, doc))
                .unwrap_or_default()
                .into_iter()
                .filter(|s| matches!(s.field, Field::Title | Field::Brief | Field::Acceptance))
                .map(|s| s.range)
                .collect();
            plain.sort_by_key(|r| r.start);
            self.labels = shown_plain(md, &plain);
            if let Some(r) = &self.folded {
                self.labels = std::mem::take(&mut self.labels).without(r);
            }
            let mut text = self.labels.text.clone();
            // No plan to show: the note above says so, "no plan prose yet" said it was missing.
            if super::model::no_plan(&self.data).is_some()
                && self
                    .data
                    .doc
                    .as_ref()
                    .is_some_and(|d| d.prose().trim().is_empty())
                && let Some(at) = text.rfind(super::labels::plan_heading())
            {
                text.truncate(at);
            }
            self.doc.update(cx, |s, cx| s.set_text(&text, cx));
            self.pending = None;
            // The words a new comment was about may have moved; a thread finds its words again.
            if matches!(self.pop, Some(Pop::New(_))) {
                self.pop = None;
                self.drafting = Draft::Comment;
            }
        }
        self.highlights_stale = true;
        self.follow_thread();
        cx.notify();
    }

    /// Highlights wait for the Markdown to finish parsing; render calls this until they land.
    fn paint_highlights(&mut self, cx: &mut Context<Self>) {
        if !self.highlights_stale || self.doc.read(cx).is_parsing() {
            return;
        }
        let ranges: Vec<Range<usize>> = self
            .data
            .doc
            .as_ref()
            .map(|doc| {
                highlights(&self.data, doc)
                    .into_iter()
                    .map(|(_, r)| r)
                    .collect()
            })
            .unwrap_or_default();
        let tint = Tone::Caution.hsla(cx).opacity(0.25);
        let labels = &self.labels;
        let done = self.doc.update(cx, |s, cx| {
            let rendered = s.rendered_text();
            let marks: Vec<RangeHighlight> = ranges
                .into_iter()
                .filter_map(|r| rendered.range_for_source(labels.range_to_shown(&r)))
                .map(|r| RangeHighlight::new(r, tint))
                .collect();
            s.set_range_highlights(marks, cx)
        });
        self.highlights_stale = done.is_err();
    }

    /// Shows a notice. One that says something worked fades after a few seconds, so it never
    /// reads as the outcome of a later step (Mac mini 12/21); a refusal stays until replaced.
    pub(super) fn say(&mut self, notice: (String, bool), cx: &mut Context<Self>) {
        self.said += 1;
        let (said, bad) = (self.said, notice.1);
        self.notice = Some(notice);
        cx.notify();
        if bad {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FADES).await;
            let _ = this.update(cx, |p, cx| {
                if p.said == said {
                    p.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Sends an action; the notice says how it went. The store's events bring the new state.
    pub(super) fn run(&mut self, a: Action, cx: &mut Context<Self>) {
        let opts = CallOptions {
            confirmed: a.call.confirmed,
            ..CallOptions::default()
        };
        let reply = self
            .store
            .read(cx)
            .call(a.call.method, &a.call.params, &opts, cx);
        cx.spawn(async move |this, cx| {
            let r = reply.await;
            let _ = this.update(cx, |p, cx| p.ran(&a, &r, cx));
        })
        .detach();
    }

    /// Says how an action went and reads the page again.
    pub(super) fn ran(&mut self, a: &Action, r: &Reply, cx: &mut Context<Self>) {
        self.say(
            match r {
                Ok(_) => (a.ok.clone(), false),
                Err(e) => (refusal(a, e), true),
            },
            cx,
        );
        // A fake or slow store may not bump: read again so the page shows the result.
        self.seen = None;
        self.sync(cx);
        cx.notify();
    }

    /// Sends a task table edit's calls one after another, stopping at the first refusal. A refusal
    /// after the first step says the edit stopped halfway, so the person knows to look.
    fn run_edit(&mut self, e: Edit, cx: &mut Context<Self>) {
        if let Some(m) = e.merges {
            return self.run_merge(m, cx);
        }
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let mut steps = e.steps.clone();
            let mut outcome = None;
            let mut i = 0;
            while let Some(a) = steps.get(i).cloned() {
                let total = steps.len();
                let opts = CallOptions {
                    confirmed: a.call.confirmed,
                    ..CallOptions::default()
                };
                let reply = cx.update(|cx| {
                    store
                        .read(cx)
                        .call(a.call.method, &a.call.params, &opts, cx)
                });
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
            let _ = this.update(cx, |p, cx| {
                p.say(outcome.unwrap_or((ok, false)), cx);
                p.seen = None;
                p.sync(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the tree again though the store did not move: a slow store may not have yet.
    pub(super) fn reread(&mut self, cx: &mut Context<Self>) {
        self.seen = None;
        self.sync(cx);
        cx.notify();
    }

    /// Opens and closes the task's own brief; nothing while there is nothing to fold.
    fn fold_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let shows = !self.source && (self.folded.is_some() || self.unfolded);
        let label = super::fold::label(&self.data, self.unfolded);
        shows.then(|| {
            div().child(
                crate::ui::parts::quiet("plan-brief-toggle", label).on_click(cx.listener(
                    |p, _, _, cx| {
                        p.unfolded = !p.unfolded;
                        p.landed(cx);
                    },
                )),
            )
        })
    }

    fn document(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let menu = Menu::new()
            .item(
                "comment",
                t!("评论选中文字", "Comment on selection"),
                Some('c'),
            )
            .item(
                "source",
                if self.source {
                    t!("看渲染", "Rendered")
                } else {
                    t!("看源码", "Source")
                },
                Some('s'),
            );
        let pick_this = this.clone();
        let body = if self.source {
            div()
                .font_family(crate::ui::mono(cx))
                .text_sm()
                .child(SharedString::from(self.shown.clone()))
                .into_any_element()
        } else {
            TextView::new(&self.doc)
                // Task text is plain words, not HTML: `<name>` must show as written.
                .markdown_extensions(with_diagrams(MarkdownExtensions::default().raw_html(false)))
                .selectable(true)
                .on_selection_change(move |sel, window, cx| {
                    let range = sel
                        .and_then(|s| s.source_range.clone())
                        .filter(|r| !r.is_empty());
                    let at = sel.and_then(|s| s.position);
                    if let Some(r) = range {
                        let _ = this.update(cx, |p, cx| {
                            let r = p.labels.range_to_source(&r);
                            p.open_new(r, at, window, cx);
                        });
                    }
                })
                .into_any_element()
        };
        div()
            .id("plan-doc")
            .test_support()
            .aria_label(t!("计划正文", "Plan text"))
            .flex_1()
            // Long lines wrap inside the document instead of pushing the column off the window.
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_5()
            .child(
                v_flex()
                    .gap_6()
                    .children(
                        super::model::no_plan(&self.data).map(|line| {
                            div().text_sm().text_color(Tone::Muted.hsla(cx)).child(line)
                        }),
                    )
                    .children(self.fold_button(cx))
                    .child(
                        // Selecting and clicking highlights is for the prose; the table has its own
                        // clicks.
                        div()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|p, ev: &gpui_kit::MouseDownEvent, _, _| {
                                    p.down_at = Some(ev.position);
                                }),
                            )
                            .on_mouse_up(MouseButton::Left, cx.listener(Self::doc_up))
                            .child(body),
                    )
                    // Adding a row there would not plan a task that already ran.
                    .children(
                        super::model::no_plan(&self.data)
                            .is_none()
                            .then(|| self.table.clone()),
                    ),
            )
            .captain_menu(
                std::rc::Rc::new(menu),
                std::rc::Rc::new(move |id, window, cx| {
                    let _ = pick_this.update(cx, |p, cx| {
                        if id == "comment" {
                            p.comment_selection(window, cx);
                        } else {
                            p.source = !p.source;
                            p.highlights_stale = true;
                            cx.notify();
                        }
                    });
                }),
            )
    }
}

impl Render for PlanPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.paint_highlights(cx);
        let narrow = window.viewport_size().width < gpui_kit::px(1080.);
        v_flex()
            .id("plan-page")
            .test_support()
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, _, window, cx| {
                    // A click on plain text focuses nothing; keep ⌘↵ working anyway.
                    if !p.focus.contains_focused(window, cx) {
                        window.focus(&p.focus, cx);
                    }
                }),
            )
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .children(self.bar(cx))
            .children(
                (self.questions(cx) > 0)
                    .then(|| Cards::section(&self.asks, cx))
                    .flatten(),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.document(cx))
                    .children((!narrow || self.has_talk()).then(|| self.column(cx))),
            )
            .children(self.popover(cx))
    }
}
