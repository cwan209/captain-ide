//! The Needs-you cards as GPUI elements: each card's heading, task path, body and buttons, the
//! input under a card, and the line saying how the last call went. What they do is in
//! [`super::view`].

use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Div, SharedString, Stateful, TestSupportExt as _, Window, div, px,
};

use super::body;
use super::card::{self, Act, Card, Kind};
use super::texts::Texts;
use super::view::Cards;
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::one_line_tall;

impl Cards {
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
