//! The Needs-you cards as GPUI elements: a heading, the task's title, and on the open card its
//! text, its buttons and the box for words.

use gpui_kit::Focusable as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Div, FontWeight, MouseButton, SharedString, Stateful,
    TestSupportExt as _, Window, canvas, div,
};

use super::body;
use super::card::{self, Act, Card, Kind};
use super::held;
use super::quiet::{self, columns};
use super::texts::Texts;
use super::view::{Cards, box_words, inline};
use crate::app::nav;
use crate::app::routes::Route;
use crate::t;
use crate::ui::motion;
use crate::ui::parts;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;
use crate::ui::typing::one_line_tall;

impl Cards {
    /// One of a card's buttons; its number shows on hover, not in the label (Luke 12/21). Not while
    /// the person types an answer under the card: the keys go to the box then, and the tip of the
    /// button just pressed covered the box's placeholder (Mac mini 12/22).
    fn button(
        c: &Card,
        i: usize,
        b: &card::Button,
        (tips, live, whole): (bool, bool, bool),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = &c.ask_id;
        let (card, pressed) = (c.clone(), b.clone());
        let closes = matches!(&b.act, Act::Call(s) if s.call.method == "ask.dismiss");
        let for_task =
            matches!(&b.act, Act::Call(s) if s.call.params["scope"].as_str() == Some("task"));
        let tip = if for_task {
            t!(
                "这个任务再要跑同一条命令时，不再问你",
                "This task may run this same command again without asking"
            )
        } else if closes {
            t!("关掉这张卡片，不回答", "Closes this card without an answer")
        } else if live {
            t!("按数字键直接选", "Press the number to choose")
        } else {
            // Said of every button, it lay over the next card's text and button (12/24).
            ""
        };
        let name = SharedString::from(format!("ask-{id}-{i}"));
        let long = whole || columns(&b.label) > ONE_LINE;
        // The first one is what the asker suggests, or the plain yes.
        // Those an agent wrote into its text stand in no such order.
        let main =
            i == 0 && c.kind != Kind::Note && c.asked.as_ref().is_none_or(|q| q.choices.is_empty());
        let button = match (main, long) {
            (true, false) => parts::primary(name, b.label.clone()),
            (false, false) => parts::lesser(name, b.label.clone(), cx),
            (main, true) => parts::wrapping(name, b.label.clone(), main, cx),
        }
        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
            cx.stop_propagation();
            // The second half of a double click: the card it was meant for may be gone and the
            // next one's button under the pointer.
            if ev.click_count() > 1 {
                return;
            }
            this.act(&card, &pressed, window, cx);
        }));
        let keys = SharedString::from(format!("ask-{id}-{i}-keys"));
        if tips && live && i < 9 {
            parts::with_keys(keys, button, tip, Kbd::label((i + 1).to_string()))
        } else if tips && !tip.is_empty() {
            div().id(keys).flex_none().child(button.tooltip(tip))
        } else {
            div().id(keys).flex_none().child(button)
        }
        .when(long, Styled::w_full)
    }

    /// The card's buttons as drawn: those before a question's own box, or those `after` it. The
    /// numbers run from top to bottom, the box having one too.
    fn buttons(&self, c: &Card, after: bool, live: bool, cx: &mut Context<Self>) -> Option<Div> {
        let split = c.buttons.iter().position(|b| inline(c, b));
        let split = split.unwrap_or(c.buttons.len());
        let shown = if after {
            split + 1..c.buttons.len()
        } else {
            0..split
        };
        if shown.is_empty() {
            return None;
        }
        // A question's own box is always there; one opened by a button is being written in.
        let own = split < c.buttons.len();
        let tips = own || self.box_of(&c.ask_id).is_none();
        // Offered answers stand one under the other, as a list to choose from.
        // A 再试一次 or a yes and a no are plain buttons.
        let offered = || c.buttons.iter().filter(|b| is_answer(b));
        let list = c.kind == Kind::Question
            && (offered().count() > 2 || offered().any(|b| columns(&b.label) > SHORT));
        let mut row = h_flex().flex_wrap().gap_2().pt_1();
        for i in shown {
            let b = &c.buttons[i];
            let whole = list && is_answer(b);
            row = row.child(Self::button(c, i, b, (tips, live, whole), cx));
        }
        Some(row)
    }

    /// The box for words, with its button: 回答 on a question, whose box is always there; 取消
    /// where a button opened it.
    fn words(&self, c: &Card, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.box_of(&c.ask_id)?;
        let id = c.ask_id.clone();
        let own = c.buttons.iter().any(|b| inline(c, b));
        let side = if own {
            let empty = t.state.read(cx).value().trim().is_empty();
            parts::secondary(
                SharedString::from(format!("ask-{id}-send")),
                box_words(c).1,
                cx,
            )
            .disabled(empty)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.submit(&id, window, cx);
            }))
        } else {
            parts::secondary(
                SharedString::from(format!("ask-{id}-cancel")),
                t!("取消", "Cancel"),
                cx,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.cancel(&id, cx);
                window.focus(&this.focus, cx);
            }))
        };
        Some(
            h_flex()
                .gap_2()
                .pt_1()
                .child(
                    div()
                        .id(SharedString::from(format!("ask-{}-input", c.ask_id)))
                        .test_support()
                        .aria_label(if own {
                            box_words(c).0
                        } else {
                            t!(
                                "写理由或回答，回车发送",
                                "Write a reason or answer; Enter sends"
                            )
                            .to_owned()
                        })
                        .flex_1()
                        .min_w_0()
                        .child(one_line_tall(&t.state)),
                )
                .child(side),
        )
    }

    /// The task's title: a link to the task's own page, a subtask's too. Underlined on every card,
    /// closed or open: the way there was a button on a few open cards, and not found (12/24).
    fn title(c: &Card, title: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // A card outlives its task's row for a moment, and then has nowhere to lead.
        let task = c
            .task_id
            .clone()
            .filter(|t| nav::store(cx).read(cx).data().node(t).is_some());
        div()
            .id(SharedString::from(format!("ask-{}-title", c.ask_id)))
            .test_support()
            .aria_label(SharedString::from(title.clone()))
            // No wider than its words: beside them a click opens the card, as before.
            .self_start()
            .max_w_full()
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_normal()
            .map(|d| match task {
                None => d.child(title),
                Some(task) => d
                    .underline()
                    .hover(|d| d.text_color(Tone::Muted.hsla(cx)))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        // The card just answered may have moved this one under the pointer.
                        if !held::settling(cx) {
                            nav::go(Route::task(task.clone()), cx);
                        }
                    }))
                    .child(format!("{title}\u{a0}›")),
            })
    }

    /// The heading every card shows; a click opens or closes the card.
    fn head(&self, c: &Card, open: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // On the task's own page its name stands above (Luke 12/23).
        let here = c.task_id.is_some() && c.task_id == self.under;
        let id = c.ask_id.clone();
        // The whole title, on its own line (Luke 12/22: a cut title said nothing about which task
        // it was). The parents may be cut.
        let (beside, title) = if here {
            (String::new(), None)
        } else if c.task_id.is_none() {
            // "Captain asks you" has said the name.
            let named = c.label.starts_with(c.title.as_str());
            (
                if named {
                    String::new()
                } else {
                    c.title.clone()
                },
                None,
            )
        } else {
            (c.path.join(" › "), Some(c.title.clone()))
        };
        let (edge, ring) = if c.kind == Kind::Note {
            (Tone::Muted, Ring::Todo)
        } else if matches!(c.kind, Kind::VerifyFail | Kind::Blocked) {
            (Tone::Failed, Ring::Failed)
        } else {
            (Tone::Waiting, Ring::NeedsYou)
        };
        v_flex()
            .id(SharedString::from(format!("ask-{id}-head")))
            .test_support()
            .w_full()
            .px_4()
            .py_3()
            .gap_1()
            .cursor_pointer()
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| this.toggle(&id, window, cx)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(StatusRing::new(
                        SharedString::from(format!("ask-{id}-mark")),
                        ring,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(edge.hsla(cx))
                            .child(c.label),
                    )
                    .children(c.version.clone().map(|v| {
                        div()
                            .id(SharedString::from(format!("ask-{id}-version")))
                            .test_support()
                            .aria_label(SharedString::from(v.clone()))
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .child(v)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(beside),
                    ),
            )
            .children(title.map(|t| Self::title(c, t, cx)))
            .children(quiet::gist(c).filter(|_| !open).map(|g| {
                div()
                    .id(SharedString::from(format!("ask-{id}-gist")))
                    .test_support()
                    .aria_label(SharedString::from(g.clone()))
                    .text_sm()
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(g)
            }))
    }

    /// What the open card says and offers.
    fn inside(&self, c: &Card, live: bool, texts: &mut Texts, cx: &mut Context<Self>) -> Div {
        let whole = self.unfolded.contains(&c.ask_id);
        let toggled = c.ask_id.clone();
        let toggle = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.let_go();
            if !this.unfolded.remove(&toggled) {
                this.unfolded.insert(toggled.clone());
            }
            cx.notify();
        });
        // Its width is the card's: inside a fold a line of text would set it.
        v_flex()
            .w_full()
            .px_4()
            .pb_4()
            .gap_2()
            .child(body::body(c, whole, toggle, texts, cx))
            .children(self.buttons(c, false, live, cx))
            .children(body::notes(c, whole, texts, cx))
            .children(self.words(c, cx))
            .children(self.buttons(c, true, live, cx))
            .children(body::evidence(c, whole, texts, cx))
    }

    fn card_element(
        &self,
        c: &Card,
        (open, live): (bool, bool),
        texts: &mut Texts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = &c.ask_id;
        let inside = self.inside(c, live, texts, cx).into_any_element();
        let fold = SharedString::from(format!("ask-{id}-fold"));
        let edge = match (live, c.kind) {
            (true, Kind::Note) => Tone::Muted.hsla(cx),
            // Brighter, not red: the ring in the heading says that it waits (Luke 12/22: a red
            // frame around every card was noise). Only while the numbers answer it.
            (true, _) => Tone::Text.hsla(cx).opacity(0.35),
            (false, _) => Tone::Border.hsla(cx),
        };
        v_flex()
            .id(SharedString::from(format!("ask-{id}")))
            .test_support()
            .aria_label(SharedString::from(format!("{} · {}", c.label, c.title)))
            .w_full()
            .rounded_xl()
            .border_1()
            .border_color(edge)
            .bg(Tone::Surface.hsla(cx))
            .on_mouse_down(MouseButton::Left, {
                let id = id.clone();
                cx.listener(move |this, _, window, cx| this.turn_to(&id, window, cx))
            })
            .child(self.head(c, open, cx))
            .child(motion::fold(fold, open, window, cx, |_, _| inside))
            .into_any_element()
    }
}

impl Render for Cards {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cards = self.cards(cx);
        self.read_prs(&cards, cx);
        let open = self.open_at(&cards);
        if let Some((card, kind)) = self.settle_boxes(&cards, cx) {
            Self::box_later(card, kind, window, cx);
        }
        let live = self.live(&cards, open, window, cx);
        let mut texts = std::mem::take(&mut self.texts);
        // Words whose card is gone take its place, so that nothing else moves.
        let mut lefts = self.left_elements(cx).into_iter().peekable();
        let leaving = self.leaving.clone();
        let (mut elements, mut rows) = (Vec::new(), Vec::new());
        for at in 0..=cards.len() {
            if let Some((_, c)) = leaving.as_ref().filter(|(was, _)| *was == at) {
                let gone = self.card_element(c, (true, false), &mut texts, window, cx);
                elements.push(leave(c, false, gone, window, cx));
            }
            while let Some((_, l)) = lefts.next_if(|(was, _)| *was <= at) {
                elements.push(l);
            }
            if let Some(c) = cards.get(at) {
                rows.push(elements.len());
                let card = self.card_element(
                    c,
                    (open == Some(at), live && open == Some(at)),
                    &mut texts,
                    window,
                    cx,
                );
                elements.push(leave(c, true, card, window, cx));
            }
        }
        elements.extend(lefts.map(|(_, l)| l));
        self.in_view.rows = rows;
        texts.sweep();
        self.texts = texts;
        let empty = cards.is_empty() && self.under.is_none();
        // Part of the column, because a card that opens draws it without this function.
        let this = cx.weak_entity();
        let writing = open
            .and_then(|at| self.box_of(&cards[at].ask_id))
            .is_some_and(|t| t.state.read(cx).focus_handle(cx).is_focused(window));
        let looks = canvas(
            move |_, _, cx| {
                cx.defer(move |cx| {
                    let _ = this.update(cx, |this, cx| this.look(open, writing, cx));
                });
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_0();
        v_flex()
            .id("asks")
            .track_scroll(&self.in_view.column)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .gap_2()
            .children(elements)
            .child(looks)
            .when(empty, |l| {
                let text = t!(
                    "没有要你回答的。有新的会出现在这里。",
                    "Nothing to answer. New ones appear here."
                );
                l.child(
                    div()
                        .id("asks-empty")
                        .test_support()
                        .aria_label(text)
                        .py_8()
                        .text_sm()
                        .text_center()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(text),
                )
            })
    }
}

/// A card in its place, or folding away from it.
fn leave(
    c: &Card,
    here: bool,
    card: AnyElement,
    window: &mut Window,
    cx: &mut Context<Cards>,
) -> AnyElement {
    let id = SharedString::from(format!("ask-{}-place", c.ask_id));
    div()
        .w_full()
        .flex_none()
        .when(!here, |d| d.opacity(0.5))
        .child(motion::fold(id, here, window, cx, |_, _| card))
        .into_any_element()
}

fn is_answer(b: &card::Button) -> bool {
    matches!(&b.act, Act::Call(s) if s.call.method == "ask.answer")
}

/// Offered answers no wider than this can stand beside each other, when there are two.
const SHORT: usize = 14;

/// A button label wider than this gets a row of its own and wraps: an offered answer can be a
/// whole sentence. In Latin letters, so a card at its narrowest still holds a short one.
const ONE_LINE: usize = 32;
