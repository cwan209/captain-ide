//! The threads of the plan's comments: a click on highlighted words, or on a card, opens the thread in
//! its card in the list, with the agent's replies under the person's comment and a box to reply in
//! (Luke 12/21: "the agent's answers go under mine, like a thread").

use std::ops::Range;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, KeyDownEvent, MouseUpEvent, ScrollHandle, SharedString,
    TestSupportExt as _, Window, div, px,
};

use super::actions::{reply, toggle_resolved};
use super::anchor::highlights;
use super::model::Card;
use super::page::PlanPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::one_line_tall;
use crate::{t, tf};

/// A press that moved less than this is a click, not a drag that selects.
const CLICK_SLOP: f32 = 4.;

impl PlanPage {
    /// Opens a thread in the list and goes to its words.
    pub(super) fn open_thread(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_thread(id, true, window, cx);
    }

    /// `go`: to its task, for one on a whole task.
    fn show_thread(&mut self, id: &str, go: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.last_thread = Some(id.to_owned());
        if self.thread.as_deref() != Some(id) && !self.reply_gives_way(window, cx) {
            return;
        }
        let words = self.words_of(id);
        let in_table = self
            .data
            .threads
            .iter()
            .any(|t| t.id == id && t.state != "orphaned" && t.task_id != self.data.root_id);
        self.thread = Some(id.to_owned());
        self.thread_seen = 0;
        if go {
            self.show_spot(id, cx);
        }
        self.notice = None;
        self.lend_list(cx);
        self.follow_thread(cx);
        // After the click that opened it is done: the document takes focus on that same click,
        // and typing or Esc went nowhere (Mac mini check of #728).
        cx.defer_in(window, |p, window, cx| {
            p.reply.update(cx, |s, cx| s.focus(window, cx));
        });
        // L23 (12/22): the box opened, and the person had to look for what it was about.
        if self.shut && words.as_ref().is_some_and(|r| self.doc.in_brief(r.start)) {
            self.shut = false;
            self.lay_out(cx);
        }
        let card = self.talk.iter().find(|c| c.id == id);
        if let Some(about) = card.and_then(|c| self.task_of(c)) {
            self.bring_up(Some(&about), cx);
        }
        match words {
            Some(r) => self.doc.reveal(&r, cx),
            None if in_table && go => self.doc.reveal_tasks(),
            None => {}
        }
        self.reveal_card();
        self.highlights_stale = true;
        cx.notify();
    }

    /// The newest open comment on a task. The count in the task's row opened an empty box for another
    /// comment, and the ones it counts were far below the table (12/23).
    pub(super) fn open_talk(&mut self, task: &str, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.data.threads.iter().rev();
        let id = open
            .filter(|t| t.task_id == task && !t.resolved())
            .map(|t| t.id.clone())
            .next();
        match id {
            // Opened from its row: the table must not move away under the pointer.
            Some(id) => self.show_thread(&id, false, window, cx),
            None => self.open_task(task, window, cx),
        }
    }

    /// The open thread's box holds words that were not sent. Only 取消 and Esc drop them
    /// (exploratory test 12/22: a click beside the box did).
    pub(super) fn reply_written(&self, cx: &App) -> bool {
        self.thread.is_some() && !self.reply.read(cx).value().trim().is_empty()
    }

    /// Whether the open thread may make way for another. If not, the page says why.
    pub(super) fn reply_gives_way(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.reply_written(cx) {
            return true;
        }
        self.say((super::compose::unsent().to_owned(), true), cx);
        cx.defer_in(window, |p, window, cx| {
            p.reply.update(cx, |s, cx| s.focus(window, cx));
        });
        false
    }

    pub(super) fn close_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread.take().is_some() {
            self.highlights_stale = true;
            // What went wrong was about this box; the next one showed it as its own.
            self.notice.take_if(|(_, bad)| *bad);
            self.reply.update(cx, |s, cx| s.set_value("", window, cx));
            self.list_back(cx);
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// The reply goes in. The thread stays open: the answer lands under it.
    pub(super) fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let input = self.reply.clone();
        let text = input.read(cx).value().to_string();
        let mut all = self.data.threads.iter();
        let thread = all.find(|t| Some(&t.id) == self.thread.as_ref());
        if let Some(a) = thread.and_then(|t| reply(t, &text)) {
            self.send_text(a, &input, text, window, cx, |p, window, cx| {
                p.reply.update(cx, |s, cx| s.set_value("", window, cx));
            });
        } else {
            self.notice = Some((t!("回复是空的", "The reply is empty").to_owned(), true));
            cx.notify();
        }
    }

    /// Keeps the newest comment in view: the answer to a reply lands under it (Mac mini check:
    /// replies and answers fell below the box's fold).
    pub(super) fn follow_thread(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.thread.clone() else {
            return;
        };
        self.read_answer(&id, cx);
        let n = self
            .data
            .threads
            .iter()
            .find(|t| t.id == id)
            .map_or(0, |t| t.comments.len());
        if n != self.thread_seen {
            self.thread_seen = n;
            self.thread_scroll.scroll_to_bottom();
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
            self.open_thread(&id, window, cx);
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
            self.open_thread(&id, window, cx);
        }
    }

    /// The thread's comments, the box to write in and its buttons, in the thread's card (`side.rs`).
    /// A press elsewhere leaves it open: shut under the pointer, the cards move up and the click lands
    /// on another one.
    pub(super) fn thread_box(&self, card: &Card, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id("plan-thread")
            .test_support()
            .on_key_down(cx.listener(|p, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if p.reply_written(cx) {
                        window.focus(&p.focus, cx);
                    } else {
                        p.close_thread(window, cx);
                    }
                }
            }))
            .gap_2()
            .min_h_0()
            .max_h(px(380.))
            .child(Self::comments(card, &self.thread_scroll, cx))
            .child(
                div().flex_none().child(
                    div()
                        .id("plan-reply-input")
                        .test_support()
                        .child(one_line_tall(&self.reply)),
                ),
            )
            .child(div().flex_none().child(self.thread_buttons(card, cx)))
            .into_any_element()
    }

    /// The thread's comments, oldest first: the person's, then Captain's and the agents' replies.
    fn comments(c: &Card, scroll: &ScrollHandle, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        v_flex()
            .id("plan-thread-list")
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
                    .id(SharedString::from(format!("plan-thread-comment-{i}")))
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
                    .child(div().text_sm().child(crate::ui::marks::styled(text, cx)))
            }))
    }

    fn thread_buttons(&self, card: &Card, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let thread = self.data.threads.iter().find(|t| t.id == card.id).cloned();
        h_flex()
            .gap_2()
            .child(
                parts::primary("plan-reply-send", t!("回复", "Reply"))
                    .on_click(cx.listener(|p, _, window, cx| p.send_reply(window, cx))),
            )
            .children(thread.map(|t| {
                let label = if t.resolved() {
                    t!("重新打开", "Reopen")
                } else {
                    t!("解决", "Resolve")
                };
                parts::secondary("plan-reply-resolve", label, cx).on_click(cx.listener(
                    move |p, _, window, cx| {
                        if !p.reply_gives_way(window, cx) {
                            return;
                        }
                        p.run(toggle_resolved(&t), cx);
                        p.close_thread(window, cx);
                    },
                ))
            }))
            .child(
                parts::secondary("plan-reply-cancel", t!("取消", "Cancel"), cx)
                    .on_click(cx.listener(|p, _, window, cx| p.close_thread(window, cx))),
            )
    }
}
