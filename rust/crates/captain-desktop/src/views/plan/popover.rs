//! The comment popover. Selecting words in the plan opens a comment box right at the words, and
//! clicking highlighted words opens their thread there, with Captain's replies under the person's
//! comment (Luke 12/21: "select, then the comment box pops up, not commenting at the side; the
//! agent's answers go under mine, like a thread").

use std::ops::Range;

use gpui_kit::component::text::CaretAffinity;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Context, KeyDownEvent, MouseUpEvent, Pixels, Point,
    ScrollHandle, SharedString, TestSupportExt as _, Window, anchored, deferred, div, point, px,
};

use super::actions::toggle_resolved;
use super::anchor::{Quote, highlights, quote_at, quote_in};
use super::comments::Draft;
use super::data::Field;
use super::model::{Card, as_read};
use super::page::PlanPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::one_line_tall;
use crate::{t, tf};

/// What the popover shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pop {
    /// A new comment on these PLAN.md source bytes.
    New(Range<usize>),
    /// A new comment on words of what a task's agent is told. PLAN.md as the page has it stops
    /// before the tasks, so these have no place there.
    Words(Quote),
    /// A thread: its comments in order and a reply box.
    Thread(String),
    /// A new comment on a whole task, where its row was clicked. The box in the column was at the
    /// top of the page: from a row further down the click seemed to do nothing (12/23).
    Task(String),
}

/// A press that moved less than this is a click, not a drag that selects.
const CLICK_SLOP: f32 = 4.;

impl PlanPage {
    /// Opens the comment box at the selected words (`range` in source bytes), or says why it can't.
    pub(super) fn open_new(
        &mut self,
        range: Range<usize>,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let can = self
            .data
            .doc
            .as_ref()
            .is_some_and(|d| quote_at(&self.data, d, range.clone()).is_some());
        if !can {
            self.notice = Some((
                t!(
                    "标题和任务信息行不能评论，选计划正文或任务说明里的文字",
                    "Headings and task fact lines can't be commented; select words in the plan or a task's text"
                )
                .to_owned(),
                true,
            ));
            cx.notify();
            return;
        }
        if self.show_pop(Pop::New(range.clone()), Draft::Comment, at, window, cx) {
            self.pending = Some(range);
        }
    }

    /// The comment box for `words`, bytes of the brief of the task `id` as its row shows it.
    pub(super) fn open_words(
        &mut self,
        id: &str,
        words: &Range<usize>,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let quote = self
            .data
            .node(id)
            .and_then(|n| quote_in(id, Field::Brief, &n.brief, words.clone()));
        // Blank words, or a text that is being read anew: a comment on the task reaches the same agent.
        let Some(quote) = quote else {
            return self.open_task(id, window, cx);
        };
        let draft = Draft::Words(quote.clone());
        self.show_pop(Pop::Words(quote), draft, at, window, cx);
    }

    pub(super) fn open_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Under the pointer, so that the row stays in sight.
        let at = window.mouse_position() + point(px(0.), px(12.));
        let (pop, draft) = (Pop::Task(id.to_owned()), Draft::Node(id.to_owned()));
        self.show_pop(pop, draft, Some(at), window, cx);
    }

    /// Opens a thread where its words are, or at `at` when they are not on screen.
    pub(super) fn open_thread(
        &mut self,
        id: String,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let words = self.words_of(&id);
        let in_table = self
            .data
            .threads
            .iter()
            .any(|t| t.id == id && t.state != "orphaned" && t.task_id != self.data.root_id);
        self.last_thread = Some(id.clone());
        if self.show_pop(Pop::Thread(id.clone()), Draft::Reply(id), at, window, cx) {
            // L23 (12/22): the box opened, and the person had to look for what it was about.
            if self.shut && words.as_ref().is_some_and(|r| self.doc.in_brief(r.start)) {
                self.shut = false;
                self.lay_out(cx);
            }
            if let Some(s) = self
                .talk
                .iter()
                .find(|c| Some(&c.id) == self.last_thread.as_ref())
                .and_then(|c| self.section_of(c))
            {
                self.choose(s, cx);
            }
            match words {
                Some(r) => self.doc.reveal(&r, cx),
                // Opened from its row: the table must not move away under the box.
                None if in_table && at.is_none() => self.doc.reveal_tasks(),
                None => {}
            }
            self.reveal_card();
            self.highlights_stale = true;
        }
    }

    /// The newest open comment on a task, at `at`. The count in the task's row opened an empty box
    /// for another comment, and the ones it counts were far below the table (12/23).
    pub(super) fn open_talk(
        &mut self,
        task: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.data.threads.iter().rev();
        let id = open
            .filter(|t| t.task_id == task && !t.resolved())
            .map(|t| t.id.clone())
            .next();
        match id {
            Some(id) => self.open_thread(id, Some(at), window, cx),
            None => self.start(Draft::Node(task.to_owned()), window, cx),
        }
    }

    /// The open box holds words that were not sent. Only 取消 and Esc drop them (exploratory test
    /// 12/22: a click beside the box did).
    pub(super) fn pop_written(&self, cx: &App) -> bool {
        self.pop.is_some() && !self.pop_input.read(cx).value().trim().is_empty()
    }

    /// Whether the open box may make way for another. If not, the box says why.
    pub(super) fn pop_gives_way(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.pop_written(cx) {
            return true;
        }
        let why = t!(
            "这里还有没发出的话，先发出去或点「取消」",
            "This box holds unsent text; send it or press Cancel first"
        );
        self.say((why.to_owned(), true), cx);
        cx.defer_in(window, |p, window, cx| {
            p.pop_input.update(cx, |s, cx| s.focus(window, cx));
        });
        false
    }

    /// The plan changed under a new comment's box: it follows its words. Words that are gone close
    /// an empty box; a written one stays, and its text goes to the words selected next.
    pub(super) fn follow_words(&mut self, before: &str, cx: &App) {
        let Some(Pop::New(r)) = &self.pop else {
            return;
        };
        let now = self.data.doc.as_ref().map_or("", |d| d.markdown.as_str());
        let words = before.get(r.clone()).filter(|w| !w.is_empty());
        let found = words.and_then(|w| {
            let at = now
                .match_indices(w)
                .map(|(at, _)| at)
                .min_by_key(|at| at.abs_diff(r.start))?;
            Some(at..at + w.len())
        });
        if found.is_none() && !self.pop_written(cx) {
            self.pop = None;
            self.drafting = Draft::Comment;
            return;
        }
        self.pending.clone_from(&found);
        self.pop = Some(Pop::New(found.unwrap_or_default()));
    }

    /// Whether it opened: a box with unsent words does not make way for another thread. A new
    /// comment's words move along to another selection.
    fn show_pop(
        &mut self,
        pop: Pop,
        d: Draft,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let words = |p: &Pop| matches!(p, Pop::New(_) | Pop::Words(_));
        let moves = self.pop.as_ref().is_some_and(words) && words(&pop);
        if self.pop.as_ref() != Some(&pop) && !moves {
            if !self.pop_gives_way(window, cx) {
                return false;
            }
            // Words left from before the page was built again (`ui::kept`) go to this box.
            if self.pop.is_some() {
                self.pop_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
        }
        self.pop = Some(pop);
        self.pop_seen = 0;
        self.follow_thread(cx);
        self.pop_at = at;
        self.drafting = d;
        self.notice = None;
        // After the click that opened it is done: the document takes focus on that same click,
        // and typing or Esc went nowhere (Mac mini check of #728).
        cx.defer_in(window, |p, window, cx| {
            p.pop_input.update(cx, |s, cx| s.focus(window, cx));
        });
        cx.notify();
        true
    }

    pub(super) fn close_pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pop.take().is_some() {
            self.highlights_stale = true;
            self.drafting = Draft::Comment;
            // What went wrong was about this box; the next one showed it as its own.
            self.notice.take_if(|(_, bad)| *bad);
            self.pop_input
                .update(cx, |s, cx| s.set_value("", window, cx));
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Keeps the newest comment in view: the answer to a reply lands under it (Mac mini check:
    /// replies and answers fell below the box's fold).
    pub(super) fn follow_thread(&mut self, cx: &mut Context<Self>) {
        let Some(Pop::Thread(id)) = &self.pop else {
            return;
        };
        let id = id.clone();
        self.read_answer(&id, cx);
        let n = self
            .data
            .threads
            .iter()
            .find(|t| t.id == id)
            .map_or(0, |t| t.comments.len());
        if n != self.pop_seen {
            self.pop_seen = n;
            self.pop_scroll.scroll_to_bottom();
        }
    }

    /// Where a thread's words are in PLAN.md.
    fn words_of(&self, id: &str) -> Option<Range<usize>> {
        let card = self.talk.iter().find(|c| c.id == id)?;
        card.range.clone()
    }

    /// The open comment after (or before) the last one opened, round the end; else the first.
    pub(super) fn step_thread(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The one opened last may be read and settled by now; the next is still counted from it.
        let last = self.last_thread.as_ref();
        let open = self.talk.iter();
        let open = open.filter(|c| !c.settled() || Some(&c.id) == last);
        let ids: Vec<String> = open.map(|c| c.id.clone()).collect();
        let n = ids.len();
        // The press on the button already closed the box, so it can't say which one was open.
        let now = ids
            .iter()
            .position(|x| Some(x) == self.last_thread.as_ref());
        let next = match (now, back) {
            (Some(i), false) => (i + 1) % n.max(1),
            (Some(0) | None, true) => n.saturating_sub(1),
            (Some(i), true) => i - 1,
            (None, false) => 0,
        };
        if let Some(id) = ids.into_iter().nth(next) {
            self.open_thread(id, None, window, cx);
        }
    }

    /// The open thread whose highlighted words hold this source offset.
    fn thread_at(&self, offset: usize) -> Option<String> {
        let doc = self.data.doc.as_ref()?;
        highlights(&self.data, doc)
            .into_iter()
            .find(|(_, r)| r.start <= offset && offset <= r.end)
            .map(|(id, _)| id)
    }

    /// A plain click (no drag, not a double click) on highlighted words opens their thread.
    pub(super) fn doc_up(
        &mut self,
        ev: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pressed = self.down_at.take();
        let moved = pressed.is_none_or(|p| {
            let (dx, dy) = (p.x - ev.position.x, p.y - ev.position.y);
            dx.abs() > px(CLICK_SLOP) || dy.abs() > px(CLICK_SLOP)
        });
        if moved || ev.click_count > 1 {
            return;
        }
        let hit = self.doc.source_at(ev.position, cx);
        let thread = hit.and_then(|h| self.thread_at(h));
        if let Some(id) = thread {
            self.open_thread(id, Some(ev.position), window, cx);
        }
    }

    /// The row the words end on, to sit the box under (or over, near the window's bottom), so it
    /// never covers what it is about; else where the click was.
    fn pop_place(&self, cx: &Context<Self>) -> Result<Bounds<Pixels>, Point<Pixels>> {
        let end = match &self.pop {
            Some(Pop::New(r)) => Some(r.end),
            Some(Pop::Thread(id)) => self.words_of(id).map(|r| r.end),
            Some(Pop::Words(_) | Pop::Task(_)) | None => None,
        };
        end.and_then(|e| self.doc.bounds_at(e, CaretAffinity::Upstream, cx))
            .ok_or_else(|| {
                self.pop_at
                    .unwrap_or_else(|| self.doc.origin() + point(px(24.), px(24.)))
            })
    }

    /// The thread's comments, the box to write in and its buttons: in the popover, or in the thread's
    /// card in the list (`side.rs`).
    pub(super) fn thread_box(&self, card: Option<&Card>, cx: &mut Context<Self>) -> AnyElement {
        let inner = v_flex()
            .gap_2()
            .min_h_0()
            .max_h(px(380.))
            .children(card.map(|c| Self::comments(c, &self.pop_scroll, cx)))
            .child(
                div().flex_none().child(
                    div()
                        .id("plan-pop-input")
                        .test_support()
                        .child(one_line_tall(&self.pop_input)),
                ),
            )
            .child(div().flex_none().child(self.pop_buttons(card, cx)))
            .children(self.notice_line(cx));
        if self.thread_in_list(cx) {
            // A press elsewhere leaves it open: shut under the pointer, the cards move up and the
            // click lands on another one.
            div()
                .id("plan-pop")
                .test_support()
                .on_key_down(cx.listener(|p, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        cx.stop_propagation();
                        p.close_pop(window, cx);
                    }
                }))
                .child(inner)
                .into_any_element()
        } else {
            inner.into_any_element()
        }
    }

    pub(super) fn popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.thread_in_list(cx) {
            return None;
        }
        let pop = self.pop.clone()?;
        let card = match &pop {
            Pop::Thread(id) => Some(self.talk.iter().find(|c| &c.id == id)?.clone()),
            Pop::New(_) | Pop::Words(_) | Pop::Task(_) => None,
        };
        let place = self.pop_place(cx);
        let quote = match (&pop, &card) {
            (_, Some(c)) => c.quote.clone(),
            // What the comment will be on, which is less than a selection over several fields.
            (Pop::New(r), None) => self
                .data
                .doc
                .as_ref()
                .and_then(|d| quote_at(&self.data, d, r.clone()))
                .map(|q| as_read(&q.quote))
                .unwrap_or_default(),
            (Pop::Words(q), None) => as_read(&q.quote),
            (Pop::Task(id), None) => super::model::about(&self.data, id).unwrap_or_default(),
            _ => String::new(),
        };
        let body = v_flex()
            .id("plan-pop")
            .test_support()
            .aria_label(t!("评论", "Comment"))
            .occlude()
            .w(px(360.))
            .max_h(px(420.))
            .p_3()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            // The page's own background, not the column's grey: the box must stand out over it.
            .bg(Tone::Background.hsla(cx))
            .shadow_lg()
            .on_key_down(cx.listener(|p, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    p.close_pop(window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|p, _, window, cx| {
                if !p.pop_written(cx) {
                    p.close_pop(window, cx);
                }
            }))
            .child(
                // Only the thread shrinks when the box is full; the quote, box and buttons keep
                // their height (the quote was cut in half).
                div()
                    .id("plan-pop-quote")
                    .test_support()
                    .aria_label(SharedString::from(quote.trim().to_owned()))
                    .flex_none()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .line_clamp(2)
                    .child(tf!("「{}」", "“{}”", quote.trim())),
            )
            .child(self.thread_box(card.as_ref(), cx));
        Some(
            deferred(
                match place {
                    // Real user report: near the window's bottom the box was pushed up over
                    // the commented line. Attached to the row, it flips above it instead.
                    Ok(row) => anchored()
                        .attach(row, Anchor::BottomLeft)
                        .offset(point(px(0.), px(6.))),
                    Err(at) => anchored().position(at),
                }
                .snap_to_window_with_margin(px(8.))
                .child(body),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// The thread's comments, oldest first: the person's, then Captain's and the agents' replies.
    fn comments(c: &Card, scroll: &ScrollHandle, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        v_flex()
            .id("plan-pop-thread")
            .test_support()
            .flex_shrink(1.)
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .gap_2()
            .when(c.resolved, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("已解决", "Resolved")),
                )
            })
            .children(c.comments.iter().enumerate().map(|(i, (who, text))| {
                v_flex()
                    .id(SharedString::from(format!("plan-pop-comment-{i}")))
                    .test_support()
                    .aria_label(SharedString::from(tf!("{who}：{text}", "{who}: {text}")))
                    .when(i > 0, |d| {
                        d.pl_3().border_l_2().border_color(Tone::Border.hsla(cx))
                    })
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(who.clone()),
                    )
                    .child(div().text_sm().child(text.clone()))
            }))
    }

    fn pop_buttons(&self, card: Option<&Card>, cx: &mut Context<Self>) -> impl IntoElement {
        let send = if card.is_some() {
            t!("回复", "Reply")
        } else {
            t!("评论", "Comment")
        };
        let thread = card.and_then(|c| self.data.threads.iter().find(|t| t.id == c.id).cloned());
        h_flex()
            .gap_2()
            .child(
                parts::primary("plan-pop-send", send)
                    .on_click(cx.listener(|p, _, window, cx| p.submit(window, cx))),
            )
            .children(thread.map(|t| {
                let label = if t.resolved() {
                    t!("重新打开", "Reopen")
                } else {
                    t!("解决", "Resolve")
                };
                parts::secondary("plan-pop-resolve", label, cx).on_click(cx.listener(
                    move |p, _, window, cx| {
                        if !p.pop_gives_way(window, cx) {
                            return;
                        }
                        p.run(toggle_resolved(&t), cx);
                        p.close_pop(window, cx);
                    },
                ))
            }))
            .child(
                parts::secondary("plan-pop-close", t!("取消", "Cancel"), cx)
                    .on_click(cx.listener(|p, _, window, cx| p.close_pop(window, cx))),
            )
    }
}
