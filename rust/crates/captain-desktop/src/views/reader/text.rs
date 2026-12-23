//! What the reader changes in a file's Markdown before it is drawn: a `<name>` that is no HTML tag
//! shows as written instead of vanishing, and a picture on the web becomes a link to it, so opening
//! a file tells nobody that it was read. Also where each heading is, for `#section` links.

use std::collections::HashMap;
use std::ops::Range;
use std::panic::AssertUnwindSafe;

use markdown::mdast::Node;
use markdown::{Constructs, ParseOptions, to_mdast};

use crate::t;
use crate::ui::meant::as_meant;

/// HTML that means something in a document. Scripts, frames and forms have no meaning here either
/// way: gpui-kit draws text, lists, tables and pictures and drops the rest.
const TAGS: &[&str] = &[
    "a",
    "abbr",
    "article",
    "aside",
    "b",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "picture",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prepared {
    pub text: String,
    /// Where in `text` each heading starts, by the name GitHub gives it in links.
    pub headings: HashMap<String, usize>,
}

/// Not for the UI thread: a long file takes a while to parse.
#[must_use]
pub fn prepare(source: &str) -> Prepared {
    let source = &as_meant(source);
    let options = ParseOptions {
        constructs: Constructs {
            frontmatter: true,
            ..Constructs::gfm()
        },
        ..ParseOptions::gfm()
    };
    // The parser panics on some lists (`1. ```⏎-`): such a file shows as the text view makes it.
    let parsed = std::panic::catch_unwind(AssertUnwindSafe(|| to_mdast(source, &options)));
    let Ok(Ok(tree)) = parsed else {
        return Prepared {
            text: source.to_owned(),
            headings: HashMap::new(),
        };
    };
    let mut found = Found::default();
    found.walk(&tree, false);
    // In the order of the text, since the tree is walked in that order.
    let mut text = String::with_capacity(source.len() + 64);
    let mut from = 0;
    for (at, new) in &found.edits {
        text.push_str(&source[from..at.start]);
        text.push_str(new);
        from = at.end;
    }
    text.push_str(&source[from..]);
    let mut headings = HashMap::new();
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut edits = found.edits.iter().peekable();
    // Up to where both texts are the same: here in the file, there in `text`.
    let (mut here, mut there) = (0, 0);
    for (name, at) in found.headings {
        while let Some((r, new)) = edits.next_if(|(r, _)| r.end <= at) {
            there += r.start - here + new.len();
            here = r.end;
        }
        let slug = slug(&name);
        let n = used.entry(slug.clone()).or_default();
        let slug = if *n == 0 { slug } else { format!("{slug}-{n}") };
        *n += 1;
        headings.insert(slug, there + at - here);
    }
    Prepared { text, headings }
}

#[derive(Default)]
struct Found {
    /// What to put in place of a part of the text.
    edits: Vec<(Range<usize>, String)>,
    headings: Vec<(String, usize)>,
}

impl Found {
    fn walk(&mut self, node: &Node, in_link: bool) {
        let at = node
            .position()
            .map(|p| p.start.offset..p.end.offset)
            .unwrap_or_default();
        match node {
            Node::Html(html) if !is_html(&html.value) => {
                self.edits.push((at.start..at.start, "\\".to_owned()));
            }
            Node::Image(image) if on_web(&image.url) => {
                self.edits
                    .push((at, link_to(&image.alt, &image.url, in_link)));
            }
            Node::Heading(_) => self.headings.push((words(node), at.start)),
            _ => {}
        }
        let in_link = in_link || matches!(node, Node::Link(_) | Node::LinkReference(_));
        for child in node.children().into_iter().flatten() {
            self.walk(child, in_link);
        }
    }
}

fn on_web(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    ["http://", "https://", "//"]
        .iter()
        .any(|s| url.starts_with(s))
}

fn is_html(html: &str) -> bool {
    let inner = html.trim_start().trim_start_matches('<');
    // `<!-- a note to the next editor -->` is not for the reader.
    if inner.starts_with('!') {
        return true;
    }
    let name = inner.trim_start_matches('/');
    let end = name
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(name.len());
    // `<a-b>` starts with a tag's name and is none.
    let ends = !name[end..].starts_with(['-', '_', ':', '.']);
    ends && TAGS.contains(&name[..end].to_ascii_lowercase().as_str())
}

/// `[🖼 words](address)`. A link holds no other link, so in one only the words stay.
fn link_to(alt: &str, url: &str, in_link: bool) -> String {
    let alt = if alt.trim().is_empty() {
        t!("图片", "image")
    } else {
        alt
    };
    let mut out = String::from("🖼 ");
    for c in alt.chars() {
        if "\\[]<>`*_~|&!".contains(c) {
            out.push('\\');
        }
        out.push(if c == '\n' { ' ' } else { c });
    }
    if in_link || url.contains(['<', '>', '\\', '\n']) {
        return out;
    }
    format!("[{out}](<{url}>)")
}

fn words(node: &Node) -> String {
    match node {
        Node::Text(t) => t.value.clone(),
        Node::InlineCode(c) => c.value.clone(),
        _ => node.children().into_iter().flatten().map(words).collect(),
    }
}

/// GitHub's name for a heading: `## 2. Set up (macOS)` is `#2-set-up-macos`.
#[must_use]
pub fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(source: &str) -> String {
        prepare(source).text
    }

    #[test]
    fn a_text_the_parser_panics_on_stays_as_it_is() {
        assert_eq!(text("1. ```\n- a"), "1. ```\n- a");
    }

    #[test]
    fn a_name_in_angle_brackets_stays_and_html_stays_html() {
        assert_eq!(text("run <id> now"), "run \\<id> now");
        assert_eq!(text("a <task-id> b"), "a \\<task-id> b");
        assert_eq!(text("a<br>b <kbd>x</kbd>"), "a<br>b <kbd>x</kbd>");
        assert_eq!(
            text("`<id>` and <https://a.b/c>"),
            "`<id>` and <https://a.b/c>"
        );
        assert_eq!(text("```\n<id>\n```"), "```\n<id>\n```");
        assert_eq!(text("<!-- note -->\n\nx"), "<!-- note -->\n\nx");
        assert_eq!(text("<script>x</script>"), "\\<script>x</script>");
    }

    #[test]
    fn a_picture_on_the_web_is_a_link_to_it() {
        assert_eq!(
            text("see ![a [b]](https://x.y/z.png) ok"),
            "see [🖼 a \\[b\\]](<https://x.y/z.png>) ok"
        );
        assert_eq!(text("![](//x.y/z.png)"), "[🖼 图片](<//x.y/z.png>)");
        assert_eq!(
            text("[![CI](https://x.y/b.svg)](https://x.y)"),
            "[🖼 CI](https://x.y)"
        );
        assert_eq!(text("![here](shots/a.png)"), "![here](shots/a.png)");
    }

    #[test]
    fn headings_are_found_by_the_name_github_gives_them() {
        let p = prepare(
            "---\nid: 1\n---\n\n<x>\n\n## 2. Set up (`macOS`)\n\na\n\n## 结果\n\n## 结果\n",
        );
        let line = |name: &str| {
            p.headings
                .get(name)
                .and_then(|at| p.text[*at..].lines().next())
        };
        assert_eq!(line("2-set-up-macos"), Some("## 2. Set up (`macOS`)"));
        assert_eq!(line("结果"), Some("## 结果"));
        assert!(p.headings["结果-1"] > p.headings["结果"]);
        assert_eq!(p.headings.len(), 3);
    }

    #[test]
    fn a_long_file_is_prepared_in_seconds() {
        let one = "## Part <n>\n\nWords with `code`, **bold** and [a link](b.md).\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n";
        let source = one.repeat(64 * 1024 / one.len());
        let began = std::time::Instant::now();
        let p = prepare(&source);
        assert!(p.text.len() > source.len());
        assert!(began.elapsed().as_secs() < 30, "{:?}", began.elapsed());
    }
}
