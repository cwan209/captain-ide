//! The grammars `language` names are compiled in (a missing gpui-kit feature leaves a file grey
//! without any error), and code is coloured differently in the dark and light themes.

use gpui_kit::HighlightStyle;
use gpui_kit::component::Rope;
use gpui_kit::component::highlighter::{
    HighlightTheme, LanguageConfig, LanguageRegistry, SyntaxHighlighter,
};

use super::tree::language;

const PATHS: &[&str] = &[
    "a.rs", "a.ts", "a.tsx", "a.js", "a.py", "a.go", "a.json", "a.toml", "a.yaml", "a.md", "a.sh",
    "a.html", "a.css", "a.sql", "a.c", "a.cpp", "a.java", "a.kt", "a.lua", "a.rb", "a.swift",
    "Makefile",
];

#[test]
fn every_named_language_has_a_grammar() {
    let registry = LanguageRegistry::singleton();
    for path in PATHS {
        let name = language(path);
        assert!(name.is_some(), "{path}: no language");
        let grammar = name.and_then(|n| registry.language(n));
        assert!(
            grammar.as_ref().is_some_and(LanguageConfig::has_grammar),
            "{path} → {name:?}: no grammar compiled in"
        );
    }
}

fn keyword_style(theme: &HighlightTheme) -> HighlightStyle {
    let code = "fn main() { let x = 1; }";
    let mut h = SyntaxHighlighter::new("rust");
    h.update(None, &Rope::from_str(code), None);
    let styles = h.styles(&(0..code.len()), theme);
    let found = styles.into_iter().find(|(r, _)| *r == (0..2));
    assert!(found.is_some(), "`fn` not highlighted on its own");
    found.map(|(_, s)| s).unwrap_or_default()
}

#[test]
fn rust_keywords_are_coloured_per_theme() {
    let dark = keyword_style(&HighlightTheme::default_dark());
    let light = keyword_style(&HighlightTheme::default_light());
    assert!(dark.color.is_some(), "dark: keyword has no colour");
    assert!(light.color.is_some(), "light: keyword has no colour");
    assert_ne!(dark.color, light.color);
}
