//! The grammars `language` names are compiled in (a missing gpui-kit feature leaves a file grey
//! without any error), and code is coloured differently in the dark and light themes.

use gpui_kit::component::Rope;
use gpui_kit::component::diff::DiffFile;
use gpui_kit::component::highlighter::{
    HighlightTheme, LanguageConfig, LanguageRegistry, SyntaxHighlighter,
};
use gpui_kit::{HighlightStyle, Hsla};

use super::grammars::{register, with_languages};
use super::tree::language;
use crate::ui::syntax::tuned;

const PATHS: &[&str] = &[
    "a.rs",
    "a.ts",
    "a.tsx",
    "a.js",
    "a.py",
    "a.go",
    "a.json",
    "a.toml",
    "a.yaml",
    "a.md",
    "a.sh",
    "a.html",
    "a.css",
    "a.sql",
    "a.c",
    "a.cpp",
    "a.java",
    "a.kt",
    "a.lua",
    "a.rb",
    "a.swift",
    "Makefile",
    "main.tf",
    "prod.tfvars",
    "a.hcl",
    "Dockerfile",
    "Dockerfile.dev",
    "Containerfile",
    "a.proto",
    "a.graphql",
    "pom.xml",
];

#[test]
fn every_named_language_has_a_grammar() {
    register();
    let registry = LanguageRegistry::singleton();
    for path in PATHS {
        let name = language(path);
        assert!(name.is_some(), "{path}: no language");
        let grammar = name.and_then(|n| registry.language(n));
        assert!(
            grammar.as_ref().is_some_and(LanguageConfig::has_grammar),
            "{path} → {name:?}: no grammar compiled in"
        );
        // A grammar with an empty query is as grey as none (GraphQL, Mac mini 12/22).
        assert!(
            grammar.is_some_and(|g| !g.highlights.trim().is_empty()),
            "{path} → {name:?}: no highlight query"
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

/// The colour of each piece of `code`, as the app draws it.
fn colours(language: &str, code: &str) -> Vec<(String, Option<Hsla>)> {
    register();
    let theme = tuned(&HighlightTheme::default_dark());
    let mut h = SyntaxHighlighter::new(language);
    h.update(None, &Rope::from_str(code), None);
    h.styles(&(0..code.len()), &theme)
        .into_iter()
        .filter_map(|(r, s)| Some((code.get(r)?.to_owned(), s.color)))
        .collect()
}

/// Luke 12/24: functions and variables had no colours of their own.
#[test]
fn functions_types_and_variables_are_coloured() {
    let theme = tuned(&HighlightTheme::default_dark());
    let kind = |name: &str| theme.style.syntax.style(name).and_then(|s| s.color);
    let go = "func Total(ctx Context, rows []Row) int {\n\tsum := 0\n\tfor _, row := range rows {\n\t\tsum += parse(row.Cost)\n\t}\n\treturn sum\n}\n";
    // Hunks as a diff shows them: from the end of an import list into a `var (` that goes on, and
    // from inside a function to past its end.
    let head = "\t\"example.com/shop/errs\"\n)\n\nconst missing = \"NOT FOUND\"\n\nvar (\n\terrEmpty = errs.New(\"no rows\")\n";
    let hunk = "\t\tif len(row.Error) > 0 {\n\t\t\tcode := log.Str(\"code\", row.Code)\n\t\t\tif code == missing {\n\t\t\t\tsave(ctx, code)\n\t\t\t}\n\t\t\tcontinue\n\t\t}\n\n\t\trows = append(rows, row)\n\t}\n\treturn rows\n}\n";
    let rust = "fn total(rows: &[Row]) -> u32 {\n    let sum = parse(rows);\n    sum\n}\n";
    let ts = "function total(rows: Row[]) {\n  const sum = parse(rows);\n  return sum;\n}\n";
    let py = "def total(rows):\n    sum = parse(rows)\n    return sum\n";
    let java =
        "class A {\n  int total(Row rows) {\n    int sum = parse(rows);\n    return sum;\n  }\n}\n";
    let kt = "fun total(rows: Row): Int {\n    val sum = parse(rows)\n    return sum\n}\n";
    let mut wrong = Vec::new();
    for (language, code, function, variable, type_) in [
        ("go", go, "parse", "sum", Some("Row")),
        ("go", head, "New", "errEmpty", None),
        ("go", hunk, "save", "code", None),
        ("rust", rust, "parse", "sum", Some("Row")),
        ("typescript", ts, "parse", "sum", Some("Row")),
        (
            "javascript",
            &ts.replace(": Row[]", ""),
            "parse",
            "sum",
            None,
        ),
        ("python", py, "parse", "sum", None),
        ("java", java, "parse", "sum", Some("Row")),
        ("kotlin", kt, "parse", "sum", Some("Row")),
    ] {
        let got = colours(language, code);
        let wanted = [
            (Some(function), "function"),
            (Some(variable), "variable"),
            (type_, "type"),
        ];
        for (word, name) in wanted {
            let Some(word) = word else { continue };
            let of: Vec<_> = got.iter().filter(|(w, _)| w == word).collect();
            if of.is_empty() || of.iter().any(|(_, c)| *c != kind(name)) {
                wrong.push(format!(
                    "{language}: {word} is not coloured as a {name}: {got:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Pieces of `code` that get a colour of their own.
fn coloured<'a>(language: &str, code: &'a str) -> Vec<&'a str> {
    register();
    let theme = HighlightTheme::default_dark();
    let mut h = SyntaxHighlighter::new(language);
    h.update(None, &Rope::from_str(code), None);
    h.styles(&(0..code.len()), &*theme)
        .into_iter()
        .filter(|(_, s)| s.color.is_some())
        .filter_map(|(r, _)| code.get(r))
        .collect()
}

#[test]
fn terraform_is_coloured_whole_and_as_a_diff_shows_it() {
    let whole = "# note\nresource \"demo_flag\" \"a\" {\n  name = \"x-${var.env}\"\n  on   = true\n  n    = max(1, 2)\n}\n";
    let got = coloured("hcl", whole);
    for want in ["# note", "resource", "name", "true", "max", "1"] {
        assert!(got.contains(&want), "{want:?} not coloured: {got:?}");
    }
    // A hunk starts in the middle of a block and may close ones it never opened.
    let hunk = "  stages = {\n    test = { on = false }\n    live = {\n      on = true\n      rule = {\n        value = 3\n      }\n    }\n  }\n}\n\nresource \"demo_flag\" \"b\" {\n  stages = {\n    test = { on = false }\n";
    let got = coloured("hcl", hunk);
    for want in ["stages", "live", "false", "true", "rule", "value", "3"] {
        assert!(got.contains(&want), "{want:?} not coloured: {got:?}");
    }
}

#[test]
fn dockerfiles_and_xml_are_coloured() {
    let got = coloured("dockerfile", "FROM alpine:3\nRUN echo hi\n");
    assert!(got.contains(&"FROM") && got.contains(&"RUN"), "{got:?}");
    let got = coloured("xml", "<a b=\"c\"><!-- d --></a>");
    assert!(got.contains(&"a") && got.contains(&"b"), "{got:?}");
}

#[test]
fn graphql_is_coloured() {
    let got = coloured(
        "graphql",
        "# note\ntype Flag implements Node {\n  id: ID!\n  on(env: String = \"live\", n: Int = 3): Boolean @old\n}\n",
    );
    for want in [
        "# note", "type", "Flag", "id", "ID", "env", "\"live\"", "3", "Boolean",
    ] {
        assert!(got.contains(&want), "{want:?} not coloured: {got:?}");
    }
    let got = coloured("graphql", "query Get { flag(id: 1, on: true) { name } }");
    for want in ["query", "Get", "flag", "true", "name"] {
        assert!(got.contains(&want), "{want:?} not coloured: {got:?}");
    }
}

#[test]
fn proto_field_labels_are_keywords() {
    let got = coloured("proto", "message A {\n  optional string b = 1;\n}\n");
    assert!(
        got.contains(&"message") && got.contains(&"optional"),
        "{got:?}"
    );
}

#[test]
fn a_diff_takes_its_language_from_our_list() {
    for (path, want) in [("infra/main.tf", "hcl"), ("Dockerfile.dev", "dockerfile")] {
        let patch = format!(
            "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n"
        );
        let files = DiffFile::parse(&patch).map(with_languages);
        let got = files.ok().and_then(|f| f.first().map(DiffFile::language));
        assert_eq!(got.as_deref(), Some(want), "{path}");
    }
}
