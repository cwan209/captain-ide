//! How a chat message's Markdown is read (Luke 12/21: "更加有表现力的 layout，能让人读起来更
//! 舒服"): Markdown as usual (lists, quotes, tables, code, images), a few inline HTML tags for
//! what Markdown cannot say (underline, highlight colours) and `> [!note]` / `[!tip]` /
//! `[!warning]` boxes. Any other tag shows as written: chat is words, and `<n>` is text (#658).
//!
//! gpui-kit's Markdown has no text-colour mark, only `<mark>`'s highlight, which also picks a
//! readable text colour; so a "colour" is a highlight from a fixed set. Red and green stay out:
//! they mean "needs you" and "success" everywhere in the app.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use gui::{extensions, image_source};

use std::borrow::Cow;
use std::fmt::Write as _;
use std::ops::Range;

use super::mention::{self, Link};
use super::refs::Known;
use super::{commands, path_links};

/// Inline tags that mean the same in the panel as they read in the terminal.
const TAGS: &[&str] = &[
    "b", "del", "em", "i", "ins", "kbd", "mark", "q", "s", "strong", "sub", "sup", "u",
];

/// Longer than any tag or address in one: each `<` of a long line must not read all of it (C23).
const MAX_TAG: usize = 4096;

/// `<mark color="…">` names, as highlighter tones readable on light and dark backgrounds.
const MARKS: &[(&str, &str)] = &[
    ("blue", "#bfdbfe"),
    ("grey", "#e5e7eb"),
    ("gray", "#e5e7eb"),
    ("purple", "#ddd6fe"),
    ("yellow", "#fde68a"),
];

/// Whether the message shows an image, which lays out again once it has loaded.
#[must_use]
pub fn has_image(text: &str) -> bool {
    text.contains("![")
}

/// The message with every `<` that does not open an allowed tag or an autolink escaped, and
/// `<mark>` colours mapped to [`MARKS`], what it names made links (`path_links`, `refs`) and
/// commands to run made shell blocks (`commands`). Code is otherwise left alone: tags are not read
/// there.
#[must_use]
pub fn sanitize(text: &str, known: &Known) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<String> = None;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    for (ix, &line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let marker: String = trimmed
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .collect();
        let opens = marker.len() >= 3
            && marker
                .chars()
                .all(|c| c == marker.chars().next().unwrap_or('`'));
        match &fence {
            Some(f)
                if opens
                    && marker.starts_with(f.as_str())
                    && trimmed[marker.len()..].trim().is_empty() =>
            {
                fence = None;
                out.push_str(line);
                continue;
            }
            Some(_) => {
                out.push_str(line);
                continue;
            }
            None if opens && line.len() - trimmed.len() <= 3 => {
                let unnamed = trimmed.trim_end() == marker;
                let first = lines.get(ix + 1).copied().unwrap_or_default();
                match commands::language(first).filter(|_| unnamed) {
                    Some(lang) => {
                        let _ = writeln!(out, "{}{lang}", line.trim_end());
                    }
                    None => out.push_str(line),
                }
                fence = Some(marker);
                continue;
            }
            None => {}
        }
        if let Some(cmd) = commands::alone(line) {
            let _ = writeln!(out, "```bash\n{cmd}\n```");
            continue;
        }
        let line = &*picture_to_click(line);
        // A chat keeps the line breaks as typed: Markdown would join two lines into one.
        let next_has_text = lines.get(ix + 1).is_some_and(|n| !n.trim().is_empty());
        match line.strip_suffix('\n') {
            Some(body) if next_has_text && !body.trim().is_empty() && !is_callout_marker(body) => {
                out.push_str(&sanitize_line(body.trim_end(), known));
                out.push_str("  \n");
            }
            _ => out.push_str(&sanitize_line(line, known)),
        }
    }
    out
}

/// A picture on this Mac alone on its line, as a link to its file: a click opens it, as it does one
/// at the end of the message (`attach::pictures`).
fn picture_to_click(line: &str) -> Cow<'_, str> {
    let picture = line.trim();
    let path = picture
        .strip_prefix("![")
        .and_then(|p| p.strip_suffix(')'))
        .and_then(|p| p.split_once("]("))
        .map(|(_, path)| path)
        .filter(|p| {
            (p.starts_with('/') || p.starts_with("~/")) && !p.contains(['(', ')', ' ', '"'])
        });
    path.map_or(Cow::Borrowed(line), |path| {
        Cow::Owned(line.replacen(picture, &format!("[{picture}]({path})"), 1))
    })
}

/// `> [!tip]` must stay alone on its line to open a callout.
fn is_callout_marker(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('>') && t[1..].trim_start().starts_with("[!") && t.ends_with(']')
}

fn sanitize_line(line: &str, known: &Known) -> String {
    let mut written = String::with_capacity(line.len());
    let out = &mut written;
    let links = path_links::Line::new(line, known);
    let mut from = 0;
    for l in titled(line, known) {
        sanitize_part(line, from..l.range.start, &links, out);
        // Titles are words: `<b>` or a backtick in one is not Markdown (Mac mini 12/22).
        out.push('[');
        for c in l.label.chars() {
            if "\\[]<`*~".contains(c) {
                out.push('\\');
            }
            out.push(c);
        }
        let _ = write!(out, "]({})", l.url);
        from = l.range.end;
    }
    sanitize_part(line, from..line.len(), &links, out);
    crate::ui::marks::keep_names(&known.with_states(&written))
}

/// The links on the line that name a task by its title, outside code.
fn titled<'a>(line: &'a str, known: &Known) -> Vec<Link<'a>> {
    let mut links = mention::links(line);
    links.retain(|l| {
        known.is_title(l.url, &l.label) && {
            let code = crate::ui::marks::code_spans(line);
            !code
                .iter()
                .any(|c| c.start < l.range.start && c.end >= l.range.end)
        }
    });
    links
}

fn sanitize_part(line: &str, part: Range<usize>, links: &path_links::Line<'_>, out: &mut String) {
    let to = part.end;
    let mut rest = &line[part];
    let at = |rest: &str| to - rest.len();
    while let Some(ix) = rest.find(['`', '<']) {
        // Escaped already, as Captain writes a title it copied: a second backslash would show.
        let slashes = rest[..ix].len() - rest[..ix].trim_end_matches('\\').len();
        if slashes % 2 == 1 {
            links.prose(at(rest), &rest[..=ix], out);
            rest = &rest[ix + 1..];
            continue;
        }
        links.prose(at(rest), &rest[..ix], out);
        rest = &rest[ix..];
        if rest.starts_with('`') {
            let ticks = rest.len() - rest.trim_start_matches('`').len();
            let after = &rest[ticks..];
            let close = "`".repeat(ticks);
            // An unclosed run is plain backticks.
            let end = after
                .find(close.as_str())
                .map_or(ticks, |e| ticks + e + ticks);
            links.code(at(rest), &rest[..end], out);
            rest = &rest[end..];
            continue;
        }
        if let Some((dest, e)) = destination(&line[..at(rest)], rest) {
            out.push_str(&dest);
            rest = &rest[e..];
            continue;
        }
        let end = rest.bytes().take(MAX_TAG).position(|b| b == b'>');
        let end = end.map(|e| e + 1);
        if let Some((tag, e)) = end.and_then(|e| allowed(&rest[..e]).map(|t| (t, e))) {
            out.push_str(&tag);
            rest = &rest[e..];
        } else {
            out.push_str("\\<");
            rest = &rest[1..];
        }
    }
    links.prose(at(rest), rest, out);
}

/// The `<a b.md>` of `[words](<a b.md>)`, which is how Markdown writes a path with spaces, as a
/// destination without the brackets, and its length as written: a `<` must never get to the parser.
fn destination(before: &str, rest: &str) -> Option<(String, usize)> {
    let words = before.strip_suffix("](")?;
    if words.ends_with('\\') || !words.contains('[') {
        return None;
    }
    let inner = rest.strip_prefix('<')?;
    let end = inner.bytes().take(MAX_TAG).position(|b| b == b'>')?;
    let (dest, after) = (&inner[..end], &inner[end + 1..]);
    if dest.is_empty() || dest.contains('<') || !after.starts_with([')', ' ']) {
        return None;
    }
    let mut out = String::with_capacity(dest.len());
    for c in dest.chars() {
        if c.is_ascii_whitespace() || c.is_ascii_control() || "()\\`*_".contains(c) {
            let _ = write!(out, "%{:02X}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    Some((out, end + 2))
}

/// The tag as it goes to the parser, if it may: `<u>`, `</u>`, `<mark color="blue">`, an
/// autolink such as `<https://…>`.
fn allowed(tag: &str) -> Option<String> {
    let inner = tag.strip_prefix('<')?.strip_suffix('>')?;
    if is_autolink(inner) {
        return Some(tag.to_owned());
    }
    let (closing, body) = match inner.strip_prefix('/') {
        Some(b) => (true, b),
        None => (false, inner),
    };
    let name_len = body.chars().take_while(char::is_ascii_alphanumeric).count();
    let name = body[..name_len].to_ascii_lowercase();
    let attrs = body[name_len..].trim();
    if !TAGS.contains(&name.as_str()) {
        return None;
    }
    if closing || attrs.is_empty() {
        return Some(format!("<{}{name}>", if closing { "/" } else { "" }));
    }
    // Only `<mark color="name">`; any other attribute is not ours to pass on.
    let color = attrs
        .strip_prefix("color=")?
        .trim_matches(|c| c == '"' || c == '\'')
        .to_ascii_lowercase();
    if name != "mark" {
        return None;
    }
    let hex = MARKS.iter().find(|(n, _)| *n == color).map(|(_, h)| *h)?;
    Some(format!("<mark color=\"{hex}\">"))
}

fn is_autolink(inner: &str) -> bool {
    if inner.is_empty() || inner.contains(char::is_whitespace) {
        return false;
    }
    if let Some((scheme, _)) = inner.split_once(':') {
        let ok = (2..=32).contains(&scheme.len())
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
        if ok {
            return true;
        }
    }
    inner
        .split_once('@')
        .is_some_and(|(a, d)| !a.is_empty() && d.contains('.'))
}

/// The parts that need a window: GPUI builds on macOS (or Linux with the cfg) only.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod gui {
    use std::path::PathBuf;

    use gpui_kit::base::MarkdownExtensions;
    use gpui_kit::component::v_flex;
    use gpui_kit::prelude::*;
    use gpui_kit::{App, Div, FontWeight, ImageSource, Resource, SharedUri, div};

    use crate::t;
    use crate::ui::tone::Tone;

    /// The Markdown setup every chat message renders with.
    #[must_use]
    pub fn extensions() -> MarkdownExtensions {
        MarkdownExtensions::default()
            .block_surface("note", |_, cx| callout(Callout::Note, cx))
            .block_surface("tip", |_, cx| callout(Callout::Tip, cx))
            .block_surface("warning", |_, cx| callout(Callout::Warning, cx))
    }

    #[derive(Clone, Copy)]
    enum Callout {
        Note,
        Tip,
        Warning,
    }

    fn callout(kind: Callout, cx: &App) -> Div {
        let (title, tone) = match kind {
            Callout::Note => (t!("ℹ️ 说明", "ℹ️ Note"), Tone::Series(0)),
            Callout::Tip => (t!("💡 提示", "💡 Tip"), Tone::Series(2)),
            Callout::Warning => (t!("⚠️ 注意", "⚠️ Warning"), Tone::Caution),
        };
        let c = tone.hsla(cx);
        v_flex()
            .w_full()
            .px_3()
            .py_2()
            .rounded_md()
            .border_l_4()
            .border_color(c)
            .bg(c.opacity(0.1))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(c)
                    .child(title),
            )
    }

    /// Where an image in a message is read from: a local path (Captain's screenshots) as a file,
    /// anything else as the URI it is.
    #[must_use]
    pub fn image_source(uri: &SharedUri) -> ImageSource {
        let s = uri.as_ref();
        let path = s
            .strip_prefix("file://")
            .map(PathBuf::from)
            .or_else(|| s.starts_with('/').then(|| PathBuf::from(s)))
            .or_else(|| {
                s.strip_prefix("~/")
                    .and_then(|rest| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(rest)))
            });
        match path {
            Some(p) => ImageSource::Resource(Resource::Path(p.into())),
            None => ImageSource::Resource(Resource::Uri(uri.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sanitize(text: &str) -> String {
        super::sanitize(text, &Known::default())
    }

    #[test]
    fn a_python_name_keeps_its_underscores() {
        assert_eq!(sanitize("see __main__ here"), r"see \_\_main\_\_ here");
        // A file is a link; its address reads the escapes away again.
        assert_eq!(
            sanitize("see __main__.py"),
            r"see [\_\_main\_\_.py](\_\_main\_\_.py)"
        );
        assert_eq!(sanitize("`__init__`, **b**"), "`__init__`, **b**");
        assert_eq!(sanitize("<https://a.b/__x__/c>"), "<https://a.b/__x__/c>");
        assert_eq!(sanitize("a __two words__ b"), "a __two words__ b");
    }

    #[test]
    fn a_destination_in_angle_brackets_is_a_link() {
        assert_eq!(
            sanitize("见 [第二轮](</a b/第二轮 (1).md>)。"),
            "见 [第二轮](/a%20b/第二轮%20%281%29.md)。"
        );
        assert_eq!(sanitize("[a](<a.md> \"t\")"), "[a](a.md \"t\")");
        assert_eq!(sanitize("[a](<https://x.y/%20>)"), "[a](https://x.y/%20)");
        // No link before it: a tag is text, as everywhere.
        assert_eq!(sanitize("f](<img src=x>)"), "f](\\<img src=x>)");
        assert_eq!(sanitize("[a](<b"), "[a](\\<b");
    }

    #[test]
    fn allowed_tags_pass_and_everything_else_shows_as_written() {
        assert_eq!(sanitize("a <u>b</u> <B>c</B>"), "a <u>b</u> <b>c</b>");
        assert_eq!(sanitize("<n> 个任务"), "\\<n> 个任务");
        assert_eq!(sanitize("x < y > z"), "x \\< y > z");
        assert_eq!(
            sanitize("<img src=x onerror=y> <script>"),
            "\\<img src=x onerror=y> \\<script>"
        );
        assert_eq!(
            sanitize("<u onclick=\"x\">a</u>"),
            "\\<u onclick=\"x\">a</u>"
        );
        assert_eq!(sanitize("see <https://a.b/c>"), "see <https://a.b/c>");
    }

    #[test]
    fn a_title_in_a_task_link_is_words() {
        let tasks = [("t_0a1b2c3d", "Fix <b>x</b> and `y")];
        let known = Known::new(tasks.into_iter());
        let link = "[Fix <b>x</b> and `y](captain://task/t_0a1b2c3d)";
        assert_eq!(
            super::sanitize(&format!("see {link} or `z`"), &known),
            "see [Fix \\<b>x\\</b> and \\`y](captain://task/t_0a1b2c3d) or `z`"
        );
        let known = Known::new([("t_0a1b2c3d", "a <i>")].into_iter());
        let code = "`[a <i>](captain://task/t_0a1b2c3d)`";
        assert_eq!(super::sanitize(code, &known), code);
        // Captain copied it with its escapes.
        assert_eq!(sanitize(r"Fix \<b> and \`y"), r"Fix \<b> and \`y");
    }

    #[test]
    fn mark_colours_map_to_the_set_and_red_or_green_do_not_pass() {
        assert_eq!(
            sanitize("<mark color=\"blue\">x</mark>"),
            "<mark color=\"#bfdbfe\">x</mark>"
        );
        assert_eq!(sanitize("<mark>x</mark>"), "<mark>x</mark>");
        assert_eq!(
            sanitize("<mark color=\"red\">x</mark>"),
            "\\<mark color=\"red\">x</mark>"
        );
        assert_eq!(
            sanitize("<mark color='#00ff00'>x</mark>"),
            "\\<mark color='#00ff00'>x</mark>"
        );
    }

    #[test]
    fn line_breaks_stay_but_callout_markers_stay_alone() {
        assert_eq!(sanitize("一\n二\n\n三"), "一  \n二\n\n三");
        assert_eq!(sanitize("> [!tip]\n> 好"), "> [!tip]\n> 好");
    }

    #[test]
    fn a_picture_alone_on_its_line_is_a_link_to_its_file() {
        assert_eq!(
            sanitize("a\n![x](/t/x.png)\nb"),
            "a  \n[![x](/t/x.png)](/t/x.png)  \nb"
        );
        for as_it_was in ["![x](https://a.b/x.png)", "see ![x](/t/x.png)"] {
            assert_eq!(sanitize(as_it_was), as_it_was);
        }
    }

    #[test]
    fn code_is_left_as_written() {
        assert_eq!(sanitize("run `a <b> c` now"), "run `a <b> c` now");
        assert_eq!(sanitize("``x`<y>`` <q>"), "``x`<y>`` <q>");
        let fenced = "```html\n<div>\n```\n\n<div>";
        assert_eq!(sanitize(fenced), "```html\n<div>\n```\n\n\\<div>");
        assert_eq!(sanitize("a ` <x>"), "a ` \\<x>");
    }

    #[cfg(any(target_os = "macos", captain_desktop_linux))]
    #[test]
    fn local_images_load_from_disk_and_urls_stay_urls() {
        use gpui_kit::{ImageSource, Resource, SharedUri};
        let path = |s: &str| match image_source(&SharedUri::from(s.to_owned())) {
            ImageSource::Resource(Resource::Path(p)) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        };
        assert_eq!(path("/tmp/a.png").as_deref(), Some("/tmp/a.png"));
        assert_eq!(path("file:///tmp/a.png").as_deref(), Some("/tmp/a.png"));
        assert_eq!(path("https://example.com/a.png"), None);
    }

    #[test]
    fn a_line_of_a_hundred_thousand_characters_is_read_at_once() {
        let mut known = Known::new([("t_0123456789abcdef", "修好登录页")].into_iter());
        known.read_addresses("https://github.com/o/r/pull/12");
        // Data, folders, names, addresses, open tags, underscores: each had its own way to be slow.
        for unit in [
            "字",
            "aGk/",
            "a/b/c-d",
            "修好登录页",
            "#12 ",
            "a.rs ",
            "https://a.b/c,",
            "<a",
            "x/__y__/",
        ] {
            let line = unit.repeat(100_000 / unit.chars().count());
            let began = std::time::Instant::now();
            let shown = super::sanitize(&line, &known);
            let took = began.elapsed();
            assert!(shown.len() >= line.len(), "{unit}");
            // Far from what a busy machine needs (30 s for all of them, 12/24).
            assert!(took.as_secs() < 60, "{unit}: {took:?}");
        }
    }
}
