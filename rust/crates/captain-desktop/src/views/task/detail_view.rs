//! The selected node's detail under the tree list, drawn from [`super::detail::Detail`]. Only the
//! status mark takes a status colour; text is body or muted grey.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, TestSupportExt as _, div};

use super::detail::{Detail, Evidence};
use crate::ui::tone::Tone;
use crate::views::status::Tone as StatusTone;

/// `views::status` names its own three tones; the colour comes from `ui::tone`.
#[must_use]
pub const fn status_tone(t: StatusTone) -> Tone {
    match t {
        StatusTone::NeedsYou => Tone::NeedsYou,
        StatusTone::Success => Tone::Success,
        StatusTone::Neutral => Tone::Muted,
    }
}

fn line(id: &'static str, text: String, tone: Tone, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(SharedString::from(text.clone()))
        .text_xs()
        .text_color(tone.hsla(cx))
        .child(text)
        .into_any_element()
}

fn section(id: &'static str, head: &str, body: &str, cx: &App) -> Option<AnyElement> {
    (!body.is_empty()).then(|| {
        v_flex()
            .gap_0p5()
            .child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(head.to_owned()),
            )
            .child(
                div()
                    .id(id)
                    .test_support()
                    .aria_label(SharedString::from(body.to_owned()))
                    .text_sm()
                    .text_color(Tone::Text.hsla(cx))
                    .whitespace_normal()
                    .child(body.to_owned()),
            )
            .into_any_element()
    })
}

/// The detail block; `id`s are `detail-*` for the driver.
#[must_use]
pub fn detail_view(x: &Detail, cx: &App) -> AnyElement {
    let mut rows: Vec<AnyElement> = vec![
        h_flex()
            .gap_1()
            .child(
                div()
                    .text_color(status_tone(x.status.tone()).hsla(cx))
                    .child(x.status.shape()),
            )
            .child(
                div()
                    .id("detail-title")
                    .test_support()
                    .aria_label(SharedString::from(format!(
                        "{} {}",
                        x.title,
                        x.status.label()
                    )))
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .whitespace_normal()
                    .child(x.title.clone()),
            )
            .into_any_element(),
    ];
    if !x.meta.is_empty() {
        rows.push(line("detail-meta", x.meta.clone(), Tone::Muted, cx));
    }
    if let Some(w) = &x.wave {
        rows.push(line("detail-wave", w.clone(), Tone::Muted, cx));
    }
    if !x.waits.is_empty() {
        let t = format!("⇠ 等 {}", x.waits.join("、"));
        rows.push(line("detail-waits", t, Tone::Muted, cx));
    }
    if !x.holds.is_empty() {
        let t = format!("⇢ {} 在等它", x.holds.join("、"));
        rows.push(line("detail-holds", t, Tone::Muted, cx));
    }
    if let Some((kind, text)) = &x.evidence {
        // A failed check is shown, not asked: its Needs-you card is the red one.
        let tone = match kind {
            Evidence::Pass => Tone::Success,
            Evidence::Bad => Tone::Text,
            Evidence::Checking => Tone::Muted,
        };
        rows.push(line("detail-evidence", format!("证据 {text}"), tone, cx));
    }
    if let Some(r) = &x.run {
        rows.push(line("detail-run", r.clone(), Tone::Muted, cx));
    }
    if let Some(c) = &x.cost {
        rows.push(line("detail-cost", c.clone(), Tone::Muted, cx));
    }
    if x.options > 0 {
        let t = format!("{} 个拆法待选：在计划页选一个", x.options);
        rows.push(line("detail-options", t, Tone::Text, cx));
    }
    rows.extend(section("detail-brief", "brief", &x.brief, cx));
    rows.extend(section("detail-acceptance", "完成条件", &x.acceptance, cx));
    v_flex()
        .id("task-detail")
        .gap_1()
        .p_2()
        .children(rows)
        .into_any_element()
}
