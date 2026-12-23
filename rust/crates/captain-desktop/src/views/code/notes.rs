//! The comments in the diff (Luke 12/22: "can I comment in the diff?"): a box under the line, the
//! agent's answers under the comment, and a bar for those written but not sent. The diff draws
//! each one where [`Notes::marks`] puts it, through [`Notes::card`].

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use captain_client::CallOptions;
use gpui_kit::component::diff::{DiffLineRange, DiffSide};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Window};
use serde_json::{Value, json};

use super::editor_line::new_line_for_old;
use super::half;
use super::place::{Near, near, quote};
use super::review::{Draft, Drafts, Side, Spot, Thread, send_call, threads};
use crate::app::nav;
use crate::t;
use crate::ui::typing::sends;
use crate::views::{Call, failed};

/// What the one text box is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Writing {
    New(Spot, String, Near),
    Draft(u64),
    Reply(String),
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Notes {
    pub(super) task: String,
    pub(super) threads: Vec<Thread>,
    pub(super) writing: Option<Writing>,
    pub(super) input: Option<(Entity<TextareaState>, Subscription)>,
    /// Resolved threads the person unfolded.
    pub(super) unfolded: HashSet<String>,
    /// Drafts on their way, by id.
    pub(super) sending: Vec<u64>,
    /// A reply or a resolve is on its way.
    pub(super) busy: bool,
    /// The last thing that happened: (text, is an error).
    pub(super) notice: Option<(SharedString, bool)>,
    /// The task was open when last looked at.
    open: bool,
    /// The box is to be in sight in the next frame that has it.
    pub(super) reveal: Rc<Cell<bool>>,
    /// The cards under the file's header in sight in the last frame.
    pub(super) header_cards: Rc<RefCell<HashSet<String>>>,
    /// Bumped by every change, so the diff finds the comments' lines only then.
    version: u64,
}

const fn side(s: DiffSide) -> Side {
    match s {
        DiffSide::Original => Side::Old,
        DiffSide::Modified => Side::New,
    }
}

pub(super) const fn diff_side(s: Side) -> DiffSide {
    match s {
        Side::Old => DiffSide::Original,
        Side::New => DiffSide::Modified,
    }
}

/// The lines a selection covers. One across both sides (unified view) counts on the side it ends
/// on, from the line that replaced its first one.
#[must_use]
pub fn spot(range: &DiffLineRange, patch: &str) -> Spot {
    let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
    let end = n(range.end());
    let first = if range.side() == range.end_side() {
        n(range.start())
    } else if range.end_side() == DiffSide::Modified {
        new_line_for_old(patch, n(range.start())).unwrap_or(end)
    } else {
        end
    };
    Spot {
        path: range.path().to_string(),
        side: side(range.end_side()),
        line: first.min(end),
        end_line: end,
    }
}

impl Notes {
    pub fn new(task: &str, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            task: task.to_owned(),
            threads: Vec::new(),
            writing: None,
            input: None,
            unfolded: HashSet::new(),
            sending: Vec::new(),
            busy: false,
            notice: None,
            open: false,
            reveal: Rc::default(),
            header_cards: Rc::default(),
            version: 0,
        };
        // Leaving the page is no reason to lose a comment half written.
        cx.on_release(|this, cx| {
            this.keep(cx);
        })
        .detach();
        this.fetch(cx);
        this
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Scrolls to the open box, if there is one.
    pub(super) fn reveal(&self) {
        self.reveal.set(self.writing.is_some());
    }

    #[must_use]
    pub fn threads(&self) -> &[Thread] {
        &self.threads
    }

    #[must_use]
    pub fn drafts<'a>(&self, cx: &'a App) -> &'a [Draft] {
        cx.try_global::<Drafts>().map_or(&[], |d| d.of(&self.task))
    }

    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.version += 1;
        cx.notify();
    }

    pub fn set_task(&mut self, task: &str, cx: &mut Context<Self>) {
        if self.task != task {
            self.put_away(cx);
            task.clone_into(&mut self.task);
            self.threads.clear();
            self.notice = None;
            self.open = false;
            self.fetch(cx);
            self.changed(cx);
        }
    }

    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        // "Sent, it is verified again when it's done" is old news once it is done.
        let open = !self.finished(cx);
        if std::mem::replace(&mut self.open, open) && !open {
            self.notice.take_if(|(_, error)| !*error);
            cx.notify();
        }
        let task = self.task.clone();
        let call = Call::new("comment.list", json!({"taskId": task}));
        Self::send(&call, cx, move |this, reply, cx| {
            // A failed read keeps what is shown; the next task event asks again.
            if let Ok(v) = reply
                && this.task == task
            {
                let now = threads(&v);
                if now != this.threads {
                    this.threads = now;
                    this.changed(cx);
                }
            }
        });
    }

    fn send(
        call: &Call,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value, captain_protocol::CaptainError>, &mut Context<Self>)
        + 'static,
    ) {
        let task =
            nav::store(cx)
                .read(cx)
                .call(call.method, &call.params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| done(this, reply, cx));
        })
        .detach();
    }

    // ---- the box ----

    /// The diff's + beside a line, or at the end of the selected ones.
    pub fn comment_on(
        &mut self,
        range: &DiffLineRange,
        patch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = spot(range, patch);
        let q = quote(patch, &at);
        let around = near(patch, &at, &q);
        self.open(Writing::New(at, q, around), "", window, cx);
    }

    pub(super) fn open(
        &mut self,
        w: Writing,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.put_away(cx);
        let hint = match &w {
            Writing::Reply(_) if self.finished(cx) => t!(
                "只是提问，任务不会重开。回车发送，⇧回车换行",
                "This only asks; the task stays finished. Enter sends, ⇧Enter starts a new line"
            ),
            Writing::Reply(_) => t!(
                "回复：回车发送，⇧回车换行",
                "Reply: Enter sends, ⇧Enter starts a new line"
            ),
            _ => t!(
                "写评论：回车发送，⇧回车换行，Esc 收起",
                "Comment: Enter sends, ⇧Enter starts a new line, Esc puts it away"
            ),
        };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .submit_on_enter(true)
                .placeholder(hint)
                .default_value(text.to_owned())
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| {
                // The box grows with its words.
                if matches!(ev, InputEvent::Change) {
                    this.reveal.set(true);
                    this.keep_words(cx);
                }
                if !matches!(ev, InputEvent::PressEnter { shift: true, .. })
                    && sends(ev, input, window, cx)
                {
                    this.submit(cx);
                }
            },
        );
        // After the click that opened it is done: the diff takes focus on that same click.
        let focus = input.clone();
        cx.defer_in(window, move |_, window, cx| {
            focus.update(cx, |s, cx| s.focus(window, cx));
        });
        self.input = Some((input, sub));
        self.writing = Some(w);
        self.reveal.set(true);
        self.notice = None;
        self.changed(cx);
    }

    fn text(&self, cx: &App) -> String {
        self.input
            .as_ref()
            .map(|(i, _)| i.read(cx).value().trim().to_owned())
            .unwrap_or_default()
    }

    /// Closes the box and keeps its words: a comment as one not sent, a reply for when its box
    /// opens again. The id of the comment kept.
    pub fn put_away(&mut self, cx: &mut Context<Self>) -> Option<u64> {
        let open = self.writing.is_some();
        let kept = self.keep(cx);
        if open {
            self.changed(cx);
        }
        kept
    }

    /// The comment in the open box, if it says anything.
    fn written(&self, cx: &App) -> Option<Draft> {
        let body = Some(self.text(cx)).filter(|t| !t.is_empty())?;
        match self.writing.as_ref()? {
            Writing::Reply(_) => None,
            Writing::New(at, quote, near) => Some(Draft {
                id: 0,
                at: at.clone(),
                quote: quote.clone(),
                near: near.clone(),
                body,
            }),
            Writing::Draft(id) => {
                let old = self.drafts(cx).iter().find(|d| d.id == *id)?.clone();
                Some(Draft { body, ..old })
            }
        }
    }

    fn keep_words(&self, cx: &mut App) {
        match &self.writing {
            Some(Writing::Reply(id)) => half::keep_reply(id, self.text(cx), cx),
            _ => half::keep(&self.task, self.written(cx), cx),
        }
    }

    fn keep(&mut self, cx: &mut App) -> Option<u64> {
        // Emptied while editing: the comment stays as it was; 删掉 deletes.
        let draft = self.written(cx);
        self.keep_words(cx);
        self.input = None;
        self.writing = None;
        let d = draft?;
        half::keep(&self.task, None, cx);
        let known = d.id;
        let task = self.task.clone();
        cx.default_global::<Drafts>().put(&task, d);
        if known != 0 {
            return Some(known);
        }
        self.drafts(cx).last().map(|d| d.id)
    }

    /// 取消: closes the box and drops what was typed in it.
    pub(super) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.input = None;
        // Without the box there are no words to keep.
        self.keep_words(cx);
        self.writing = None;
        self.changed(cx);
    }

    pub(super) fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        if text.is_empty() || self.busy {
            return;
        }
        if let Some(Writing::Reply(id)) = self.writing.clone() {
            let call = Call::new("comment.reply", json!({"threadId": id, "body": text}));
            // Meanwhile the person may have opened another box, or typed on in this one.
            self.act(&call, t!("回复", "Reply"), cx, move |this, cx| {
                if this.writing == Some(Writing::Reply(id)) && this.text(cx) == text {
                    this.cancel(cx);
                }
            });
        } else if let Some(id) = self.put_away(cx) {
            // Kept first, then sent: a send that fails leaves it among the unsent ones.
            self.send_drafts(&[id], cx);
        }
    }

    pub fn send_all(&mut self, cx: &mut Context<Self>) {
        self.put_away(cx);
        let ids: Vec<u64> = self.drafts(cx).iter().map(|d| d.id).collect();
        self.send_drafts(&ids, cx);
    }

    fn send_drafts(&mut self, ids: &[u64], cx: &mut Context<Self>) {
        let out: Vec<Draft> = self
            .drafts(cx)
            .iter()
            .filter(|d| ids.contains(&d.id) && !self.sending.contains(&d.id))
            .cloned()
            .collect();
        if out.is_empty() {
            return;
        }
        let ids: Vec<u64> = out.iter().map(|d| d.id).collect();
        self.sending.extend(&ids);
        self.notice = None;
        self.changed(cx);
        let task = self.task.clone();
        Self::send(&send_call(&task, &out), cx, move |this, reply, cx| {
            this.sending.retain(|id| !ids.contains(id));
            let said = match &reply {
                Ok(v) => {
                    cx.default_global::<Drafts>().remove(&task, &ids);
                    (sent(v).into(), false)
                }
                Err(e) => (failed(t!("发送", "Send"), e).into(), true),
            };
            if this.task == task {
                this.notice = Some(said);
                this.fetch(cx);
            }
            this.changed(cx);
        });
    }

    /// A call on a sent thread; `done` runs when it worked.
    pub(super) fn act(
        &mut self,
        call: &Call,
        label: &'static str,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if std::mem::replace(&mut self.busy, true) {
            return;
        }
        self.notice = None;
        self.changed(cx);
        Self::send(call, cx, move |this, reply, cx| {
            this.busy = false;
            match reply {
                Ok(_) => done(this, cx),
                Err(e) => this.notice = Some((failed(label, &e).into(), true)),
            }
            this.fetch(cx);
            this.changed(cx);
        });
    }

    fn finished(&self, cx: &App) -> bool {
        nav::store(cx)
            .read(cx)
            .data()
            .node(&self.task)
            .is_some_and(|n| matches!(n.intent.as_str(), "done" | "cancelled"))
    }

    /// Names what sending does: comments on a finished task open it again.
    pub(super) fn send_label(&self, all: bool, cx: &App) -> &'static str {
        match (self.finished(cx), all) {
            (true, _) => t!("重新打开并发送", "Reopen and send"),
            (false, true) => t!("全部发送", "Send all"),
            (false, false) => t!("发送", "Send"),
        }
    }
}

/// The words after a review went out.
fn sent(reply: &Value) -> &'static str {
    if reply["reopened"].as_bool() == Some(true) {
        return t!(
            "已发送。任务重新打开了，改完会重新验收",
            "Sent. The task is open again and is verified again when it's done"
        );
    }
    match reply["to"].as_str() {
        Some("next_run") => t!(
            "已记下，下一个 agent 开工时会看到",
            "Saved; the task's next agent sees them when it starts"
        ),
        Some("captain") => t!(
            "联系不上做这个任务的 agent，已转给 Captain",
            "The task's agent could not be reached; Captain has them"
        ),
        _ => t!(
            "已发给做这个任务的 agent，它会在评论下面回复",
            "Sent to the task's agent; it answers under the comment"
        ),
    }
}
