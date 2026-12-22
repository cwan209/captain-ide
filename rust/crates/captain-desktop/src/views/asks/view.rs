//! The Needs-you cards as GPUI elements: each card's heading, task path, body and buttons, an
//! input under a card for an answer or a reason to deny, and one line saying how the last call
//! went. Home shows every card; a task page the ones of its task and those under it (`under`).

use std::collections::HashSet;

use captain_client::CallOptions;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Div, Entity, FocusHandle, Focusable, KeyDownEvent,
    SharedString, Stateful, Subscription, TestSupportExt as _, Window, div, px, relative,
};

use super::body;
use super::card::{self, Act, Card, Kind, Send, TextKind};
use super::in_view::InView;
use super::keys::{self, Press};
use super::texts::Texts;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::ui::kept;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::{one_line_tall, sends};
use crate::views::captain::links;
use crate::views::failed;
use crate::{t, tf};

/// How long "…：已发出" stays (the card it answered is gone by then).
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(6);

/// The input open under one card.
struct Typing {
    ask_id: String,
    kind: TextKind,
    state: Entity<TextareaState>,
    /// Sent and not answered yet: the box stays until it went through.
    sending: bool,
    _subs: [Subscription; 2],
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Cards {
    store: Entity<Store>,
    /// Show only the asks of this task and the tasks under it, on that task's page.
    under: Option<String>,
    /// The daemon answered when the store last changed.
    connected: bool,
    /// Only the questions about the whole tree `under` is in, beside its plan.
    questions: bool,
    typing: Option<Typing>,
    /// How the last call went: the text, and whether it failed.
    notice: Option<(String, bool)>,
    focus: FocusHandle,
    /// The card the keys act on; the first one when `None` or gone.
    current: Option<String>,
    /// A key that needs two presses, pressed once on this card.
    armed: Option<(String, char)>,
    /// Counts the first presses, so an old one's timer leaves a newer one alone.
    armings: usize,
    /// Cards whose folded text is shown.
    unfolded: HashSet<String>,
    texts: Texts,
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

    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
    fn again(&self, id: &str) -> Option<String> {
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

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.close_box(cx);
        cx.notify();
    }

    /// Closes the box with its words sent or dropped.
    fn close_box(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.typing.take() {
            kept::forget(&kept_as(&t.ask_id, t.kind), cx);
        }
    }

    /// One of a card's buttons; its key shows on hover, not in the label (Luke 12/21). Not while
    /// the person types an answer under the card: the keys go to the box then, and the tip of the
    /// button just pressed covered the box's placeholder (Mac mini 12/22).
    fn button(
        c: &Card,
        i: usize,
        b: &card::Button,
        tips: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = &c.ask_id;
        let (card, act) = (c.clone(), b.act.clone());
        let key = b.key.to_ascii_uppercase();
        let closes = matches!(&b.act, Act::Call(s) if s.call.method == "ask.dismiss");
        let (tip, cap) = if closes {
            (
                t!(
                    "关掉这张卡片，不回答；选中时连按两次",
                    "Closes this card without an answer; press twice while selected"
                ),
                format!("{key} {key}"),
            )
        } else if b.twice() {
            (
                t!(
                    "这张卡片选中时，连按两次",
                    "Press twice while this card is selected"
                ),
                format!("{key} {key}"),
            )
        } else {
            (
                t!("这张卡片选中时按", "Press while this card is selected"),
                key.to_string(),
            )
        };
        let name = SharedString::from(format!("ask-{id}-{i}"));
        let long = columns(&b.label) > ONE_LINE;
        let button = if long {
            parts::wrapping(name, b.label.clone(), cx)
        } else {
            parts::secondary(name, b.label.clone(), cx)
        }
        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
            // The second half of a double click: the card it was meant for may be gone and the
            // next one's button under the pointer.
            if ev.click_count() > 1 {
                return;
            }
            this.act(&card, &act, window, cx);
        }));
        let keys = SharedString::from(format!("ask-{id}-{i}-keys"));
        if tips {
            parts::with_keys(keys, button, tip, Kbd::label(cap))
        } else {
            div().id(keys).flex_none().child(button)
        }
        .when(long, Styled::w_full)
    }

    /// `current` marks the card the keys act on, while the cards have the keys (`keys`).
    /// A card's buttons, without key tips while the person types an answer under it.
    fn buttons(&self, c: &Card, cx: &mut Context<Self>) -> Div {
        let tips = self.typing.as_ref().is_none_or(|t| t.ask_id != c.ask_id);
        let mut buttons = h_flex().flex_wrap().gap_2().pt_1();
        for (i, b) in c.buttons.iter().enumerate() {
            buttons = buttons.child(Self::button(c, i, b, tips, cx));
        }
        // Here and at the card's top: under all the cards it was off the screen when they were
        // taller than the window (Mac mini 12/22).
        buttons.children(self.again(&c.ask_id).map(|text| {
            div()
                .id(SharedString::from(format!("ask-{}-again", c.ask_id)))
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .self_center()
                .text_sm()
                .child(text)
        }))
    }

    fn card_element(
        &self,
        c: &Card,
        current: bool,
        keys: bool,
        texts: &mut Texts,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = c.ask_id.clone();
        let pick = id.clone();
        // The whole title, on its own line (Luke 12/22: a cut title said nothing about which task
        // it was; beside the heading the key hint cut even a short one). The parents may be cut.
        let (beside, title) = if c.task_id.is_none() {
            (c.title.clone(), None)
        } else {
            (c.path.join(" › "), Some(c.title.clone()))
        };
        let open = self.unfolded.contains(&id);
        let toggled = id.clone();
        let toggle = cx.listener(move |this, _: &ClickEvent, _, cx| {
            if !this.unfolded.remove(&toggled) {
                this.unfolded.insert(toggled.clone());
            }
            cx.notify();
        });
        let buttons = self.buttons(c, cx);
        let typing = self.typing.as_ref().filter(|t| t.ask_id == id).map(|t| {
            h_flex()
                .gap_2()
                .pt_1()
                .child(
                    div()
                        .id(SharedString::from(format!("ask-{id}-input")))
                        .test_support()
                        .aria_label(t!(
                            "写理由或回答，回车发送",
                            "Write a reason or answer; Enter sends"
                        ))
                        .flex_1()
                        .child(one_line_tall(&t.state)),
                )
                .child(
                    parts::secondary(
                        SharedString::from(format!("ask-{id}-cancel")),
                        t!("取消", "Cancel"),
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                )
        });
        let edge = if c.kind == Kind::Note {
            Tone::Muted
        } else {
            Tone::NeedsYou
        };
        v_flex()
            .id(SharedString::from(format!("ask-{id}")))
            .test_support()
            .aria_label(SharedString::from(format!("{} · {}", c.label, c.title)))
            .p_3()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_l(px(3.))
            // The card's edge is red: it waits on the person. A note does not.
            .border_color(edge.hsla(cx))
            .bg(if current {
                Tone::Selected
            } else {
                Tone::Surface
            }
            .hsla(cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.current = Some(pick.clone());
                // A button under the card may have just opened (and focused) an input.
                if this.typing.is_none() {
                    window.focus(&this.focus, cx);
                }
                cx.notify();
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_color(edge.hsla(cx)).child(c.label))
                    // #658: a long path pushed the key hint past the card's edge at 1440 px.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(beside),
                    )
                    .when(current && keys, |h| {
                        h.child(key_hint(&id, self.again(&id), cx))
                    }),
            )
            .children(title.map(|t| {
                div()
                    .id(SharedString::from(format!("ask-{id}-title")))
                    .test_support()
                    .aria_label(SharedString::from(t.clone()))
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .whitespace_normal()
                    .child(t)
            }))
            .child(body::body(c, open, toggle, texts, cx))
            .child(buttons)
            .children(typing)
            .children(body::evidence(c, open, texts, cx))
            .into_any_element()
    }
}

impl Render for Cards {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cards = self.cards(cx);
        let keys = self.focus.is_focused(window);
        let notice = self.notice.clone().map(|(text, err)| {
            parts::closable(
                "asks-notice",
                div()
                    .id("asks-notice")
                    .test_support()
                    .aria_label(SharedString::from(text.clone()))
                    .text_sm()
                    .text_color(if err { Tone::Caution } else { Tone::Muted }.hsla(cx))
                    .child(text),
                err,
                cx.listener(|this, _, _, cx| {
                    this.notice = None;
                    cx.notify();
                }),
                cx,
            )
        });
        let empty = cards.is_empty();
        let at = self
            .current
            .as_deref()
            .and_then(|c| cards.iter().position(|x| x.ask_id == c))
            .unwrap_or(0);
        let mut texts = std::mem::take(&mut self.texts);
        let elements: Vec<AnyElement> = cards
            .iter()
            .enumerate()
            .map(|(i, c)| self.card_element(c, i == at, keys, &mut texts, cx))
            .collect();
        texts.sweep();
        self.texts = texts;
        v_flex()
            .id("asks")
            .track_scroll(&self.in_view.column)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .gap_2()
            // Under the cards: a note appearing or going must not move the card under the pointer.
            .children(elements)
            .children(notice)
            .when(empty && self.under.is_none(), |l| {
                l.child(
                    div()
                        .id("asks-empty")
                        .test_support()
                        .aria_label(t!("没有等你处理的事", "Nothing needs you"))
                        .text_sm()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(t!("没有等你处理的事", "Nothing needs you")),
                )
            })
    }
}

impl Focusable for Cards {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A button label wider than this gets a row of its own and wraps: an offered answer can be a
/// whole sentence. In Latin letters, so a card at its narrowest still holds a short one.
const ONE_LINE: usize = 32;

/// About how wide `s` is, in Latin letters: a Chinese one takes two.
fn columns(s: &str) -> usize {
    s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

/// Says the keys act on this card, or that one waits to be pressed `again`. It keeps its width; the
/// path beside it gives way.
fn key_hint(id: &str, again: Option<String>, cx: &mut Context<Cards>) -> impl IntoElement {
    let armed = again.is_some();
    let text = again.unwrap_or_else(|| {
        t!("按键作用在这张卡 · ] 换下一张", "Keys act here · ] next").to_owned()
    });
    div()
        .id(SharedString::from(format!("ask-{id}-current")))
        .test_support()
        .aria_label(t!("按键作用在这张卡", "Keys act on this card"))
        .flex_none()
        .text_xs()
        .text_color(if armed { Tone::Text } else { Tone::Muted }.hsla(cx))
        .child(text)
}
