//! The top of the task detail, design A (Luke 12/21: "主次不清"): a verdict badge and key-figure
//! tiles, so the outcome and the numbers stand above the grey details.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, TestSupportExt as _, div};

use super::detail::Tile;
use crate::ui::tone::Tone;

/// `✓ PASS 4/4` on a faint wash of its tone.
pub fn pill(text: String, tone: Tone, cx: &App) -> AnyElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .bg(tone.hsla(cx).opacity(0.14))
        .text_color(tone.hsla(cx))
        .text_sm()
        .font_weight(gpui_kit::FontWeight::BOLD)
        .child(text)
        .into_any_element()
}

/// The tiles side by side, each a bold value over a small grey label;
/// lighter than the title and the verdict, which come first.
pub fn tiles(tiles: &[Tile], cx: &App) -> Option<AnyElement> {
    if tiles.is_empty() {
        return None;
    }
    let items = tiles.iter().map(|t| {
        v_flex()
            .id(t.id)
            .test_support()
            .aria_label(SharedString::from(format!("{} {}", t.value, t.label)))
            // Capped, so a 640 px column does not stretch them into the loudest thing on it.
            .flex_auto()
            .min_w_0()
            .max_w(gpui_kit::px(160.))
            .px_2()
            .py_1p5()
            .rounded_md()
            .bg(Tone::Surface.hsla(cx))
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(Tone::Text.hsla(cx))
                    .whitespace_nowrap()
                    .child(t.value.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .truncate()
                    .child(t.label.clone()),
            )
    });
    Some(
        h_flex()
            .gap_1p5()
            .items_start()
            .children(items)
            .into_any_element(),
    )
}
