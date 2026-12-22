//! A card's text: what it says, a failed check's criteria one a line, and what is folded until
//! clicked. Never folds a permission: the command it allows must be in sight.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, SharedString, TestSupportExt as _, Window, div};

use super::card::{Card, Kind};
use super::verdict::{self, Check};
use crate::t;
use crate::ui::tone::Tone;

/// Draws `c`'s body; `open` shows the folded part, `toggle` folds and unfolds it.
pub fn body(
    c: &Card,
    open: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let id = &c.ask_id;
    let whole = c.body.join("\n");
    let foldable = matches!(
        c.kind,
        Kind::Question | Kind::Blocked | Kind::Handover | Kind::PlanReview
    );
    let short = verdict::squeeze(&whole).filter(|_| foldable);
    let folds = short.is_some() || !c.details.is_empty();
    let verdict = c.kind == Kind::VerifyFail;
    let lines = match short {
        Some(s) if !open => vec![s],
        _ => c.body.clone(),
    };
    let said: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .chain(c.checks.iter().map(|k| k.text.as_str()))
        .collect();
    let label = SharedString::from(said.join("\n"));
    let mut lines = lines.into_iter().enumerate().map(|(i, l)| {
        div()
            .text_sm()
            .whitespace_normal()
            // What to do about a failed check, under what failed.
            .when(verdict && i > 0, |d| d.text_color(Tone::Muted.hsla(cx)))
            .child(l)
    });
    v_flex()
        .id(SharedString::from(format!("ask-{id}-body")))
        .test_support()
        .aria_label(label)
        .gap_1()
        .children(lines.next())
        .children(
            c.checks
                .iter()
                .enumerate()
                .map(|(i, k)| check(id, i, k, cx)),
        )
        .children(lines)
        .when(folds, |d| {
            let text = match (open, verdict) {
                (true, _) => t!("收起 ▴", "Show less ▴"),
                (false, true) => t!("看证据 ▾", "Show evidence ▾"),
                (false, false) => t!("展开 ▾", "Show more ▾"),
            };
            d.child(
                h_flex().child(
                    div()
                        .id(SharedString::from(format!("ask-{id}-more")))
                        .test_support()
                        .aria_label(text)
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .cursor_pointer()
                        .hover(gpui_kit::Styled::underline)
                        .on_click(toggle)
                        .child(text),
                ),
            )
        })
        .when(open && !c.details.is_empty(), |d| {
            d.child(
                v_flex()
                    .id(SharedString::from(format!("ask-{id}-details")))
                    .test_support()
                    .aria_label(SharedString::from(c.details.clone()))
                    .gap_1()
                    .pt_1()
                    .border_t_1()
                    .border_color(Tone::Border.hsla(cx))
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .children(
                        c.details
                            .lines()
                            .map(|l| div().whitespace_normal().child(l.to_owned())),
                    ),
            )
        })
        .into_any_element()
}

/// `✗ the criterion: why`, what holds in grey.
fn check(id: &str, i: usize, k: &Check, cx: &App) -> impl IntoElement + use<> {
    let (sign, word) = k.mark.sign();
    let tone = match k.mark {
        verdict::Mark::Fail => Tone::NeedsYou,
        verdict::Mark::Unchecked => Tone::Caution,
        verdict::Mark::Pass => Tone::Success,
    };
    let text = if k.mark == verdict::Mark::Pass {
        Tone::Muted
    } else {
        Tone::Text
    };
    h_flex()
        .id(SharedString::from(format!("ask-{id}-check-{i}")))
        .test_support()
        .aria_label(SharedString::from(format!("{word}: {}", k.text)))
        .items_start()
        .gap_2()
        .text_sm()
        .child(
            div()
                .flex_none()
                .w_3()
                .text_color(tone.hsla(cx))
                .child(sign),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_color(text.hsla(cx))
                .child(k.text.clone()),
        )
}
