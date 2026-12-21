//! Code colours (code tab, diffs): gpui-kit's default palettes with two fixes from the Mac mini
//! check (12/21). Light comments were bright blue, louder than keywords; YAML keys and CSS
//! properties (`property`) were near the text colour, so they looked uncoloured in both themes.

use std::sync::Arc;

use gpui_kit::App;
use gpui_kit::component::Theme;
use gpui_kit::component::highlighter::{HighlightTheme, ThemeStyle};

fn colour(hex: &str) -> Option<ThemeStyle> {
    serde_json::from_value(serde_json::json!({ "color": hex })).ok()
}

/// `theme` with the comment and property colours fixed for its light or dark mode.
#[must_use]
pub fn tuned(theme: &HighlightTheme) -> HighlightTheme {
    let mut t = theme.clone();
    let syntax = &mut t.style.syntax;
    if theme.appearance.is_dark() {
        syntax.property = colour("#7DD3C0");
    } else {
        syntax.comment = colour("#6A737D");
        syntax.comment_doc = colour("#6A737D");
        syntax.property = colour("#0E7490");
    }
    t
}

/// Applies [`tuned`] to the current theme. Call after every light/dark switch: the switch
/// reloads gpui-kit's palette.
pub fn tune(cx: &mut App) {
    let theme = Theme::global_mut(cx);
    theme.highlight_theme = Arc::new(tuned(&theme.highlight_theme));
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_comments_are_grey_and_properties_coloured_in_both() {
        for base in [
            HighlightTheme::default_light(),
            HighlightTheme::default_dark(),
        ] {
            let t = tuned(&base);
            let text = t.style.editor_foreground;
            let property = t.style.syntax.style("property").and_then(|s| s.color);
            assert!(property.is_some());
            assert_ne!(property, text);
            assert_ne!(
                property,
                base.style.syntax.style("property").and_then(|s| s.color)
            );
        }
        let light = tuned(&HighlightTheme::default_light());
        let comment = light.style.syntax.style("comment").and_then(|s| s.color);
        assert!(
            comment.is_some_and(|c| c.s < 0.2),
            "light comment not grey: {comment:?}"
        );
    }
}
