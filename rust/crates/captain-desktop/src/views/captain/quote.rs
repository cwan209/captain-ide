//! 引用: an earlier message quoted above the one being written (Luke 12/22). It goes to Captain as
//! a Markdown quote on top, `> Captain: <its first line>`, the look an answered question has (#878),
//! so it reads the same in the chat and in Captain's terminal.

use std::sync::Arc;

use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, SharedString, TestSupportExt as _, Window, div};

use super::attach;
use super::chat::{Line, Who};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Longest quoted line, in characters that show: enough for Captain to know which message it is.
const MAX_CHARS: usize = 160;

/// A quote this long says which message it is.
const ENOUGH_CHARS: usize = 24;

/// How far back a cut goes to keep a word whole.
const WORD_CHARS: usize = 20;

/// Who said it, as Captain reads it: "You" there would be Captain itself. Every language's, for a
/// message can come back to the box after a switch. The last is the product's old name.
const NAMES: [&str; 4] = ["Quoll", "我", "Me", "Captain"]; // lang: as-is

/// Quotes this message in the input box.
pub type OnQuote = Arc<dyn Fn(&Line, &mut Window, &mut App)>;

/// The message's quote as it is sent; `None` when nothing in it can be quoted.
#[must_use]
pub fn quote(line: &Line) -> Option<String> {
    let name = match line.who {
        Who::Captain => NAMES[0],
        Who::You => t!("我", "Me"),
    };
    excerpt(&line.text).map(|e| format!("> {name}: {e}"))
}

/// The first line that says something, its links whole; with the next ones when it is only a few
/// words, for "Two things:" does not say which message it is.
fn excerpt(text: &str) -> Option<String> {
    let (words, images) = attach::pictures(text);
    let said = |l: &&str| !l.is_empty() && !l.starts_with("```");
    let lines: Vec<&str> = words.lines().map(str::trim).filter(said).collect();
    // A reply's own quote is what it answers, not what it says.
    let at = lines.iter().position(|l| !l.starts_with('>')).unwrap_or(0);
    let mut start = String::new();
    let mut used = at;
    for line in lines.iter().skip(at).map(|l| clean(l)) {
        if plain(&start).chars().count() >= ENOUGH_CHARS {
            break;
        }
        if !start.is_empty() && !line.is_empty() {
            start.push(' ');
        }
        start.push_str(&line);
        used += 1;
    }
    if start.is_empty() {
        return images.first().map(|i| format!("🖼 {}", i.name));
    }
    let end = cut_at(&start);
    let mut out = start[..end].trim_end().to_owned();
    if end < start.len() || lines.len() > used || !images.is_empty() {
        for mark in ["`", "**"] {
            if out.matches(mark).count() % 2 == 1 {
                out.push_str(mark);
            }
        }
        out.push('…');
    }
    Some(out)
}

/// A line without the marks that make it a heading, a quote or a list item.
fn clean(line: &str) -> String {
    let line = line.trim_start_matches(['#', '>', ' ']);
    if let Some(row) = line.strip_prefix('|') {
        return cells(row);
    }
    let bullet = ["- ", "* ", "+ "].iter().find_map(|b| line.strip_prefix(b));
    // A link to an image, not the image again.
    bullet.unwrap_or(line).replace("![", "[")
}

/// A table's row as words; the line under its header has none.
fn cells(row: &str) -> String {
    let cells = row.trim_end_matches('|').split('|').map(str::trim);
    let said = |c: &&str| !c.trim_matches(['-', ':']).is_empty();
    cells.filter(said).collect::<Vec<_>>().join(" · ")
}

/// Where to cut the line: after [`MAX_CHARS`], before the word or after the link that is there.
fn cut_at(line: &str) -> usize {
    let Some(end) = shown_end(line) else {
        return line.len();
    };
    let word = line[..end]
        .char_indices()
        .rev()
        .take(WORD_CHARS)
        .find(|(_, c)| c.is_whitespace())
        .map_or(end, |(i, _)| i);
    let Some(open) = line[..end].rfind('[') else {
        return word;
    };
    let tail = &line[open..];
    let close = tail
        .find("](")
        .filter(|mid| tail.find(']') == Some(*mid))
        .and_then(|mid| tail[mid..].find(')').map(|e| open + mid + e + 1));
    // The word may be one of the link's.
    close.filter(|c| *c > word).unwrap_or(word)
}

/// Where the characters after the first [`MAX_CHARS`] start, a link's address not counted: nobody
/// sees it, and it is longer than most sentences.
fn shown_end(line: &str) -> Option<usize> {
    let (mut at, mut shown) = (0, 0);
    while let Some(c) = line[at..].chars().next() {
        if shown == MAX_CHARS {
            return Some(at);
        }
        let to = line[at..].starts_with("](").then(|| line[at..].find(')'));
        at += to.flatten().map_or(c.len_utf8(), |e| e + 1);
        shown += 1;
    }
    None
}

/// The message with its quote on top.
#[must_use]
pub fn message(quote: Option<&str>, message: &str) -> String {
    quote.map_or_else(|| message.to_owned(), |q| format!("{q}\n\n{message}"))
}

/// The reverse of [`message`]. A quote the person typed themselves stays their words.
#[must_use]
pub fn split(message: &str) -> (Option<&str>, &str) {
    let ours = |q: &str| {
        !q.contains('\n')
            && q.strip_prefix("> ")
                .and_then(|q| q.split_once(": "))
                .is_some_and(|(name, _)| NAMES.contains(&name))
    };
    match message.split_once("\n\n") {
        Some((q, rest)) if ours(q) => (Some(q), rest),
        _ => (None, message),
    }
}

/// The quote as shown above the box: no Markdown marks, a link by its text.
fn plain(quote: &str) -> String {
    let mut rest = quote.strip_prefix("> ").unwrap_or(quote);
    let mut out = String::new();
    while let Some((before, link)) = rest.split_once('[') {
        out.push_str(before);
        let whole = link
            .split_once("](")
            .filter(|(text, _)| !text.contains(['[', ']']))
            .and_then(|(text, to)| to.split_once(')').map(|(_, after)| (text, after)));
        if let Some((text, after)) = whole {
            out.push_str(text);
            rest = after;
        } else {
            out.push('[');
            rest = link;
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

/// The quote waiting above the input box.
#[derive(Debug, Default)]
pub struct QuoteBar {
    quote: Option<String>,
}

impl QuoteBar {
    /// `text` with the quote on top, which leaves the box with it.
    pub fn take(&mut self, text: &str, cx: &mut Context<Self>) -> String {
        cx.notify();
        message(self.quote.take().as_deref(), text)
    }

    /// `text` with the quote on top, as it would be sent now.
    #[must_use]
    pub fn message(&self, text: &str) -> String {
        message(self.quote.as_deref(), text)
    }

    /// A message back in the box: its quote returns here, the rest to the caller. With another
    /// quote here already, which belongs to what was written since, it stays in the words.
    pub fn put_back<'a>(&mut self, message: &'a str, cx: &mut Context<Self>) -> &'a str {
        let (quote, rest) = split(message);
        if let Some(q) = quote {
            if self.quote.as_deref().is_some_and(|here| here != q) {
                return message;
            }
            self.quote = Some(q.to_owned());
            cx.notify();
        }
        rest
    }
}

/// Puts a message's quote above the box and the cursor in it.
#[must_use]
pub fn on_quote(bar: &Entity<QuoteBar>, input: &Entity<TextareaState>) -> OnQuote {
    let (bar, input) = (bar.clone(), input.clone());
    Arc::new(move |line, window, cx| {
        let quote = quote(line);
        bar.update(cx, |b, cx| {
            b.quote = quote;
            cx.notify();
        });
        input.update(cx, |s, cx| s.focus(window, cx));
    })
}

/// 引用 beside message `i`'s time, seen while the pointer is on the message (`group`): one on every
/// message at once is a wall of buttons.
pub fn button(i: usize, line: &Line, group: SharedString, on: &OnQuote, cx: &App) -> AnyElement {
    let (on, line) = (Arc::clone(on), line.clone());
    div()
        .opacity(0.)
        .group_hover(group, |s| s.opacity(1.))
        .child(
            parts::secondary(
                SharedString::from(format!("captain-quote-{i}")),
                t!("引用", "Quote"),
                cx,
            )
            .xsmall()
            // Tab would stop once on every message, with nothing to see.
            .tab_stop(false)
            .on_click(move |_, window, cx| on(&line, window, cx)),
        )
        .into_any_element()
}

impl Render for QuoteBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let quote = self.quote.as_deref().map(|q| {
            let text = plain(q);
            h_flex()
                .id("captain-quoted")
                .test_support()
                .aria_label(SharedString::from(tf!("引用 {}", "Quoting {}", text)))
                .w_full()
                .mb_2()
                .pl_2()
                .gap_2()
                .border_l_2()
                .border_color(Tone::Muted.hsla(cx))
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(
                    parts::secondary("captain-quoted-remove", "✕", cx)
                        .xsmall()
                        .tooltip(t!("不引用了", "Remove the quote"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.quote = None;
                            cx.notify();
                        })),
                )
        });
        div().w_full().children(quote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::captain::chat::Sent;

    fn of(who: Who, text: &str) -> Option<String> {
        quote(&Line {
            who,
            text: text.into(),
            at: None,
            sent: Sent::Plain,
            turn: String::new(),
        })
    }

    #[test]
    fn a_quote_says_who_and_the_first_line_that_says_something() {
        let captain = |t: &str| of(Who::Captain, t).unwrap_or_default();
        assert_eq!(captain("Done."), "> Quoll: Done.");
        assert_eq!(captain("## Plan\n\n- a\n- b"), "> Quoll: Plan a b");
        assert_eq!(captain("```sh\nls\n```"), "> Quoll: ls");
        assert_eq!(of(Who::You, "你好").unwrap_or_default(), "> 我: 你好");
        // A reply that quotes is quoted by its own words.
        assert_eq!(captain("> Quoll: old\n\nnew"), "> Quoll: new");
        assert_eq!(captain("![a.png](/t/a.png)"), "> Quoll: 🖼 a.png");
        assert_eq!(of(Who::You, "```\n```"), None);
        assert_eq!(
            captain("| 名称 | 数量 |\n| :--- | ---: |\n| 登录 | 3 |"),
            "> Quoll: 名称 · 数量 登录 · 3"
        );
    }

    #[test]
    fn a_long_line_is_cut_but_never_inside_a_link() {
        let x = "x".repeat(MAX_CHARS - 5);
        let link = "[Fix login](captain://task/t_1a2b3c4d)";
        let cut = |t: String| excerpt(&t).unwrap_or_default();
        assert_eq!(cut(format!("{x}{link} and more")), format!("{x}{link}…"));
        // The address does not use up the line, and a title after it has a space of its own.
        let pr = "[#12 Fix](https://github.com/o/r/pull/12 \"task t_1a2b3c4d\")";
        let short = format!("{} {pr} then {link}.", "word ".repeat(20));
        assert_eq!(cut(short.clone()), short);
        let y = "y".repeat(MAX_CHARS - 9);
        assert_eq!(cut(format!("{y}{pr}{x}")), format!("{y}{pr}…"));
        assert_eq!(cut(format!("{x}[1] {x}")), format!("{x}[1]…"));
        assert_eq!(cut(format!("{x} **bold** more")), format!("{x}…"));
        assert_eq!(
            cut(format!("**{}bold** x", "word ".repeat(31))),
            format!("**{}word**…", "word ".repeat(30))
        );
        assert_eq!(cut("字".repeat(200)), format!("{}…", "字".repeat(160)));
    }

    #[test]
    fn a_message_comes_apart_as_it_was_put_together() {
        for q in ["> Quoll: Done.", "> 我: 你好", "> Me: a: b"] {
            let m = message(Some(q), "one\n\ntwo");
            assert_eq!(split(&m), (Some(q), "one\n\ntwo"));
        }
        for typed in ["> Note: mine\n\nx", "> Quoll: only", "a\n\nb"] {
            assert_eq!(split(typed), (None, typed));
        }
    }

    #[test]
    fn above_the_box_a_link_shows_its_text() {
        assert_eq!(
            plain("> Quoll: **Done**: [Fix `x`](captain://task/t_1) [1] [y"),
            "Quoll: Done: Fix x [1] [y"
        );
    }
}
