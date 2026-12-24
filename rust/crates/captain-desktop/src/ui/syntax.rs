//! Code colours (code tab, diffs): gpui-kit's default palettes with fixes from the Mac mini
//! check (12/21). Light comments were bright blue, louder than keywords; YAML keys and CSS
//! properties (`property`) were near the text colour, so they looked uncoloured in both themes.
//! And one from 12/22: a changed word sits on a green or red fill, where gpui-kit's literals were
//! hard to read (`true` at 3.2:1 in dark) or misleading (red on the green of an added line).
//! And from 12/24 (Luke: no colours for variables and functions): variables had none, functions
//! nearly the keywords' colour, so a Go file read as text with a few blue words.

use std::sync::Arc;

use gpui_kit::App;
use gpui_kit::component::Theme;
use gpui_kit::component::highlighter::{HighlightTheme, ThemeStyle};

fn colour(hex: &str) -> Option<ThemeStyle> {
    serde_json::from_value(serde_json::json!({ "color": hex })).ok()
}

/// `theme` with a readable colour of its own for each kind of word, for its light or dark mode.
#[must_use]
pub fn tuned(theme: &HighlightTheme) -> HighlightTheme {
    let mut t = theme.clone();
    let syntax = &mut t.style.syntax;
    if theme.appearance.is_dark() {
        let literal = colour("#F2CC60");
        syntax.boolean = literal;
        syntax.constant = literal;
        syntax.number = literal;
        syntax.keyword = colour("#A5C6FA");
        syntax.property = colour("#7FD6C3");
        syntax.function = colour("#FFB48A");
        syntax.type_ = colour("#D9B8FF");
        syntax.variable = colour("#8FE1F5");
        syntax.attribute = colour("#A9CBFF");
        syntax.comment = colour("#B9B9B9");
    } else {
        syntax.comment = colour("#4A535E");
        let literal = colour("#8A3A00");
        syntax.boolean = literal;
        syntax.constant = literal;
        syntax.number = colour("#0329CC");
        syntax.keyword = colour("#0329CC");
        syntax.string = colour("#035706");
        // Red by default, on an added line's green too.
        syntax.string_special = syntax.string;
        syntax.property = colour("#0A5263");
        syntax.function = colour("#8A1276");
        syntax.type_ = colour("#5B2FA8");
        syntax.variable = colour("#1D4C8C");
        syntax.attribute = colour("#6B4A00");
    }
    syntax.comment_doc = syntax.comment;
    syntax.constructor = syntax.type_;
    syntax.tag = syntax.keyword;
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
    use gpui_kit::component::ThemeMode;
    use gpui_kit::{Hsla, Rgba, TestAppContext};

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

    /// Functions were a shade off the keywords' colour, variables the text's own (12/24).
    #[test]
    fn each_kind_of_word_has_its_own_colour() {
        for base in [
            HighlightTheme::default_light(),
            HighlightTheme::default_dark(),
        ] {
            let t = tuned(&base);
            let of = |name| t.style.syntax.style(name).and_then(|s| s.color);
            let kinds = [
                "keyword", "function", "type", "variable", "property", "string", "constant",
                "comment",
            ];
            for (i, a) in kinds.iter().enumerate() {
                assert!(of(a).is_some(), "{a} has no colour");
                for b in &kinds[i + 1..] {
                    let (Some(x), Some(y)) = (of(a).map(Rgba::from), of(b).map(Rgba::from)) else {
                        continue;
                    };
                    let apart = (x.r - y.r).abs() + (x.g - y.g).abs() + (x.b - y.b).abs();
                    assert!(apart > 0.2, "{a} and {b} look alike: {apart:.2}");
                }
            }
        }
    }

    /// WCAG contrast of two opaque colours.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let light = |c: Hsla| {
            let c = Rgba::from(c);
            let lin = |v: f32| {
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b) + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[gpui_kit::test]
    fn a_changed_word_is_readable_on_its_fill(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::component::init(cx);
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, None, cx);
                tune(cx);
                let theme = Theme::global(cx);
                // gpui-kit's diff: the line at 12% of the side's colour, the changed word at 30%.
                for side in [theme.danger, theme.success] {
                    let line = theme.background.blend(side.opacity(0.12));
                    let fill = line.blend(side.opacity(0.3));
                    for name in [
                        "boolean",
                        "constant",
                        "number",
                        "string",
                        "string.special",
                        "keyword",
                        "property",
                        "function",
                        "type",
                        "variable",
                        "attribute",
                        "constructor",
                        "comment",
                        "tag",
                    ] {
                        let c = theme.highlight_theme.style.syntax.style(name);
                        let c = c.and_then(|s| s.color).unwrap_or(theme.foreground);
                        let got = contrast(c, fill);
                        // Comments stay quieter than the code around them.
                        let least = if name == "comment" { 4.0 } else { 4.5 };
                        assert!(got >= least, "{mode:?} {name} on {side:?}: {got:.2}");
                    }
                }
            }
        });
    }
}
