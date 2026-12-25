//! The plan tab (TUI plan tab, mockup screen 3): PLAN.md rendered with open comments highlighted,
//! the review bar, the comment column and the task table. This file holds the state; `flow.rs`,
//! `bar.rs` and `comments.rs` draw the rest. All decisions live in the platform-free modules beside it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use captain_client::CallOptions;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable as _, MouseButton, Pixels, Point, ScrollHandle,
    Subscription, TestSupportExt as _, Window, div, px,
};

use super::actions::{Action, refusal};
use super::compose::About;
use super::data::PlanData;
use super::document::Document;
use super::fetch::{apply, reads};
use super::model::{Card, cards};
use super::round_bar::Watch;
use super::side::{LIST_W, TEXT_W};
use super::table::TaskTable;
use super::unread::Unread;
use crate::app::{nav, sidebar_width};
use crate::store::Store;
use crate::store::live::Reply;
use crate::ui::kept;
use crate::ui::tone::Tone;
use crate::ui::typing::sends;
use crate::views::asks::view::Cards;
use crate::views::problem::was_offline;
use crate::{t, tf};

/// How long a notice that something worked stays up.
const NOTICE_FADES: std::time::Duration = std::time::Duration::from_secs(6);

#[allow(clippy::struct_excessive_bools)] // independent states of the page
pub struct PlanPage {
    pub(super) task: String,
    pub(super) data: PlanData,
    /// (root, sum of the store's event counts) last read: reads again when either moves.
    pub(super) seen: Option<(String, u64)>,
    pub(super) doc: Document,
    pub(super) shown: String,
    pub(super) highlights_stale: bool,
    /// The box for a new comment, and what it is about when not the whole plan (`compose.rs`).
    pub(super) note: Entity<TextareaState>,
    pub(super) about: Option<About>,
    /// The open thread and the box for a reply (`threads.rs`).
    pub(super) thread: Option<String>,
    pub(super) reply: Entity<TextareaState>,
    /// The thread opened last: where "next comment" goes on from.
    pub(super) last_thread: Option<String>,
    /// The thread's list, and how many comments it showed: a new one scrolls it to the bottom.
    pub(super) thread_scroll: ScrollHandle,
    pub(super) thread_seen: usize,
    /// Where the left button went down in the document: a press that barely moved is a click.
    pub(super) down_at: Option<Point<Pixels>>,
    /// The last notice: (text, is an error).
    pub(super) notice: Option<(String, bool)>,
    /// Bumped by every notice, so a fading one only clears itself if nothing replaced it.
    said: u64,
    /// A box's text is on its way to the daemon; it leaves the box when that worked.
    pub(super) sending: bool,
    /// How many comments of the person's the page shows once it has read the last one sent.
    pub(super) commented: usize,
    pub(super) source: bool,
    /// The person opened the folded brief (`fold.rs`).
    pub(super) unfolded: bool,
    /// The person closed the brief though an open comment is in it.
    pub(super) shut: bool,
    /// What is folded now, in file offsets.
    pub(super) folded: Option<Range<usize>>,
    /// The text is shown without its empty plan: the task ran straight away.
    pub(super) bare: bool,
    /// Decisions whose code the person opened (`true`) or closed.
    pub(super) code_open: HashMap<usize, bool>,
    /// How many options of a decision fit next to each other (`compare.rs`).
    pub(super) abreast: usize,
    /// Options picked that the comments do not have yet (`swaps.rs`).
    pub(super) picks: Vec<super::swaps::Pick>,
    /// What someone else changed since the person read the plan (`unread.rs`).
    pub(super) unread: Unread,
    /// Where those changes are (`marked.rs`).
    pub(super) marks: super::marked::Marks,
    /// The bar shows all it has to say, not only the first of it.
    pub(super) bar_open: bool,
    /// Where the writer is with the person's words (`round_bar.rs`).
    pub(super) watch: Watch,
    /// Reads of the plan not answered yet.
    reading: usize,
    /// The comments as last read, in the order of the text.
    pub(super) talk: Vec<Card>,
    /// The section of the plan that the person reads (`toc.rs`).
    pub(super) chosen: super::sections::Section,
    /// The task that the person just gave a subtask: the page goes with it (`toc.rs`).
    pub(super) split: Option<String>,
    /// The tree of tasks at the left (`beside.rs`).
    pub(super) beside: super::beside::Beside,
    /// Too narrow for the comments beside the text.
    pub(super) narrow: bool,
    /// They are open over it.
    pub(super) list_over: bool,
    /// The list was shut, and shows only for the comment that is written or read now.
    pub(super) lent: bool,
    pub(super) list_scroll: ScrollHandle,
    /// The settled ones show too.
    pub(super) settled_open: bool,
    /// Lets ⌘↵ reach the page while nothing inside it has focus.
    pub(super) focus: FocusHandle,
    /// The mockup as the person looks at it (`mockup_view.rs`).
    pub(super) mockup: super::mockup_view::Open,
    /// Its pages as small pictures (`mockup_small.rs`).
    pub(super) small: super::mockup_small::Small,
    pub(super) store: Entity<Store>,
    /// The subtasks, edited in place under the plan prose.
    pub(super) table: Entity<TaskTable>,
    /// The questions its writer still has for the person.
    pub(super) asks: Entity<Cards>,
    _store: Subscription,
    _boxes: [Subscription; 5],
    _table: Subscription,
}

/// A box that grows with its text: a pasted list or code keeps its lines (12/22).
fn several_lines(window: &mut Window, cx: &mut Context<TextareaState>) -> TextareaState {
    TextareaState::new(window, cx)
        .auto_grow(1, 8)
        .submit_on_enter(true)
}

impl std::fmt::Debug for PlanPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanPage")
            .field("task", &self.task)
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}

/// The least width for the comments beside the text.
const BESIDE: Pixels = px(LIST_W + TEXT_W);

impl PlanPage {
    pub fn new(task: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let sub = cx.observe(&store, |p, _, cx| p.sync(cx));
        let task = task.into();
        let hint = t!("写评论，回车发送", "Comment, Enter sends");
        let note = cx.new(|cx| several_lines(window, cx).placeholder(hint));
        let hint = t!("写回复，回车发送", "Reply, Enter sends");
        let reply = cx.new(|cx| several_lines(window, cx).placeholder(hint));
        let boxes = [
            cx.subscribe_in(&note, window, |p, input, ev: &InputEvent, window, cx| {
                if sends(ev, input, window, cx) {
                    p.send_note(window, cx);
                }
            }),
            cx.subscribe_in(&reply, window, |p, input, ev: &InputEvent, window, cx| {
                if sends(ev, input, window, cx) {
                    p.send_reply(window, cx);
                }
            }),
            kept::keep(format!("plan {task} comment"), &note, window, cx),
            kept::keep(format!("plan {task} reply"), &reply, window, cx),
            // The buttons under the box come with its first words.
            cx.observe(&note, |_, _, cx| cx.notify()),
        ];
        let table = cx.new(|cx| TaskTable::new(&task, window, cx));
        let on_table = cx.subscribe_in(&table, window, |p, _, ev, window, cx| {
            p.on_table(ev, window, cx);
        });
        let mut page = Self {
            asks: cx.new(|cx| Cards::of_plan(task.clone(), cx)),
            task,
            data: PlanData::default(),
            seen: None,
            doc: Document::new(cx),
            shown: String::new(),
            highlights_stale: false,
            note,
            about: None,
            thread: None,
            reply,
            last_thread: None,
            thread_scroll: ScrollHandle::new(),
            thread_seen: 0,
            down_at: None,
            notice: None,
            said: 0,
            sending: false,
            commented: 0,
            source: false,
            unfolded: false,
            shut: false,
            folded: None,
            bare: false,
            code_open: HashMap::new(),
            abreast: 1,
            picks: Vec::new(),
            unread: Unread::default(),
            marks: super::marked::Marks::default(),
            bar_open: false,
            watch: Watch::new(cx),
            reading: 0,
            talk: Vec::new(),
            chosen: super::sections::Section::default(),
            split: None,
            beside: super::beside::Beside::default(),
            narrow: false,
            list_over: false,
            lent: false,
            list_scroll: ScrollHandle::new(),
            settled_open: false,
            focus: cx.focus_handle(),
            mockup: super::mockup_view::Open::default(),
            small: super::mockup_small::Small::default(),
            store,
            table,
            _store: sub,
            _boxes: boxes,
            _table: on_table,
        };
        page.about_again(cx);
        page.pick_up(cx);
        cx.observe_self(|p, cx| p.keep_picks(cx)).detach();
        page.sync(cx);
        page
    }

    /// Lets ⌘↵ work as soon as the page shows: a page reached from a card's 去计划页 had no focus
    /// anywhere (#649).
    #[must_use]
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        // The arrows go from task to task at once; ⌘↵ comes through to the page.
        self.tree(cx)
            .map_or_else(|| self.focus.clone(), |t| t.read(cx).focus_handle(cx))
    }

    /// The rendered PLAN.md, for tests and driver scripts that place the pointer on its text.
    #[must_use]
    pub fn text(&self) -> &Document {
        &self.doc
    }

    /// What the person wrote here and did not send yet: a cell, a new task's title or a comment.
    #[must_use]
    pub fn unsent_words(&self, cx: &App) -> Option<String> {
        let words = self.table.read(cx).unsent_text(cx);
        words
            .into_iter()
            .chain([&self.note, &self.reply].map(|b| b.read(cx).value().to_string()))
            .find(|w| !w.trim().is_empty())
    }

    /// Reads the tree again when the store's state moved, as the TUI's `Feed` does.
    pub(super) fn sync(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).data().connected {
            self.notice.take_if(|(text, _)| was_offline(text));
        }
        self.show_archiving(cx);
        let (root, bumps) = {
            let d = self.store.read(cx).data();
            (
                d.root_of(&self.task).to_owned(),
                d.connects + d.bumps.values().sum::<u64>(),
            )
        };
        self.grow_tree(&root, cx);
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
            self.commented = 0;
        }
        self.seen = Some((root.clone(), bumps));
        for (part, method, params) in reads(&root) {
            self.reading += 1;
            let reply = self
                .store
                .read(cx)
                .call(method, &params, &CallOptions::default(), cx);
            cx.spawn(async move |this, cx| {
                let r = reply.await;
                let _ = this.update(cx, |p, cx| {
                    p.reading = p.reading.saturating_sub(1);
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
        self.forget_read(cx);
        self.landed(cx);
    }

    /// Something was read: the page shows it.
    pub(super) fn landed(&mut self, cx: &mut Context<Self>) {
        self.compare(self.reading == 0, cx);
        self.data.archiving = self.archiving_now(cx);
        let data = self.data.clone();
        self.table.update(cx, |t, cx| t.set(data, cx));
        self.show_talk(cx);
        self.follow_mockup(cx);
        self.take_pictures(cx);
        self.highlights_stale = true;
        self.follow_thread(cx);
        if self.reading == 0 {
            self.send_picks(cx);
        }
        cx.notify();
    }

    /// The store marks a task before the first request goes out, and nothing is read again for that.
    fn show_archiving(&mut self, cx: &mut Context<Self>) {
        let now = self.archiving_now(cx);
        if now != self.data.archiving {
            self.data.archiving.clone_from(&now);
            self.table.update(cx, |t, cx| t.show_archiving(now, cx));
            cx.notify();
        }
    }

    /// The store's list loses an archived task before this page has read its tree again: until then
    /// the row stays as it is, or it would come back for a moment.
    fn archiving_now(&self, cx: &App) -> HashSet<String> {
        let d = self.store.read(cx).data();
        let (all, was) = (self.data.nodes.iter(), &self.data.archiving);
        all.filter(|n| d.is_archiving(&n.id) || (was.contains(&n.id) && d.node(&n.id).is_none()))
            .map(|n| n.id.clone())
            .collect()
    }

    /// The comments as the data has them now.
    pub(super) fn show_talk(&mut self, cx: &mut Context<Self>) {
        let had = self.newest_answers().first().map(|c| c.id.clone());
        let mut talk = cards(&self.data);
        self.mark_new(&mut talk, cx);
        self.talk = talk;
        self.stay_with_tasks(cx);
        self.lay_out(cx);
        self.sort_talk();
        self.tell_tree(cx);
        let newest = self.newest_answers().first().map(|c| c.id.clone());
        // In the list it may stand below the window. Not from under a thread that is being read.
        if newest != had
            && self.thread.is_none()
            && let Some(id) = newest
        {
            self.reveal(&id);
        }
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
        if a.call.method == "ask.answer" && r.is_ok() {
            self.spoke(cx);
            // Until the page reads again: that review can't be answered twice.
            let gone = a.call.params["id"].as_str();
            self.data.reviews.retain(|r| Some(r.id.as_str()) != gone);
        }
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

    /// What the sidebar and other panels leave for this page. Counted from the window alone, the
    /// column cut the table's last ones off at 1100 px (12/23).
    pub(super) fn room(&self, window: &Window, cx: &App) -> Pixels {
        let text = self.doc.width();
        if text == px(0.) {
            return window.viewport_size().width - px(sidebar_width::DEFAULT);
        }
        text + px(self.list_takes(cx) + self.tree_takes(cx))
    }

    /// No room for the comments beside the text: they go before the tree does.
    pub(super) fn crowded(&self, room: Pixels, cx: &App) -> bool {
        room < BESIDE + px(self.tree_width(room, cx))
    }

    /// Reads the tree again though the store did not move: a slow store may not have yet.
    pub(super) fn reread(&mut self, cx: &mut Context<Self>) {
        self.seen = None;
        self.sync(cx);
        cx.notify();
    }
}

impl PlanPage {
    fn not_read(&self, cx: &App) -> impl IntoElement + use<> {
        let words = if !self.store.read(cx).data().connected {
            t!(
                "还没读到计划：没连上 Quoll 后台，连上后会显示。",
                "The plan has not been read: not connected to the Quoll daemon. It shows once connected."
            )
            .to_owned()
        } else if let Some(why) = self.data.error.as_ref().filter(|_| self.reading == 0) {
            tf!("没读到计划：{why}", "The plan could not be read: {why}")
        } else {
            t!("正在读计划…", "Reading the plan…").to_owned()
        };
        div()
            .id("plan-not-read")
            .test_support()
            .flex_1()
            .p_4()
            .text_color(Tone::Muted.hsla(cx))
            .child(words)
    }
}

impl Render for PlanPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.paint_highlights(cx);
        let room = self.room(window, cx);
        cx.on_next_frame(window, move |p, window, cx| {
            let now = p.room(window, cx);
            if p.crowded(now, cx) != p.crowded(room, cx)
                || p.fits(window) != p.abreast
                || (p.tree_width(now, cx) - p.tree_wants()).abs() > 0.5
            {
                cx.notify();
            }
        });
        self.share_out(room, cx);
        self.follow_tree(window, cx);
        let narrow = self.crowded(room, cx);
        if std::mem::replace(&mut self.narrow, narrow) != narrow {
            self.lay_out(cx);
        }
        let abreast = self.fits(window);
        if std::mem::replace(&mut self.abreast, abreast) != abreast {
            // Another height for every decision, also off screen.
            self.doc.list.remeasure_items(0..self.doc.rows.len());
        }
        if self.table.update(cx, |t, cx| t.pushed_add(window, cx)) {
            cx.on_next_frame(window, |p, _, cx| p.reveal_add(cx));
        }
        // A tree always has its root, so no node means not read yet, never "a plan with no tasks"
        // (exploratory test 12/23).
        let unread = self.data.nodes.is_empty();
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
            .on_mouse_move(cx.listener(Self::drag_line))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::end_drag))
            .size_full()
            .children(self.bar(cx))
            .children(
                (self.questions(cx) > 0)
                    .then(|| Cards::section(&self.asks, cx))
                    .flatten(),
            )
            .child(
                h_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .map(|row| {
                        // A page laid out for a whole window is hard to read in half of one: it
                        // takes the tree's room too.
                        if let Some(large) = self.mockup_large(cx).filter(|_| !unread) {
                            return row.child(large);
                        }
                        // The tree comes from the store, which has it before the plan is read.
                        row.children(self.left(cx)).child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .children(self.strip(cx))
                                .children(self.way_up(cx))
                                .map(|col| {
                                    if unread {
                                        col.child(self.not_read(cx))
                                    } else {
                                        col.child(self.document(cx))
                                    }
                                }),
                        )
                    })
                    .children(self.side(cx))
                    .children(self.toast(cx)),
            )
    }
}
