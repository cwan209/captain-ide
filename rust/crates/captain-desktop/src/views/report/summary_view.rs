//! The report's top: what happened in one line, and what could be faster or cheaper.

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, FontWeight, IntoElement, SharedString, TestSupportExt as _, div, rems,
};

use super::ledger::takeaway;
use super::model::Report;
use super::page::ReportTab;
use super::summary::{Go, HintRow};
use crate::t;
use crate::ui::parts::secondary;
use crate::ui::tone::Tone;

/// Hints shown at once; the rest are a click away.
pub const HINTS: usize = 1;

#[must_use]
pub fn head(r: &Report) -> Option<impl IntoElement> {
    let line = takeaway(r)?;
    Some(
        div()
            .id("report-takeaway")
            .test_support()
            .aria_label(SharedString::from(line.clone()))
            .text_size(rems(1.375))
            .line_height(rems(1.875))
            .font_weight(FontWeight::SEMIBOLD)
            .child(line),
    )
}

fn hint(i: usize, h: &HintRow, tab: &Entity<ReportTab>, cx: &App) -> AnyElement {
    let button = h.go.clone().map(|go| {
        let tab = tab.clone();
        let label = match go {
            Go::Run(_) => t!("看那一行", "Show it"),
            Go::Costs => t!("看明细", "Show details"),
        };
        secondary(SharedString::from(format!("hint-go-{i}")), label, cx)
            .small()
            .flex_none()
            .on_click(move |_, window, cx| tab.update(cx, |t, cx| t.go(&go, window, cx)))
    });
    h_flex()
        .id(SharedString::from(format!("hint-{i}")))
        .test_support()
        .aria_label(SharedString::from(format!("{}{}", h.lead, h.text)))
        .gap_4()
        .px_4()
        .py_3()
        .rounded_lg()
        .bg(if h.warn {
            Tone::Caution.hsla(cx).opacity(0.12)
        } else {
            Tone::Surface.hsla(cx)
        })
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(h.lead),
                )
                // Long hints wrap instead of running off the page.
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(crate::ui::marks::styled(&h.text, cx))
                        .children(
                            h.saving
                                .clone()
                                .map(|s| div().text_xs().text_color(Tone::Muted.hsla(cx)).child(s)),
                        ),
                ),
        )
        .children(button)
        .into_any_element()
}

pub fn hints(
    rows: &[HintRow],
    all: bool,
    tab: &Entity<ReportTab>,
    cx: &App,
) -> Option<impl IntoElement> {
    let shown = if all { rows.len() } else { HINTS };
    let rest = rows.len().saturating_sub(HINTS);
    let more = (rest > 0).then(|| {
        let tab = tab.clone();
        let label = if all {
            t!("收起", "Show fewer").to_owned()
        } else {
            crate::tf!("还有 {rest} 条", "{rest} more")
        };
        h_flex().child(
            secondary("hints-more", label, cx)
                .small()
                .on_click(move |_, _, cx| tab.update(cx, |t, cx| t.toggle("hints", cx))),
        )
    });
    (!rows.is_empty()).then(|| {
        v_flex()
            .gap_2()
            .children(
                rows.iter()
                    .take(shown)
                    .enumerate()
                    .map(|(i, h)| hint(i, h, tab, cx)),
            )
            .children(more)
    })
}
