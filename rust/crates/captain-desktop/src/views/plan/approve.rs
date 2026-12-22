//! The keys that approve the plan, and when they must not: typing "not yet, use pytest" and ⌘↵
//! approved the plan and started it, with the words left in the box (exploratory test 12/22).

use gpui_kit::{ClickEvent, Context, KeyDownEvent, Window};

use super::actions::Action;
use super::comments::Draft;
use super::model::bar;
use super::page::PlanPage;
use crate::t;
use crate::ui::typing::in_box;

impl PlanPage {
    /// ⌘↵ (Ctrl+↵ off macOS) approves while the review bar shows, as its button says. In a text
    /// box it sends that box instead (the boxes' own Enter), and a held key repeats nothing: the
    /// repeat of the ⌘↵ that sent a box would land here.
    pub(super) fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &ev.keystroke.modifiers;
        if ev.keystroke.key != "enter" || !(m.platform || m.control) {
            return;
        }
        let Some(b) = bar(&self.data) else {
            return;
        };
        cx.stop_propagation();
        if ev.is_held || in_box(window) || self.checking(cx) || self.reworking(cx) {
            return;
        }
        if self.swapped() > 0 {
            self.hand_over_by_key(cx);
        } else {
            self.approve_by_key(b.approve, cx);
        }
    }

    /// ⌘↵ presses the main button, and with decisions to change that is 交给负责人改.
    fn hand_over_by_key(&mut self, cx: &mut Context<Self>) {
        match self.unsent(cx) {
            Some(why) => self.say((why.to_owned(), true), cx),
            None => self.hand_over(cx),
        }
    }

    /// The approve button. A mouse click is deliberate; Enter or Space on it is a key like ⌘↵.
    pub(super) fn approve_pressed(&mut self, a: Action, ev: &ClickEvent, cx: &mut Context<Self>) {
        // The second half of a double click: it was refused, in red, after the first had approved.
        if ev.click_count() > 1 {
            return;
        }
        if ev.is_keyboard() {
            self.approve_by_key(a, cx);
        } else {
            self.run(a, cx);
        }
    }

    fn approve_by_key(&mut self, a: Action, cx: &mut Context<Self>) {
        match self.unsent(cx).or_else(|| self.unanswered()) {
            Some(why) => self.say((why.to_owned(), true), cx),
            None => self.run(a, cx),
        }
    }

    /// Why no key approves now: a comment of the person's that nobody took up. The ⌘↵ that sent it,
    /// pressed once more, started the agents on the plan it objects to (exploratory test 12/22).
    /// The page reads a comment back a moment after it was sent, so the one just sent counts too.
    fn unanswered(&self) -> Option<&'static str> {
        let unread = self.data.own_comments() < self.commented;
        (unread || self.data.unanswered() > 0).then_some(t!(
            "没有批准：你的评论还没有回复。等回复，或者用鼠标点「批准并开始」",
            "Not approved: your comment has no reply yet. Wait for it, or click “Approve and start” with the mouse"
        ))
    }

    /// Why no key approves now: text on this page that was not sent, and where it is.
    fn unsent(&self, cx: &Context<Self>) -> Option<&'static str> {
        let written = |s: &str| !s.trim().is_empty();
        if written(&self.pop_input.read(cx).value()) {
            return Some(t!(
                "没有批准：评论框里还有没发出的话，先发出去或删掉",
                "Not approved: the comment box holds unsent text; send or delete it first"
            ));
        }
        if written(&self.draft.read(cx).value()) {
            return Some(match self.drafting {
                Draft::SendBack(_) | Draft::Node(_) => t!(
                    "没有批准：框里还有没发出的话，先发出去或删掉",
                    "Not approved: the box holds unsent text; send or delete it first"
                ),
                // Opening a comment put the box away with its words.
                Draft::Comment | Draft::Reply(_) => t!(
                    "没有批准：有一段话写了没发出，点「要求修改」能看到，先发出去或删掉",
                    "Not approved: you wrote something and did not send it; “Request changes” shows it. Send or delete it first"
                ),
            });
        }
        let waiting = |d: &Draft| match d {
            Draft::Node(id) => self.data.node(id).is_some(),
            Draft::SendBack(id) => self.data.reviews.iter().any(|a| a.id == *id),
            Draft::Comment | Draft::Reply(_) => false,
        };
        if self.put_by.iter().any(|(d, _)| waiting(d)) {
            return Some(t!(
                "没有批准：给另一个任务写的评论还没发出，点那个任务的 💬 能看到，先发出去或删掉",
                "Not approved: a comment written for another task is not sent; that task's 💬 shows it. Send or delete it first"
            ));
        }
        if self.asks.read(cx).unsent(cx) {
            return Some(t!(
                "没有批准：问题的回答还没发出，先发出去或取消",
                "Not approved: an answer to a question is not sent; send or cancel it first"
            ));
        }
        self.table.read(cx).unsent(cx).then_some(t!(
            "没有批准：任务表里有没存的字，先按回车存下或删掉",
            "Not approved: the task table holds unsaved text; press Enter to keep it or delete it first"
        ))
    }
}
