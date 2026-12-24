//! A failed push, or a PR that did not open, in the strip: the strip's line and the ask's card in
//! one block (Luke 12/24: the same thing was said twice, one above the other). The block has the
//! card's sentence and its first button. "Details" and "Tell Captain…" bring the card itself.

use std::collections::HashSet;

use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FontWeight, SharedString,
    TestSupportExt as _, div, px,
};

use super::prs::Row;
use super::prs_view::{PrStrip, mark};
use crate::t;
use crate::ui::kept;
use crate::ui::parts;
use crate::ui::status_ring::StatusRing;
use crate::ui::tone::Tone;
use crate::views::asks::card::{self, Act, Button, Card, Send, TextKind};
use crate::views::asks::{held, view::kept_as};

/// The person wants the card itself, on the task's page.
#[derive(Debug, Clone)]
pub struct ShowCard {
    pub ask_id: String,
    /// The button pressed, when it was one that needs the card's box.
    pub button: Option<Button>,
}

impl EventEmitter<ShowCard> for PrStrip {}

/// The failures of the strip whose cards went to their own place, and those answered from here.
#[derive(Debug, Default)]
pub(super) struct Cards {
    /// The person asked for the card: the strip has the line and the page the card again.
    out: HashSet<String>,
    /// The answer given here is on its way, or the daemon is at it.
    trying: HashSet<String>,
}

fn again(c: &Card) -> Option<(&Button, &Send)> {
    c.buttons.iter().find_map(|b| match &b.act {
        Act::Call(s) if s.call.method != "ask.dismiss" => Some((b, s)),
        _ => None,
    })
}

/// The first line of the card. What follows, files or a command, is under "Details".
fn sentence(c: &Card) -> String {
    let body = c.body.first().map_or("", |b| b.trim());
    let line = body.lines().next().unwrap_or_default();
    line.strip_suffix('：')
        .map(|l| format!("{l}。"))
        .or_else(|| line.strip_suffix(':').map(|l| format!("{l}.")))
        .unwrap_or_else(|| line.to_owned())
}

impl PrStrip {
    fn card_of(&self, ask: &str, cx: &App) -> Option<Card> {
        let data = self.store.read(cx).data();
        let ask = data.asks().find(|a| a.id == ask)?;
        Some(card::card(data, ask))
    }

    /// Takes the cards of the failures on screen off the page's own list, and gives back those that
    /// are no longer here. A card with words half written stays where they are.
    pub(super) fn take_cards(&mut self, cx: &mut Context<Self>) {
        let away = |id: &String, cx: &App| held::is_away(id, cx);
        self.cards.trying.retain(|id| away(id, cx));
        let rows = if self.here { self.rows(cx) } else { Vec::new() };
        let up = self.up(&rows);
        let ids: Vec<String> = rows[..up]
            .iter()
            .filter_map(|r| r.ask.clone())
            .filter(|id| {
                let written = kept::has(&kept_as(id, TextKind::Answer), cx);
                let card = !away(id, cx) && !written && self.card_of(id, cx).is_some();
                !self.cards.out.contains(id) && (card || self.cards.trying.contains(id))
            })
            .collect();
        held::in_strip(ids, cx);
    }

    fn show_card(&mut self, ask: &str, button: Option<Button>, cx: &mut Context<Self>) {
        self.cards.out.insert(ask.to_owned());
        self.take_cards(cx);
        cx.emit(ShowCard {
            ask_id: ask.to_owned(),
            button,
        });
        cx.notify();
    }

    fn answer(&mut self, c: &Card, send: &Send, cx: &mut Context<Self>) {
        // The cards moved a moment ago, or this is the second half of a double click.
        if held::settling(cx) {
            return;
        }
        self.cards.trying.insert(c.ask_id.clone());
        held::answer(c, send.clone(), None, cx);
        cx.notify();
    }

    /// Row `n` as a block, when its card is the strip's; the line without it.
    pub(super) fn block(&self, n: usize, r: &Row, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = r.ask.clone().filter(|id| held::is_in_strip(id, cx))?;
        if self.cards.trying.contains(&ask) {
            return Some(self.row(n, &r.under_way(t!("正在再试", "Trying again")), cx));
        }
        let c = self.card_of(&ask, cx)?;
        let id = |what: &str| SharedString::from(format!("pr-{what}-{n}"));
        let mut said = sentence(&c);
        // The card folds a long reason away; a few words of it belong here.
        if let Some((why, _)) = r.facts.first().filter(|_| !c.details.is_empty()) {
            said = format!("{said} {why}");
        }
        let details = parts::secondary(id("details"), t!("详情", "Details"), cx).on_click({
            let ask = ask.clone();
            cx.listener(move |this, _, _, cx| this.show_card(&ask, None, cx))
        });
        let is_text = |b: &&Button| b.act == Act::Text(TextKind::Answer);
        let tell = c.buttons.iter().find(is_text).cloned().map(|b| {
            parts::secondary(id("tell"), b.label.clone(), cx).on_click(
                cx.listener(move |this, _, _, cx| this.show_card(&ask, Some(b.clone()), cx)),
            )
        });
        let first = again(&c).map(|(b, send)| {
            let (c, send) = (c.clone(), send.clone());
            parts::primary(id("again"), b.label.clone()).on_click(cx.listener(
                move |this, ev: &ClickEvent, _, cx| {
                    if ev.click_count() == 1 {
                        this.answer(&c, &send, cx);
                    }
                },
            ))
        });
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(r.state.1.hsla(cx))
                            .child(r.state.0.clone()),
                    )
                    .child(div().min_w_0().truncate().child(r.title.clone())),
            )
            .child(
                div()
                    .w_full()
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(said.clone()),
            );
        let label = format!("{} · {} · {said}", r.state.0, r.title);
        Some(
            h_flex()
                .id(id("row"))
                .test_support()
                .aria_label(SharedString::from(label))
                .gap_2()
                .py_1p5()
                .pl_2()
                .pr_1()
                .border_l(px(3.))
                .border_color(r.state.1.hsla(cx))
                .child(StatusRing::new(id("mark"), mark(r)))
                .child(words)
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(details.xsmall())
                        .children(tell.map(Sizable::xsmall))
                        .children(first.map(Sizable::xsmall)),
                )
                .into_any_element(),
        )
    }
}
