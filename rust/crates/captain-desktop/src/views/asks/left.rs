//! Words written for a card that was answered elsewhere meanwhile, or with one of its buttons. The card goes and took them with
//! it without a word (exploratory test 12/22, U3): they stay in its place, to be copied or closed.

use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, TestSupportExt as _, div, px};

use super::view::{Cards, Typing};
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::one_line_tall;

impl Cards {
    /// A card waits here, or words whose card is gone.
    #[must_use]
    pub fn shows(&self, cx: &App) -> bool {
        !self.cards(cx).is_empty() || !self.lefts(cx).is_empty()
    }

    /// The boxes whose card was answered elsewhere, with something written in them.
    pub(super) fn lefts(&self, cx: &App) -> Vec<&Typing> {
        let cards = self.cards(cx);
        self.boxes
            .iter()
            .filter(|t| !cards.iter().any(|c| c.ask_id == t.ask_id))
            .filter(|t| !t.state.read(cx).value().trim().is_empty())
            .collect()
    }

    /// The words left, each with the place its card had, in that order.
    pub(super) fn left_elements(&self, cx: &mut Context<Self>) -> Vec<(usize, AnyElement)> {
        let mut lefts: Vec<_> = self
            .lefts(cx)
            .into_iter()
            .map(|t| {
                (
                    t.at,
                    t.ask_id.clone(),
                    t.title.clone(),
                    t.state.clone(),
                    t.chose,
                )
            })
            .collect();
        lefts.sort_by_key(|(at, ..)| *at);
        lefts
            .into_iter()
            .map(|(at, id, title, state, chose)| {
                (at, Self::left_element(&id, title, &state, chose, cx))
            })
            .collect()
    }

    fn left_element(
        id: &str,
        title: String,
        state: &Entity<TextareaState>,
        chose: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (words, closed) = (state.clone(), id.to_owned());
        let why = if chose {
            t!(
                "你的选择已经送出，写的这段话没有发出去：",
                "Your choice was sent; the words you wrote were not:"
            )
        } else {
            t!(
                "你写的时候，这张卡片已经在别处处理了。这段话没有发出去：",
                "This card was answered elsewhere while you were writing. Your words were not sent:"
            )
        };
        v_flex()
            .id(SharedString::from(format!("ask-{id}-left")))
            .test_support()
            .aria_label(why)
            .p_3()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_l(px(3.))
            .border_color(Tone::Caution.hsla(cx))
            .bg(Tone::Surface.hsla(cx))
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(SharedString::from(title)),
            )
            .child(div().text_sm().child(why))
            .child(one_line_tall(state))
            .child(
                h_flex()
                    .gap_2()
                    .pt_1()
                    .child(
                        parts::secondary(
                            SharedString::from(format!("ask-{id}-left-copy")),
                            t!("复制", "Copy"),
                            cx,
                        )
                        .on_click(move |_, _, cx| {
                            Self::copy(words.read(cx).value().to_string(), cx);
                        }),
                    )
                    .child(
                        parts::secondary(
                            SharedString::from(format!("ask-{id}-left-close")),
                            t!("关掉", "Close"),
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.cancel(&closed, cx))),
                    ),
            )
            .into_any_element()
    }
}
