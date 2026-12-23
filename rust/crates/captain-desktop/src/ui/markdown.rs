//! How Markdown looks wherever the app draws it.

use gpui_kit::base::text::{TextViewDefaults, TextViewStyle, editor_host::RenderContext};
use gpui_kit::component::Theme;
use gpui_kit::prelude::*;
use gpui_kit::{App, Overflow, StyleRefinement};

use super::tone::Tone;

/// Makes [`style`] what every text view starts from, now and after each change of the theme, which
/// puts the library's own back. A view that is given a style, even this one, no longer takes the
/// colour of the text around it: grey words in a plan came out black (Mac mini, 12/23). So only a
/// view that sets its own colours calls [`style`].
pub fn install(cx: &mut App) {
    fn put(cx: &mut App) {
        let style = style(cx);
        TextViewDefaults::global(cx).with_style(style).install(cx);
    }
    put(cx);
    cx.observe_global::<Theme>(put).detach();
}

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

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::ThemeMode;

    use super::*;

    #[gpui_kit::test]
    fn every_text_view_scrolls_tables_and_keeps_the_colour_around_it(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(install);
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            cx.update(|cx| Theme::change(mode, None, cx));
            cx.update(|cx| {
                let now = RenderContext::from_app(cx).style().clone();
                assert_eq!(now.table().overflow.x, Some(Overflow::Scroll), "{mode:?}");
                assert_eq!(now.foreground(), Theme::global(cx).foreground, "{mode:?}");
                assert!(TextViewDefaults::global(cx).inherit_text_color());
            });
        }
    }
}
