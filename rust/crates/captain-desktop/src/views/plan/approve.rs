//! The keys that approve the plan, and when they must not: typing "not yet, use pytest" and ⌘↵
//! approved the plan and started it, with the words left in the box (exploratory test 12/22).

use captain_client::CallOptions;
use gpui_kit::{App, ClickEvent, Context, Global, KeyDownEvent, Window};

use super::actions::{Action, refusal};
use super::comments::Draft;
use super::model::bar;
use super::page::PlanPage;
use crate::app::strip;
use crate::t;
use crate::ui::typing::in_box;

/// A change of the plan this fresh was not seen by someone who presses the button now.
const UNSEEN: std::time::Duration = std::time::Duration::from_secs(2);

/// The plan whose approval the daemon has not answered yet. It belongs to the app: on a page made
/// anew meanwhile the button would offer the same approval again.
#[derive(Default)]
struct Approving(Option<String>);

impl Global for Approving {}

/// The last refusal in the strip and its plan: approving that plan again takes it away.
#[derive(Default)]
struct Refused(Option<(String, usize)>);

impl Global for Refused {}

fn forget_refusal(root: &str, cx: &mut App) {
    let last = cx.default_global::<Refused>();
    if let Some((_, turn)) = last.0.take_if(|(of, _)| of == root) {
        strip::over(turn, cx);
    }
}

/// The approval of `root` was answered. Another plan's stays.
fn settled(root: &str, cx: &mut App) {
    if cx.default_global::<Approving>().0.as_deref() == Some(root) {
        cx.set_global(Approving(None));
    }
    cx.refresh_windows();
}

impl PlanPage {
    /// This plan was approved a moment ago and the daemon has not answered yet.
    pub(super) fn approving(&self, cx: &App) -> bool {
        cx.try_global::<Approving>()
            .is_some_and(|a| a.0.as_ref() == Some(&self.data.root_id))
    }

    /// Approves at once (Luke 12/23: no time to take it back). Refused, the bar offers it again.
    fn approve(&mut self, a: Action, cx: &mut Context<Self>) {
        if self.approving(cx) {
            return;
        }
        let now = cx.background_executor().now();
        if self
            .news_at
            .is_some_and(|at| now.duration_since(at) < UNSEEN)
        {
            let why = t!(
                "没有批准：计划刚刚变了，看一眼上面写的改动，再批准",
                "Not approved: the plan has just changed; look at the change named above, then approve"
            );
            self.say((why.to_owned(), true), cx);
            return;
        }
        let root = self.data.root_id.clone();
        forget_refusal(&root, cx);
        cx.set_global(Approving(Some(root.clone())));
        let opts = CallOptions::default();
        let reply = self
            .store
            .read(cx)
            .call(a.call.method, &a.call.params, &opts, cx);
        cx.spawn(async move |page, cx| {
            let r = reply.await;
            cx.update(|cx| {
                settled(&root, cx);
                // Not on the page: the person may be elsewhere by now.
                if let Err(e) = &r {
                    let turn = strip::failed_until(refusal(&a, e), cx);
                    cx.set_global(Refused(Some((root, turn))));
                }
                let _ = page.update(cx, PlanPage::reread);
            });
        })
        .detach();
        cx.refresh_windows();
    }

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
        if ev.is_held
            || in_box(window)
            || self.checking(cx)
            || self.reworking(cx)
            || self.approving(cx)
        {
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

    /// The approve button. A mouse click is deliberate, so a comment without a reply does not stop
    /// it; words written and not sent do. Enter or Space on it is a key like ⌘↵.
    pub(super) fn approve_pressed(&mut self, a: Action, ev: &ClickEvent, cx: &mut Context<Self>) {
        // The second half of a double click: it was refused, in red, after the first had approved.
        if ev.click_count() > 1 {
            return;
        }
        if ev.is_keyboard() {
            self.approve_by_key(a, cx);
        } else if let Some(why) = self.unsent(cx) {
            self.say((why.to_owned(), true), cx);
        } else {
            self.approve(a, cx);
        }
    }

    fn approve_by_key(&mut self, a: Action, cx: &mut Context<Self>) {
        match self.unsent(cx).or_else(|| self.unanswered()) {
            Some(why) => self.say((why.to_owned(), true), cx),
            None => self.approve(a, cx),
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
