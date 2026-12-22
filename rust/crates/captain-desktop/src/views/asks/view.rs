//! The Needs-you cards: which are shown, which one the keys act on, what its buttons, keys and the
//! input under it do, and how the last call went ([`super::draw`] draws them). Home shows every
//! card; a task page the ones of its task and those under it (`under`).

use std::collections::HashSet;

use captain_client::CallOptions;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, FocusHandle, Focusable, KeyDownEvent, Subscription,
    TestSupportExt as _, Window, div, relative,
};

use super::card::{self, Act, Card, Kind, Send, TextKind};
use super::in_view::InView;
use super::keys::{self, Press};
use super::texts::Texts;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::ui::kept;
use crate::ui::tone::Tone;
use crate::ui::typing::sends;
use crate::views::captain::links;
use crate::views::failed;
use crate::{t, tf};

/// How long "…：已发出" stays (the card it answered is gone by then).
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(6);

/// The input open under one card.
pub(super) struct Typing {
    pub ask_id: String,
    kind: TextKind,
    pub state: Entity<TextareaState>,
    /// Sent and not answered yet: the box stays until it went through.
    sending: bool,
    _subs: [Subscription; 2],
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Cards {
    store: Entity<Store>,
    /// Show only the asks of this task and the tasks under it, on that task's page.
    pub(super) under: Option<String>,
    /// The daemon answered when the store last changed.
    connected: bool,
    /// Only the questions about the whole tree `under` is in, beside its plan.
    questions: bool,
    pub(super) typing: Option<Typing>,
    /// How the last call went: the text, and whether it failed.
    pub(super) notice: Option<(String, bool)>,
    pub(super) focus: FocusHandle,
    /// The card the keys act on; the first one when `None` or gone.
    pub(super) current: Option<String>,
    /// A key that needs two presses, pressed once on this card.
    armed: Option<(String, char)>,
    /// Counts the first presses, so an old one's timer leaves a newer one alone.
    armings: usize,
    /// Cards whose folded text is shown.
    pub(super) unfolded: HashSet<String>,
    pub(super) texts: Texts,
    pub(super) in_view: InView,
    _subs: Vec<Subscription>,
}

/// The name a card's written words are kept under.
pub(super) fn kept_as(ask_id: &str, kind: TextKind) -> String {
    format!("ask {ask_id} {kind:?}")
}

impl Cards {
    pub fn new(under: Option<String>, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let subs = vec![cx.observe(&store, |this, store, cx| {
            // "Not connected" says nothing once the daemon is back (Mac mini 12/22: it still hung
            // under the next card two minutes later).
            let connected = store.read(cx).data().connected;
            if connected && !std::mem::replace(&mut this.connected, connected) {
                this.notice = None;
            }
            this.connected = connected;
            cx.notify();
        })];
        let connected = store.read(cx).data().connected;
        Self {
            store,
            under,
            connected,
            questions: false,
            typing: None,
            notice: None,
            focus: cx.focus_handle(),
            current: None,
            armed: None,
            armings: 0,
            unfolded: HashSet::new(),
            texts: Texts::default(),
            in_view: InView::default(),
            _subs: subs,
        }
    }

    /// The questions a plan's writer still has for the person, on the plan page of `task`.
    pub fn of_plan(task: String, cx: &mut Context<Self>) -> Self {
        Self {
            questions: true,
            ..Self::new(Some(task), cx)
        }
    }

    /// The cards shown, in the daemon's order.
    pub fn cards(&self, cx: &App) -> Vec<Card> {
        let d = self.store.read(cx).data();
        if self.questions {
            let root = self.under.as_deref().map(|t| d.root_of(t));
            return card::cards(d)
                .into_iter()
                .filter(|c| c.kind == Kind::Question)
                .filter(|c| c.task_id.as_deref().map(|t| d.root_of(t)) == root)
                .collect();
        }
        card::cards(d)
            .into_iter()
            .filter(|c| match (&self.under, &c.task_id) {
                (None, _) => true,
                // A plan waiting has its own bar on the task page.
                (Some(top), Some(t)) => c.kind != Kind::PlanReview && d.is_under(t, top),
                (Some(_), None) => false,
            })
            .collect()
    }

    /// The cards over a task's terminal, or nothing when it waits for nothing (Mac mini 12/22: a
    /// task waiting for permission showed only Claude's own dialog, with no button of ours).
    pub fn section(this: &Entity<Self>, cx: &App) -> Option<AnyElement> {
        let me = this.read(cx);
        let shows = me.notice.is_some() || !me.cards(cx).is_empty();
        shows.then(|| {
            div()
                .id("task-asks")
                .test_support()
                .flex_none()
                // The terminal under it stays readable when a card is long.
                .max_h(relative(if me.unfolded.is_empty() { 0.45 } else { 0.6 }))
                .overflow_y_scroll()
                .track_scroll(me.scroll())
                .p_2()
                .child(this.clone())
                .into_any_element()
        })
    }

    /// Runs what a button does.
    pub fn act(&mut self, c: &Card, act: &Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::Call(send) => self.send(send.clone(), None, None, cx),
            Act::Text(kind) => self.open_input(&c.ask_id, *kind, window, cx),
            Act::TakeOver { run, task } => {
                let send = Send {
                    after: None,
                    label: t!("接管终端", "Take over terminal").into(),
                    call: crate::views::Call::new(
                        "run.takeover",
                        serde_json::json!({"id": run, "on": true}),
                    ),
                };
                // The dialog waits in the agent's terminal, on its task page.
                self.send(send, Some(Route::task(task.clone())), None, cx);
            }
            Act::OpenPlan(task) => nav::go(
                Route::Task {
                    id: task.clone(),
                    tab: TaskTab::Plan,
                },
                cx,
            ),
            Act::OpenTask(task) => nav::go(Route::task(task.clone()), cx),
            Act::OpenConnectors => nav::go(Route::Connectors, cx),
            Act::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                self.notice = Some((t!("已复制", "Copied").to_owned(), false));
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(NOTICE_FOR).await;
                    let _ = this.update(cx, Self::clear_notice);
                })
                .detach();
            }
        }
    }

    pub(super) fn key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The box says Esc cancels; nothing listened (12/22).
        if ev.keystroke.key == "escape" && self.typing_shown(cx).is_some() {
            cx.stop_propagation();
            return self.cancel(cx);
        }
        let m = &ev.keystroke.modifiers;
        if m.control || m.alt || m.platform || m.function || self.typing_shown(cx).is_some() {
            return;
        }
        // Holding a letter down is one press: its repeat must not confirm the first.
        if ev.is_held {
            return;
        }
        let cards = self.cards(cx);
        match keys::press(
            &cards,
            self.current.as_deref(),
            self.armed.as_ref(),
            &ev.keystroke.key,
        ) {
            Press::Ignore => {
                if self.armed.take().is_some() {
                    cx.notify();
                }
                return;
            }
            Press::Next(id) => {
                if let Some(at) = cards.iter().position(|c| c.ask_id == id) {
                    self.bring(at, cx);
                }
                self.current = Some(id);
                self.armed = None;
            }
            // A card scrolled away, or the first one after the selected one was answered: this
            // press only shows it.
            Press::Arm { ask_id, .. } if self.bring_id(&cards, &ask_id, cx) => self.armed = None,
            Press::Run { card, .. } if self.bring(card, cx) => self.armed = None,
            Press::Arm { ask_id, key } => self.arm(ask_id, key, cx),
            Press::Run { card, button } => {
                self.armed = None;
                if let Some(c) = cards.get(card)
                    && let Some(b) = c.buttons.get(button)
                {
                    self.act(c, &b.act.clone(), window, cx);
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The first of two presses. It lapses when the hint to press again goes: a key pressed much
    /// later is a new first press, not the answer (Mac mini 12/22).
    fn arm(&mut self, ask_id: String, key: char, cx: &mut Context<Self>) {
        self.armed = Some((ask_id, key));
        self.armings += 1;
        let this_one = self.armings;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.armings == this_one && this.armed.take().is_some() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// "Press Y again" when that is what card `id` waits for.
    pub(super) fn again(&self, id: &str) -> Option<String> {
        let (_, key) = self.armed.as_ref().filter(|(a, _)| a == id)?;
        Some(tf!(
            "再按一次 {} 确认",
            "Press {} again to confirm",
            key.to_ascii_uppercase()
        ))
    }

    /// `typed`: the card whose box holds the words sent; the box closes once they went through.
    fn send(
        &mut self,
        send: Send,
        then: Option<Route>,
        typed: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let opts = CallOptions {
            confirmed: send.call.confirmed,
            ..CallOptions::default()
        };
        let task = self
            .store
            .read(cx)
            .call(send.call.method, &send.call.params, &opts, cx);
        self.notice = Some((format!("{}…", send.label), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(match &reply {
                    Ok(_) => (tf!("{}：已发出", "{}: sent", send.label), false),
                    Err(e) => (failed(&send.label, e), true),
                });
                if let Some(ask) = typed
                    && let Some(t) = this
                        .typing
                        .as_mut()
                        .filter(|t| t.sending && t.ask_id == ask)
                {
                    // Refused or not connected: the words stay to be sent again (12/22).
                    t.sending = false;
                    if reply.is_ok() {
                        this.close_box(cx);
                    }
                }
                if reply.is_ok()
                    && let Some(to) = then
                {
                    nav::go(to, cx);
                }
                if reply.is_ok()
                    && let Some(after) = send.after.clone()
                {
                    // The ask the call answered: nothing more to say about it.
                    this.store
                        .read(cx)
                        .call(after.method, &after.params, &CallOptions::default(), cx)
                        .detach();
                }
                cx.notify();
            });
            // A sent note goes after a while; a failure stays until the next call.
            if reply.is_ok() {
                cx.background_executor().timer(NOTICE_FOR).await;
                let _ = this.update(cx, Self::clear_notice);
            }
        })
        .detach();
    }

    /// A failure stays.
    fn clear_notice(&mut self, cx: &mut Context<Self>) {
        if self.notice.as_ref().is_some_and(|(_, err)| !err) {
            self.notice = None;
            cx.notify();
        }
    }

    /// A link in a card's text; the notice line says how it went when nothing shows it.
    pub(super) fn open_link(url: &str, cx: &mut Context<Self>) {
        let opened = links::open(url, cx);
        cx.spawn(async move |this, cx| {
            if let Some((text, tone)) = opened.await {
                let _ = this.update(cx, |this, cx| {
                    this.notice = Some((text, tone == Tone::NeedsYou));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_input(
        &mut self,
        ask_id: &str,
        kind: TextKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The same button again: back to the box, with what is in it.
        if let Some(t) = self.typing.as_ref()
            && t.ask_id == ask_id
            && t.kind == kind
        {
            window.focus(&t.state.read(cx).focus_handle(cx), cx);
            return;
        }
        let hint = match kind {
            TextKind::Deny => t!("理由（可以不写）", "Reason (optional)"),
            TextKind::Answer => t!("你的回答", "Your answer"),
        };
        let state = cx.new(|cx| {
            // A pasted list or code keeps its lines (12/22).
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(hint)
        });
        let sub = cx.subscribe_in(
            &state,
            window,
            |this, state, ev: &InputEvent, window, cx| {
                if sends(ev, state, window, cx) {
                    let text = state.read(cx).value().to_string();
                    this.submit(&text, cx);
                }
            },
        );
        let kept = kept::keep(kept_as(ask_id, kind), &state, window, cx);
        window.focus(&state.read(cx).focus_handle(cx), cx);
        self.typing = Some(Typing {
            ask_id: ask_id.to_owned(),
            kind,
            state,
            sending: false,
            _subs: [sub, kept],
        });
        cx.notify();
    }

    /// Sends what was typed under the open card (an empty answer only closes the box).
    pub fn submit(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(t) = self.typing.as_mut().filter(|t| !t.sending) else {
            return;
        };
        match card::submit(self.store.read(cx).data(), &t.ask_id, t.kind, text) {
            Some(send) => {
                t.sending = true;
                let ask = t.ask_id.clone();
                self.send(send, None, Some(ask), cx);
            }
            None => self.close_box(cx),
        }
        cx.notify();
    }

    /// An answer or a reason is written under a card and not sent.
    #[must_use]
    pub fn unsent(&self, cx: &App) -> bool {
        self.typing_shown(cx)
            .is_some_and(|t| !t.state.read(cx).value().trim().is_empty())
    }

    /// The open box, unless its card is gone: answered elsewhere, it takes the box off the screen,
    /// which must not hold back the keys.
    fn typing_shown(&self, cx: &App) -> Option<&Typing> {
        let t = self.typing.as_ref()?;
        self.cards(cx)
            .iter()
            .any(|c| c.ask_id == t.ask_id)
            .then_some(t)
    }

    pub(super) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.close_box(cx);
        cx.notify();
    }

    /// Closes the box with its words sent or dropped.
    fn close_box(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.typing.take() {
            kept::forget(&kept_as(&t.ask_id, t.kind), cx);
        }
    }
}

impl Focusable for Cards {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
