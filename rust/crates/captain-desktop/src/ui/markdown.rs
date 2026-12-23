//! How Markdown looks wherever the app draws it.

use gpui_kit::base::text::{TextViewStyle, editor_host::RenderContext};
use gpui_kit::prelude::*;
use gpui_kit::{App, Overflow, StyleRefinement};

use super::tone::Tone;

/// The theme's Markdown, with tables that scroll sideways once their columns are as narrow as they
/// can be read: the last columns of a wide table were cut off with no way to them (12/23).
///
/// The cells' padding is what they have anyway, but said here the library counts it in the text's
/// own size. It took it for that of 100% text, so with larger text 21 stood as a 2 over a 1. The
/// theme's table header is grey on grey.
#[must_use]
pub fn style(cx: &App) -> TextViewStyle {
    let mut table = StyleRefinement::default();
    table.overflow.x = Some(Overflow::Scroll);
    RenderContext::from_app(cx)
        .style()
        .clone()
        .with_table(table)
        .with_table_cell(StyleRefinement::default().px_3())
        .with_table_head(StyleRefinement::default().text_color(Tone::Text.hsla(cx)))
}
