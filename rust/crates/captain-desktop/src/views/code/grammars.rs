//! Languages gpui-kit has no grammar feature for (Terraform, Dockerfile, XML) or no colours for
//! (GraphQL: the feature brings the grammar with an empty query), words
//! other grammars leave without a colour, and the languages of a parsed diff: gpui-kit only knows
//! its own from a path, [`language`] knows these too.

use std::sync::Once;

use gpui_kit::component::diff::DiffFile;
use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};

use super::tree::language;

const GRAPHQL_HIGHLIGHTS: &str = include_str!("queries/graphql.scm");
const HCL_HIGHLIGHTS: &str = include_str!("queries/hcl.scm");

/// Adds the grammars once per process; later calls cost nothing.
pub fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let add = |name: &'static str, grammar, highlights| {
            let config = LanguageConfig::new(name, grammar, vec![], highlights, "", "");
            LanguageRegistry::singleton().register(name, &config);
        };
        let registry = LanguageRegistry::singleton();
        if let Some(mut graphql) = registry.language("graphql") {
            graphql.highlights = GRAPHQL_HIGHLIGHTS.into();
            registry.register("graphql", &graphql);
        }
        if let Some(mut proto) = registry.language("proto") {
            // Left out of gpui-kit's keyword list.
            let more = "[\"optional\" \"required\" \"stream\"] @keyword";
            proto.highlights = format!("{}\n{more}\n", proto.highlights).into();
            registry.register("proto", &proto);
        }
        if let Some(mut rust) = registry.language("rust") {
            // It names parameters only: every other variable was plain text. Last, so that what a
            // word is known to be (a function, a constant) still wins.
            rust.highlights = format!("{}\n(identifier) @variable\n", rust.highlights).into();
            registry.register("rust", &rust);
        }
        if let Some(mut js) = registry.language("javascript") {
            // With them, a name declared in the same scope loses its colour.
            js.locals = "".into();
            registry.register("javascript", &js);
        }
        add("hcl", tree_sitter_hcl::LANGUAGE.into(), HCL_HIGHLIGHTS);
        add(
            "dockerfile",
            tree_sitter_containerfile::LANGUAGE.into(),
            tree_sitter_containerfile::HIGHLIGHTS_QUERY,
        );
        add(
            "xml",
            tree_sitter_xml::LANGUAGE_XML.into(),
            tree_sitter_xml::XML_HIGHLIGHT_QUERY,
        );
    });
}

/// `files` with the language [`language`] names for each path, so diffs and file text agree.
#[must_use]
pub fn with_languages(files: Vec<DiffFile>) -> Vec<DiffFile> {
    register();
    files
        .into_iter()
        .map(|f| match language(f.path()) {
            Some(l) => f.with_language(l),
            None => f,
        })
        .collect()
}
