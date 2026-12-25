//! A card's text: what it says, a failed check's criteria one a line, and what is folded until
//! clicked. A permission's command is always in sight, a long one cut short (`super::quiet`).

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, SharedString, TestSupportExt as _, Window, div, px, relative,
};

use super::card::{Card, Kind};
use super::choices::Asked;
use super::texts::Texts;
use super::verdict::{self, Check};
use super::view::Cards;
use crate::t;
use crate::ui::mono;
use crate::ui::tone::Tone;

/// The most a card's unfolded evidence takes before it scrolls.
const EVIDENCE_H: f32 = 180.;

/// Draws `c`'s body; `open` shows the folded part, `toggle` folds and unfolds it.
pub fn body(
    c: &Card,
    open: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    texts: &mut Texts,
    cx: &mut Context<Cards>,
) -> AnyElement {
    if let Some(q) = &c.asked {
        return asked(c, q, open, toggle, texts, cx);
    }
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
        .chain(Some(c.command.as_str()).filter(|s| !s.is_empty()))
        .collect();
    let label = SharedString::from(said.join("\n"));
    // What a permission allows is never read as Markdown.
    let raw = is_raw(c);
    let drawn: Vec<AnyElement> = lines
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            div()
                .text_sm()
                .whitespace_normal()
                // What to do about a failed check, under what failed.
                .when(verdict && i > 0, |d| d.text_color(Tone::Muted.hsla(cx)))
                .map(|d| {
                    if raw {
                        d.child(l)
                    } else {
                        d.child(texts.markdown(&l, cx))
                    }
                })
                .into_any_element()
        })
        .collect();
    let mut lines = drawn.into_iter();
    let checks: Vec<AnyElement> = c
        .checks
        .iter()
        .enumerate()
        .map(|(i, k)| check(id, i, k, texts, cx))
        .collect();
    v_flex()
        .id(SharedString::from(format!("ask-{id}-body")))
        .test_support()
        .aria_label(label)
        .gap_1()
        .children(lines.next())
        .children(checks)
        .children(lines)
        .when(!c.command.is_empty(), |d| {
            d.child(
                div()
                    .text_xs()
                    .font_family(mono(cx))
                    .text_color(Tone::Muted.hsla(cx))
                    .whitespace_normal()
                    .child(c.command.clone()),
            )
        })
        .when(c.outside, |d| {
            let text = t!("⚠ 运行时不受任务的限制", "⚠ Runs without the task's limits");
            d.child(
                div()
                    .text_xs()
                    .text_color(Tone::Caution.hsla(cx))
                    .child(text),
            )
        })
        .when(folds, |d| {
            let text = match (open, c.kind) {
                (true, _) => t!("收起 ▴", "Show less ▴"),
                (false, Kind::VerifyFail) => t!("看证据 ▾", "Show evidence ▾"),
                (false, _) if raw => t!("看完整内容 ▾", "Show all of it ▾"),
                (false, _) => t!("展开 ▾", "Show more ▾"),
            };
            d.child(more(id, text, toggle, cx))
        })
        .into_any_element()
}

/// The small words that fold and unfold a card's text.
fn more(
    id: &str,
    text: &'static str,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    h_flex()
        .child(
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
        )
        .into_any_element()
}

/// A question: what it asks first, then, quieter, what it rests on. Its answers are the card's
/// buttons; [`notes`] go under them.
fn asked(
    c: &Card,
    q: &Asked,
    open: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    texts: &mut Texts,
    cx: &mut Context<Cards>,
) -> AnyElement {
    let (short, _, folds) = q.folded();
    let context = if open { q.context.clone() } else { short };
    let quoted = if open { q.quoted.clone() } else { q.quote().0 };
    let listed = c.listed();
    let mut said = vec![q.question.clone()];
    said.extend(listed.iter().cloned());
    said.extend(Some(quoted.clone()).filter(|s| !s.is_empty()));
    said.extend(Some(context.clone()).filter(|s| !s.is_empty()));
    v_flex()
        .id(SharedString::from(format!("ask-{}-body", c.ask_id)))
        .test_support()
        .aria_label(SharedString::from(said.join("\n")))
        .w_full()
        .gap_2()
        .line_height(relative(1.5))
        .child(
            div()
                .whitespace_normal()
                .child(texts.markdown(&q.question, cx)),
        )
        .children(
            listed
                .into_iter()
                .map(|l| div().text_sm().whitespace_normal().child(l)),
        )
        .when(!quoted.is_empty(), |d| {
            d.child(
                div()
                    .text_sm()
                    .whitespace_normal()
                    .child(texts.markdown(&quoted, cx)),
            )
        })
        .when(!context.is_empty(), |d| {
            d.child(quiet(texts.markdown(&context, cx), cx))
        })
        .when(folds, |d| {
            let text = if open {
                t!("收起 ▴", "Show less ▴")
            } else {
                t!("展开 ▾", "Show more ▾")
            };
            d.child(more(&c.ask_id, text, toggle, cx))
        })
        .into_any_element()
}

/// What an agent said after its question, under the answers.
pub fn notes(
    c: &Card,
    open: bool,
    texts: &mut Texts,
    cx: &mut Context<Cards>,
) -> Option<AnyElement> {
    let q = c.asked.as_ref()?;
    let notes = if open { q.notes.clone() } else { q.folded().1 };
    (!notes.is_empty()).then(|| {
        div()
            .id(SharedString::from(format!("ask-{}-notes", c.ask_id)))
            .test_support()
            .aria_label(SharedString::from(notes.clone()))
            .w_full()
            .line_height(relative(1.5))
            .child(quiet(texts.markdown(&notes, cx), cx))
            .into_any_element()
    })
}

fn quiet(text: impl IntoElement, cx: &App) -> impl IntoElement {
    div()
        .text_sm()
        .whitespace_normal()
        .text_color(Tone::Muted.hsla(cx))
        .child(text)
}

fn is_raw(c: &Card) -> bool {
    matches!(c.kind, Kind::Permission | Kind::TerminalPermission)
}

/// The unfolded evidence. It goes under the card's buttons, so opening it never moves them: above,
/// it pushed them out of a narrow window even in a box of its own (Mac mini 12/22).
pub fn evidence(
    c: &Card,
    open: bool,
    texts: &mut Texts,
    cx: &mut Context<Cards>,
) -> Option<AnyElement> {
    if !open || c.details.is_empty() {
        return None;
    }
    let details = if is_raw(c) {
        div()
            .font_family(mono(cx))
            .whitespace_normal()
            .child(c.details.clone())
            .into_any_element()
    } else {
        texts.markdown(&c.details, cx).into_any_element()
    };
    Some(
        v_flex()
            .id(SharedString::from(format!("ask-{}-details", c.ask_id)))
            .test_support()
            .aria_label(SharedString::from(c.details.clone()))
            // A command is read to its end before it is allowed: its last line was cut off with
            // nothing to say so (Mac mini 12/23). The buttons are above it either way.
            .when(!is_raw(c), |d| d.max_h(px(EVIDENCE_H)).overflow_y_scroll())
            .gap_1()
            .mt_1()
            .pt_1()
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .text_xs()
            .text_color(Tone::Muted.hsla(cx))
            .child(details)
            .into_any_element(),
    )
}

/// `✗ the criterion: why`, what holds in grey.
fn check(id: &str, i: usize, k: &Check, texts: &mut Texts, cx: &mut Context<Cards>) -> AnyElement {
    let (sign, word) = k.mark.sign();
    let tone = match k.mark {
        verdict::Mark::Fail => Tone::Failed,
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
                .child(texts.markdown(&k.text, cx)),
        )
        .into_any_element()
}
