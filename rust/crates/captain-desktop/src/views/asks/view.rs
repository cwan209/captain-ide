//! The Needs-you cards: which are shown, which one is open, and what the person's keys, clicks and
//! words do with it ([`super::draw`] draws them). The tray shows every card; a task page the ones
//! of its task and those under it (`under`). One card is open at a time; the others are a line or
//! two each, so that the open one and its buttons are always whole.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use captain_client::CallOptions;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, FocusHandle, Focusable, KeyDownEvent, Subscription,
    TestSupportExt as _, Window, div, relative,
};
use serde_json::json;

use super::card::{self, Act, Button, Card, Kind, TextKind};
use super::held::{self, answers};
use super::in_view::{FOLDS, InView};
use super::keys::{self, Press};
use super::pr_names;
use super::texts::Texts;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::app::strip;
use crate::store::Store;
use crate::t;
use crate::ui::kept;
use crate::ui::typing::{in_box, sends};
use crate::views::captain::mention::{self, Target};
use crate::views::failed;

/// The box for words under one card.
pub(super) struct Typing {
    pub ask_id: String,
    /// The card's title and its place among the cards, for when it goes before the words.
    pub title: String,
    pub at: usize,
    pub kind: TextKind,
    pub state: Entity<TextareaState>,
    /// The person pressed one of the card's answers instead of sending these words.
    pub chose: bool,
    _subs: [Subscription; 2],
}

impl Typing {
    fn written(&self, cx: &App) -> bool {
        !self.state.read(cx).value().trim().is_empty()
    }
}

/// A number this soon after a letter belongs to the text being typed ("v2", a pinyin candidate).
const TYPING: Duration = Duration::from_secs(2);

#[allow(missing_debug_implementations)] // holds entities
pub struct Cards {
    store: Entity<Store>,
    /// Show only the asks of this task and the tasks under it, on that task's page.
    pub(super) under: Option<String>,
    /// Only the questions about the whole tree `under` is in, beside its plan.
    questions: bool,
    /// One per card at most. A box with words in it stays when another card opens, or when its own
    /// card is answered elsewhere.
    pub(super) boxes: Vec<Typing>,
    pub(super) focus: FocusHandle,
    /// The open card; the first one when `None` or gone.
    current: Option<String>,
    /// The person closed the open card: none is open.
    shut: bool,
    /// The card the person turned to: opened, clicked, or came to by answering the one before. The
    /// numbers answer no other, however it came to be the open one: an answer cannot be taken back,
    /// and what was typed was meant for something else (walk-through 12/23).
    turned: Option<String>,
    /// The press under way is what turned to the card: its click must not close it.
    turning: bool,
    /// When a letter was last typed at the cards: a number soon after is part of the same text.
    typed: Option<Instant>,
    /// Cards whose long text is shown whole.
    pub(super) unfolded: HashSet<String>,
    /// A card just answered here, folding away from its place.
    pub(super) leaving: Option<(usize, Card)>,
    /// Counts the ones that left, so an old timer leaves a newer one alone.
    leavings: usize,
    /// The asks of the cards as last looked at, in their order.
    order: Vec<String>,
    /// The last card that came back which this list has turned to, and the box it is to open.
    backs: usize,
    wants: usize,
    reopen: Option<(Card, TextKind)>,
    pub(super) texts: Texts,
    /// The PRs the app knows, for their names, and the news they were read at.
    prs: Vec<Target>,
    prs_at: Option<u64>,
    pub(super) in_view: InView,
    _subs: Vec<Subscription>,
}

/// The name a card's written words are kept under.
pub(crate) fn kept_as(ask_id: &str, kind: TextKind) -> String {
    format!("ask {ask_id} {kind:?}")
}

/// A question's own answer is written in a box that is always there, not behind a button.
pub(super) fn inline(c: &Card, b: &Button) -> bool {
    c.kind == Kind::Question && b.act == Act::Text(TextKind::Answer)
}

/// What the always-open box says and what its button is called: a button's own words, such as
/// "Tell Captain…", are not drawn, and they are what says who reads the answer (Mac mini 12/23).
pub(super) fn box_words(c: &Card) -> (String, String) {
    let answer = t!("回答", "Answer");
    let own = c.buttons.iter().find(|b| inline(c, b));
    match own.map(|b| b.label.as_str()) {
        Some(l) if l != answer && l != t!("自己写…", "Write your own…") => {
            (l.to_owned(), l.trim_end_matches('…').to_owned())
        }
        _ => (
            t!("自己写回答", "Write your own answer").to_owned(),
            answer.to_owned(),
        ),
    }
}

/// What an empty box says.
fn hint(card: &Card, kind: TextKind) -> String {
    let offered = card.buttons.iter().any(|b| matches!(b.act, Act::Call(_)));
    match kind {
        TextKind::Deny => t!("理由（可以不写）", "Reason (optional)").to_owned(),
        TextKind::Answer if card.kind == Kind::Question && offered => box_words(card).0,
        TextKind::Answer => t!("你的回答", "Your answer").to_owned(),
    }
}

impl Cards {
    pub fn new(under: Option<String>, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let answers = answers(cx);
        let (backs, wants) = (answers.read(cx).backs, answers.read(cx).wants);
        let subs = vec![
            cx.observe(&store, |this, _, cx| {
                if this.moved(cx) {
                    held::moved(cx);
                }
                cx.notify();
            }),
            cx.observe(&answers, |this, answers, cx| {
                let a = answers.read(cx);
                if this.backs != a.backs {
                    this.backs = a.backs;
                    let back = a.back.clone();
                    if let Some((card, kind)) = back.filter(|(c, _)| this.mine(c, cx)) {
                        this.current = Some(card.ask_id.clone());
                        this.reopen = kind.map(|kind| (card, kind));
                        this.shut = false;
                        this.leaving = None;
                        this.keep_in_view();
                    }
                }
                if this.wants != a.wants {
                    this.wants = a.wants;
                    this.current = Some(a.wanted.clone());
                    this.turned.clone_from(&this.current);
                    this.shut = false;
                    this.keep_in_view();
                }
                this.order = this.ids(cx);
                cx.notify();
            }),
        ];
        let mut this = Self {
            store,
            under,
            questions: false,
            boxes: Vec::new(),
            focus: cx.focus_handle(),
            current: None,
            shut: false,
            turned: None,
            turning: false,
            typed: None,
            unfolded: HashSet::new(),
            leaving: None,
            leavings: 0,
            order: Vec::new(),
            backs,
            wants,
            reopen: None,
            texts: Texts::default(),
            prs: Vec::new(),
            prs_at: None,
            in_view: InView::default(),
            _subs: subs,
        };
        this.order = this.ids(cx);
        this
    }

    /// The questions a plan's writer still has for the person, on the plan page of `task`.
    pub fn of_plan(task: String, cx: &mut Context<Self>) -> Self {
        Self {
            questions: true,
            ..Self::new(Some(task), cx)
        }
    }

    /// The cards shown, in the daemon's order, without those just answered.
    pub fn cards(&self, cx: &App) -> Vec<Card> {
        card::cards(self.store.read(cx).data())
            .into_iter()
            .filter(|c| !held::is_away(&c.ask_id, cx) && self.mine(c, cx))
            .map(|mut c| {
                pr_names::name(&mut c, &self.prs);
                c
            })
            .collect()
    }

    fn ids(&self, cx: &App) -> Vec<String> {
        self.cards(cx).into_iter().map(|c| c.ask_id).collect()
    }

    /// The open card, or another in its place, is no longer where it was: one above it came, or
    /// went without being answered here.
    fn moved(&mut self, cx: &App) -> bool {
        let cards = self.cards(cx);
        let now: Vec<String> = cards.iter().map(|c| c.ask_id.clone()).collect();
        let was = std::mem::replace(&mut self.order, now);
        let Some(open) = self.open_at(&cards) else {
            return false;
        };
        let above = was.iter().take_while(|id| **id != cards[open].ask_id);
        !above.eq(&self.order[..open])
    }

    /// Reads the PRs for a card that has the address of one, again when there is news of them.
    pub(super) fn read_prs(&mut self, cards: &[Card], cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let at = store.data().artifact_news();
        if self.prs_at == Some(at) || !cards.iter().any(pr_names::wants) {
            return;
        }
        self.prs_at = Some(at);
        let params = json!({"kind": "pr"});
        let all = store.call("artifact.list", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            // Without an answer the addresses stay.
            let Ok(all) = all.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.prs = mention::prs(&all, this.store.read(cx).data());
                cx.notify();
            });
        })
        .detach();
    }

    /// Card `c` is one of those this list is about.
    fn mine(&self, c: &Card, cx: &App) -> bool {
        let d = self.store.read(cx).data();
        match (&self.under, &c.task_id) {
            (Some(top), Some(t)) if self.questions => {
                c.kind == Kind::Question && d.root_of(t) == d.root_of(top)
            }
            (None, _) => true,
            // A plan waiting has its own bar on the task page.
            (Some(top), Some(t)) => {
                c.kind != Kind::PlanReview
                    && d.is_under(t, top)
                    && !held::is_in_strip(&c.ask_id, cx)
            }
            (Some(_), None) => false,
        }
    }

    /// Which of `cards` is open.
    pub(super) fn open_at(&self, cards: &[Card]) -> Option<usize> {
        let at = |c: &String| cards.iter().position(|x| x.ask_id == *c);
        (!self.shut && !cards.is_empty())
            .then(|| self.current.as_ref().and_then(at).unwrap_or_default())
    }

    /// The cards over a task's terminal, or nothing when it waits for nothing (Mac mini 12/22: a
    /// task waiting for permission showed only Claude's own dialog, with no button of ours).
    pub fn section(this: &Entity<Self>, cx: &App) -> Option<AnyElement> {
        let me = this.read(cx);
        let asks = |c: &Card| c.asked.is_some();
        let tall = !me.unfolded.is_empty() || me.cards(cx).iter().any(asks);
        me.shows(cx).then(|| {
            div()
                .id("task-asks")
                .test_support()
                .flex_none()
                // The terminal under it stays readable when a card is long; a question's answers
                // and its box are in sight.
                .max_h(relative(if tall { 0.6 } else { 0.45 }))
                .overflow_y_scroll()
                .track_scroll(me.scroll())
                .p_2()
                .child(this.clone())
                .into_any_element()
        })
    }

    /// Runs what button `b` of card `c` does. What answers the card goes out at once.
    pub(super) fn act(
        &mut self,
        c: &Card,
        b: &Button,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The next card moved to where the last one was pressed.
        if held::settling(cx) {
            return;
        }
        match &b.act {
            Act::Call(send) => {
                self.leave(c, cx);
                if let Some(t) = self.boxes.iter_mut().find(|t| t.ask_id == c.ask_id) {
                    t.chose = true;
                }
                held::answer(c, send.clone(), None, cx);
                // A click on the card's text gave that the keyboard, and it goes with the card: the
                // next card then took no key (real keys, Mac mini 12/23). A button pressed while
                // the person types to Captain leaves the keyboard there.
                if self.focus.contains_focused(window, cx) {
                    window.focus(&self.focus, cx);
                }
            }
            Act::Text(kind) => {
                self.open_box(c, *kind, window, cx);
                if let Some(t) = self.box_of(&c.ask_id) {
                    window.focus(&t.state.read(cx).focus_handle(cx), cx);
                }
            }
            Act::TakeOver { run, task } => self.take_over(run, task, cx),
            Act::OpenPlan(task) => nav::go(
                Route::Task {
                    id: task.clone(),
                    tab: TaskTab::Plan,
                },
                cx,
            ),
            Act::OpenEval(task) => nav::go(
                Route::Task {
                    id: task.clone(),
                    tab: TaskTab::Trial,
                },
                cx,
            ),
            Act::OpenResult(task) => nav::go(
                Route::Task {
                    id: task.clone(),
                    tab: TaskTab::Result,
                },
                cx,
            ),
            Act::OpenTask(task) => nav::go(Route::task(task.clone()), cx),
            Act::OpenConnectors => nav::go(Route::Connectors, cx),
            Act::Copy(text) => Self::copy(text.clone(), cx),
        }
    }

    /// The page came for card `id`: it is the open one, and `button`, one with a box, is pressed.
    pub fn come_to(
        &mut self,
        id: &str,
        button: Option<&Button>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.current = Some(id.to_owned());
        self.turned.clone_from(&self.current);
        self.shut = false;
        self.keep_in_view();
        window.focus(&self.focus, cx);
        let card = self.cards(cx).into_iter().find(|c| c.ask_id == id);
        if let Some((c, Act::Text(kind))) = card.zip(button.map(|b| b.act.clone())) {
            self.open_box(&c, kind, window, cx);
            if let Some(t) = self.box_of(id) {
                window.focus(&t.state.read(cx).focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    /// Card `id` came by itself: it is the open one, and takes no key until the person turns to it.
    pub(super) fn point_at(&mut self, id: String, cx: &mut Context<Self>) {
        self.current = Some(id);
        self.turned = None;
        self.shut = false;
        self.keep_in_view();
        cx.notify();
    }

    pub(super) fn copy(text: String, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        strip::say(t!("已复制", "Copied"), cx);
    }

    /// The dialog waits in the agent's terminal, on its task page.
    fn take_over(&self, run: &str, task: &str, cx: &mut App) {
        let params = serde_json::json!({"id": run, "on": true});
        let opts = CallOptions::default();
        let reply = self.store.read(cx).call("run.takeover", &params, &opts, cx);
        let to = Route::task(task.to_owned());
        cx.spawn(async move |cx| {
            let reply = reply.await;
            cx.update(|cx| match reply {
                Ok(_) => nav::go(to, cx),
                Err(e) => {
                    strip::failed(failed(t!("接管终端", "Take over terminal"), &e), cx);
                }
            });
        })
        .detach();
    }

    /// Keeps card `c` in its place while it folds away.
    fn leave(&mut self, c: &Card, cx: &mut Context<Self>) {
        let cards = self.cards(cx);
        let Some(at) = cards.iter().position(|x| x.ask_id == c.ask_id) else {
            return;
        };
        // The next one opens, the one before at the end of the list.
        let next = cards.get(at + 1).or_else(|| cards.get(at.checked_sub(1)?));
        self.current = next.map(|c| c.ask_id.clone());
        self.turned.clone_from(&self.current);
        self.shut = false;
        self.keep_in_view();
        self.leaving = Some((at, c.clone()));
        self.leavings += 1;
        let this_one = self.leavings;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FOLDS).await;
            let _ = this.update(cx, |this, cx| {
                if this.leavings == this_one && this.leaving.take().is_some() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Opens card `id`, or closes it when it is the open one. One that opened by itself stays open
    /// when the click is what turned to it (real app, 12/23: it closed under the click).
    pub(super) fn toggle(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let cards = self.cards(cx);
        let was = self.open_at(&cards).map(|at| cards[at].ask_id == id);
        self.shut = was == Some(true) && !std::mem::take(&mut self.turning);
        self.current = Some(id.to_owned());
        self.turned.clone_from(&self.current);
        self.keep_in_view();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cards = self.cards(cx);
        let open = self.open_at(&cards);
        let written = open.and_then(|at| self.box_of(&cards[at].ask_id));
        // Esc leaves the open card's box, and keeps what is written there: one key threw it away, and
        // no undo brought it back. In any other box it is not the card's: it came here from the chat,
        // took the keyboard along, and the next number typed answered the card (real app, 12/26).
        if ev.keystroke.key == "escape"
            && let Some(t) = written
            && t.state.read(cx).focus_handle(cx).is_focused(window)
        {
            let empty = (!t.written(cx)).then(|| t.ask_id.clone());
            cx.stop_propagation();
            if let Some(id) = empty {
                self.cancel(&id, cx);
            }
            return window.focus(&self.focus, cx);
        }
        let m = &ev.keystroke.modifiers;
        // Words come first: a number typed in any box is one, and with an answer half written under
        // the card a number beside the box is more likely meant for it.
        if m.control || m.alt || m.platform || m.function || in_box(window) {
            return;
        }
        // Holding a key down is one press: its repeat must not answer the next card.
        if ev.is_held || written.is_some_and(|t| t.written(cx)) {
            return;
        }
        let key = ev.keystroke.key.as_str();
        let now = cx.background_executor().now();
        let typing = (self.typed).is_some_and(|at| now.duration_since(at) < TYPING);
        if keys::is_text(key) || (typing && key != "]") {
            self.typed = Some(now);
            return;
        }
        match keys::press(&cards, open, key) {
            Press::Ignore => return,
            // The keyboard was elsewhere, or this card opened by itself: `]` turns to it first.
            Press::Next(_) if open.is_some() && !self.live(&cards, open, window, cx) => {
                self.turn(cx);
                window.focus(&self.focus, cx);
                self.keep_in_view();
            }
            Press::Next(id) => {
                if let Some(at) = cards.iter().position(|c| c.ask_id == id) {
                    self.bring(at, cx);
                }
                self.current = Some(id);
                self.turned.clone_from(&self.current);
                window.focus(&self.focus, cx);
                self.shut = false;
                self.keep_in_view();
            }
            Press::Run { .. } if !self.live(&cards, open, window, cx) => return,
            // A card scrolled away: this press only shows it.
            Press::Run { card, .. } if self.bring(card, cx) => {}
            Press::Run { card, button } => {
                let c = &cards[card];
                self.act(c, &c.buttons[button], window, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn box_of(&self, id: &str) -> Option<&Typing> {
        self.boxes.iter().find(|t| t.ask_id == id)
    }

    /// The language changed: the open boxes say it in the new one, with the words in them as they
    /// are. A box whose card is gone has words in it, so what it would say empty is not seen.
    pub(super) fn say_again(&self, window: &mut Window, cx: &mut Context<Self>) {
        for card in self.cards(cx) {
            if let Some(t) = self.box_of(&card.ask_id) {
                let hint = hint(&card, t.kind);
                t.state
                    .update(cx, |s, cx| s.set_placeholder(hint, window, cx));
            }
        }
    }

    /// Makes card `card`'s box, with the words it had before.
    fn open_box(
        &mut self,
        card: &Card,
        kind: TextKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = card.ask_id.as_str();
        if self.box_of(id).is_some_and(|t| t.kind == kind) {
            return;
        }
        self.boxes.retain(|t| t.ask_id != id);
        let hint = hint(card, kind);
        let state = cx.new(|cx| {
            // A pasted list or code keeps its lines (12/22).
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(hint)
        });
        let ask = id.to_owned();
        let sub = cx.subscribe_in(
            &state,
            window,
            move |this, state, ev: &InputEvent, window, cx| {
                if sends(ev, state, window, cx) {
                    this.submit(&ask, window, cx);
                }
            },
        );
        let kept = kept::keep(kept_as(id, kind), &state, window, cx);
        self.boxes.push(Typing {
            ask_id: id.to_owned(),
            title: card.title.clone(),
            at: 0,
            kind,
            state,
            chose: false,
            _subs: [sub, kept],
        });
        cx.notify();
    }

    /// Answers card `id` with what is in its box. An empty answer sends nothing; an empty reason is
    /// one.
    pub(super) fn submit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Its card is gone: there is nothing to answer, and the words stay.
        let Some(card) = self.cards(cx).into_iter().find(|c| c.ask_id == id) else {
            return;
        };
        let Some(t) = self.box_of(id) else { return };
        let (kind, text) = (t.kind, t.state.read(cx).value().trim().to_owned());
        let Some(send) = card::submit(self.store.read(cx).data(), id, kind, &text) else {
            return;
        };
        self.leave(&card, cx);
        // The words stay kept until they went through: a failure opens the box with them.
        self.boxes.retain(|t| t.ask_id != id);
        held::answer(&card, send, Some(kind), cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The person turned to the open card.
    pub(super) fn turn(&mut self, cx: &App) {
        let cards = self.cards(cx);
        self.turned = self.open_at(&cards).map(|at| cards[at].ask_id.clone());
    }

    /// The person pressed the mouse on card `id`; the focus follows by itself.
    pub(super) fn turn_to(&mut self, id: &str, window: &Window, cx: &App) {
        self.turning =
            self.turned.as_deref() != Some(id) || !self.focus.contains_focused(window, cx);
        self.turned = Some(id.to_owned());
    }

    /// A number answers the open card now: the person turned to it, the keyboard is here, and no
    /// words are half written under it.
    pub(super) fn live(
        &self,
        cards: &[Card],
        open: Option<usize>,
        window: &Window,
        cx: &App,
    ) -> bool {
        open.is_some_and(|at| {
            let id = &cards[at].ask_id;
            self.turned.as_ref() == Some(id)
                && self.focus.contains_focused(window, cx)
                && !in_box(window)
                && !self.box_of(id).is_some_and(|t| t.written(cx))
        })
    }

    /// An answer or a reason is written under a card and not sent.
    #[must_use]
    pub fn unsent(&self, cx: &App) -> bool {
        let cards = self.cards(cx);
        self.boxes
            .iter()
            .any(|t| t.written(cx) && cards.iter().any(|c| c.ask_id == t.ask_id))
    }

    /// Closes card `id`'s box and drops its words.
    pub(super) fn cancel(&mut self, id: &str, cx: &mut Context<Self>) {
        for t in self.boxes.extract_if(.., |t| t.ask_id == id) {
            kept::forget(&kept_as(&t.ask_id, t.kind), cx);
        }
        cx.notify();
    }

    /// Before drawing: boxes nobody wrote in go with their cards. Returns the box that is missing:
    /// the open card's own, or the one whose words came back.
    pub(super) fn settle_boxes(
        &mut self,
        cards: &[Card],
        cx: &mut Context<Self>,
    ) -> Option<(Card, TextKind)> {
        let open = self.open_at(cards).map(|at| &cards[at]);
        for t in &mut self.boxes {
            if let Some(at) = cards.iter().position(|c| c.ask_id == t.ask_id) {
                t.at = at;
                // It came back: the answer did not go through.
                t.chose = false;
            }
        }
        self.boxes
            .retain(|t| t.written(cx) || open.is_some_and(|c| c.ask_id == t.ask_id));
        let wanted = self.reopen.take().or_else(|| {
            let c = open?;
            let own = c.buttons.iter().any(|b| inline(c, b));
            own.then(|| (c.clone(), TextKind::Answer))
        });
        wanted.filter(|(c, _)| self.box_of(&c.ask_id).is_none())
    }

    /// Opens the box [`Self::settle_boxes`] asked for, once the frame is drawn.
    pub(super) fn box_later(
        card: Card,
        kind: TextKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.defer_in(window, move |this, window, cx| {
            this.open_box(&card, kind, window, cx);
        });
    }
}

impl Focusable for Cards {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
