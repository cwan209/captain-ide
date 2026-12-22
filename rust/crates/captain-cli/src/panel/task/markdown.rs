//! PLAN.md for the terminal (TS TUI `markdown.ts`, TUI.md §3 plan tab): a small glow-like renderer,
//! enough for what `plan.get` generates and what Captain writes as prose (headings, lists, quotes,
//! code fences, rules, bold, inline code, links). ASCII diagrams in fences keep their shape: never
//! wrapped.

use crate::panel::wrap::{graphemes, wrap_graphemes};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdStyle {
    H1,
    H2,
    H3,
    Text,
    Bold,
    Italic,
    Code,
    Fence,
    Link,
    Quote,
    Bullet,
    Rule,
    Gutter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdSeg {
    pub text: String,
    pub style: MdStyle,
}

impl MdSeg {
    #[must_use]
    pub fn new(text: impl Into<String>, style: MdStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

/// One screen row, and the source line (0-based) it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdRow {
    pub src: usize,
    pub segs: Vec<MdSeg>,
}

impl MdRow {
    #[must_use]
    pub fn text(&self) -> String {
        self.segs.iter().map(|s| s.text.as_str()).collect()
    }
}

pub use crate::panel::wrap::grapheme_width;

#[must_use]
pub fn text_width(s: &str) -> usize {
    s.graphemes(true).map(grapheme_width).sum()
}

const fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The index just past the first `pat` at or after `from` with at least one character before it.
fn close(chars: &[char], from: usize, pat: &[char]) -> Option<usize> {
    let mut i = from + 1;
    while i + pat.len() <= chars.len() {
        if chars[i..i + pat.len()] == *pat {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// `**bold**`, `` `code` ``, `[text](url)`, `_italic_` / `*italic*` inside one line. Tried in that
/// order at each position, like the TS regex alternation.
#[must_use]
pub fn inline(text: &str, base: MdStyle) -> Vec<MdSeg> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<MdSeg> = Vec::new();
    let mut plain = String::new();
    let emit = |out: &mut Vec<MdSeg>, plain: &mut String, seg: Option<MdSeg>| {
        if !plain.is_empty() {
            out.push(MdSeg::new(std::mem::take(plain), base));
        }
        if let Some(s) = seg {
            out.push(s);
        }
    };
    let s = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*'
            && chars.get(i + 1) == Some(&'*')
            && let Some(end) = close(&chars, i + 2, &['*', '*'])
        {
            emit(
                &mut out,
                &mut plain,
                Some(MdSeg::new(s(i + 2, end), MdStyle::Bold)),
            );
            i = end + 2;
            continue;
        }
        if c == '`'
            && let Some(end) = close(&chars, i + 1, &['`'])
        {
            emit(
                &mut out,
                &mut plain,
                Some(MdSeg::new(s(i + 1, end), MdStyle::Code)),
            );
            i = end + 1;
            continue;
        }
        if c == '['
            && let Some(link) = link_at(&chars, i)
        {
            emit(
                &mut out,
                &mut plain,
                Some(MdSeg::new(s(i + 1, link.0), MdStyle::Link)),
            );
            i = link.1;
            continue;
        }
        if (c == '_' || c == '*')
            && !i
                .checked_sub(1)
                .is_some_and(|p| is_word(chars[p]) || chars[p] == '*')
        {
            let end = (i + 1..chars.len()).find(|&j| chars[j] == '_' || chars[j] == '*');
            if let Some(end) = end {
                let after_ok = chars.get(end + 1).is_none_or(|&a| !is_word(a) && a != '*');
                if end > i + 1 && after_ok {
                    emit(
                        &mut out,
                        &mut plain,
                        Some(MdSeg::new(s(i + 1, end), MdStyle::Italic)),
                    );
                    i = end + 1;
                    continue;
                }
            }
        }
        plain.push(c);
        i += 1;
    }
    emit(&mut out, &mut plain, None);
    out
}

/// `[text](url)` at `i`: (index of `]`, index past `)`).
fn link_at(chars: &[char], i: usize) -> Option<(usize, usize)> {
    let close_br = (i + 1..chars.len()).find(|&j| chars[j] == ']')?;
    if close_br == i + 1 || chars.get(close_br + 1) != Some(&'(') {
        return None;
    }
    let mut j = close_br + 2;
    while j < chars.len() && chars[j] != ')' {
        if chars[j].is_whitespace() {
            return None;
        }
        j += 1;
    }
    (j < chars.len() && j > close_br + 2).then_some((close_br, j + 1))
}

/// Wrap styled text to `width` cells (CJK-aware, see `wrap.rs`). A leading bullet, quote bar or
/// gutter is never a break point, and `indent` starts every later row.
#[must_use]
pub fn wrap_segs(segs: &[MdSeg], width: usize, indent: Option<&MdSeg>) -> Vec<Vec<MdSeg>> {
    let indent_gs = indent.map_or_else(Vec::new, |i| graphemes(&i.text, i.style));
    let lead = segs.first().map_or(0, |f| {
        if matches!(f.style, MdStyle::Bullet | MdStyle::Quote | MdStyle::Gutter) {
            f.text.graphemes(true).count()
        } else {
            0
        }
    });
    let items: Vec<_> = segs
        .iter()
        .flat_map(|s| graphemes(&s.text, s.style))
        .collect();
    wrap_graphemes(items, width, lead, &indent_gs)
        .into_iter()
        .map(|gs| {
            let mut row: Vec<MdSeg> = Vec::new();
            for x in gs {
                match row.last_mut() {
                    Some(prev) if prev.style == x.style => prev.text.push_str(&x.text),
                    _ => row.push(MdSeg::new(x.text, x.style)),
                }
            }
            row
        })
        .collect()
}

fn lines_of(src: &str) -> Vec<&str> {
    src.strip_suffix('\n').unwrap_or(src).split('\n').collect()
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &line[level..];
    let body = rest.trim_start();
    (body.len() < rest.len()).then_some((level, body))
}

fn is_rule(line: &str) -> bool {
    let t: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    let lead_ok = line
        .chars()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| matches!(c, '-' | '*' | '_'));
    lead_ok && t.len() >= 3 && t.iter().all(|&c| c == t[0])
}

/// `(indent, marker, body)` of a list item.
fn list_item(line: &str) -> Option<(&str, &str, &str)> {
    let body_at = line.len() - line.trim_start().len();
    let (pad, rest) = line.split_at(body_at);
    let mark_len = if rest.starts_with(['-', '*', '+']) {
        1
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || !rest[digits..].starts_with(['.', ')']) {
            return None;
        }
        digits + 1
    };
    let (mark, after) = rest.split_at(mark_len);
    let body = after.trim_start();
    (body.len() < after.len()).then_some((pad, mark, body))
}

/// The headings `plan.get` writes are English: PLAN.md is also the agents' file and matches the
/// TS daemon byte for byte. The rendered view is for the person, so it reads them in Chinese
/// (#267); the source view (`s`) still shows the file as it is.
fn shown(line: &str) -> &str {
    match line {
        "## Plan" => "## 计划",
        "## Tasks" => "## 任务",
        "## Pull requests" => "## PR",
        "**Done when**" => "**完成条件**",
        "_No plan prose yet._" => "_还没有计划说明。_",
        _ => line,
    }
}

/// The rendered view.
#[must_use]
pub fn render_markdown(src: &str, width: usize) -> Vec<MdRow> {
    let width = width.max(4);
    let mut rows = Vec::new();
    let mut fenced = false;
    let add = |rows: &mut Vec<MdRow>, i: usize, segs: &[MdSeg], indent: Option<&MdSeg>| {
        for r in wrap_segs(segs, width, indent) {
            rows.push(MdRow { src: i, segs: r });
        }
    };
    for (i, line) in lines_of(src).into_iter().enumerate() {
        let line = if fenced { line } else { shown(line) };
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            let bar = "─".repeat(width.min(20));
            rows.push(MdRow {
                src: i,
                segs: vec![MdSeg::new(bar, MdStyle::Fence)],
            });
            continue;
        }
        if fenced {
            rows.push(MdRow {
                src: i,
                segs: vec![MdSeg::new(line, MdStyle::Code)],
            });
            continue;
        }
        if let Some((level, body)) = heading(line) {
            let st = match level {
                1 => MdStyle::H1,
                2 => MdStyle::H2,
                _ => MdStyle::H3,
            };
            add(&mut rows, i, &inline(body, st), None);
            continue;
        }
        if is_rule(line) {
            rows.push(MdRow {
                src: i,
                segs: vec![MdSeg::new("─".repeat(width), MdStyle::Rule)],
            });
            continue;
        }
        if let Some(q) = line.strip_prefix('>') {
            let q = q.strip_prefix(' ').unwrap_or(q);
            let bar = MdSeg::new("│ ", MdStyle::Quote);
            let mut segs = vec![bar.clone()];
            segs.extend(inline(q, MdStyle::Quote));
            add(&mut rows, i, &segs, Some(&bar));
            continue;
        }
        if let Some((pad, mark, body)) = list_item(line) {
            let mark = if mark.starts_with(|c: char| c.is_ascii_digit()) {
                format!("{mark} ")
            } else {
                "• ".to_owned()
            };
            let lead = format!("{pad}{mark}");
            let hang = MdSeg::new(" ".repeat(lead.chars().count()), MdStyle::Text);
            let mut segs = vec![MdSeg::new(lead, MdStyle::Bullet)];
            segs.extend(inline(body, MdStyle::Text));
            add(&mut rows, i, &segs, Some(&hang));
            continue;
        }
        add(&mut rows, i, &inline(line, MdStyle::Text), None);
    }
    rows
}

/// The source view: every line as written, behind a line-number gutter, wrapped.
#[must_use]
pub fn render_source(src: &str, width: usize) -> Vec<MdRow> {
    let lines = lines_of(src);
    let gw = lines.len().to_string().len() + 1;
    let mut rows = Vec::new();
    for (i, line) in lines.into_iter().enumerate() {
        let seg = [MdSeg::new(line, MdStyle::Text)];
        for (j, segs) in wrap_segs(&seg, width.saturating_sub(gw).max(4), None)
            .into_iter()
            .enumerate()
        {
            let gutter = if j == 0 {
                format!("{:>w$} ", i + 1, w = gw - 1)
            } else {
                " ".repeat(gw)
            };
            let mut all = vec![MdSeg::new(gutter, MdStyle::Gutter)];
            all.extend(segs);
            rows.push(MdRow { src: i, segs: all });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(rows: &[MdRow]) -> Vec<String> {
        rows.iter().map(MdRow::text).collect()
    }

    #[test]
    fn inline_styles() {
        let segs = inline("a **b** `c` [d](http://x) _e_ f", MdStyle::Text);
        let got: Vec<(&str, MdStyle)> = segs.iter().map(|s| (s.text.as_str(), s.style)).collect();
        assert_eq!(
            got,
            vec![
                ("a ", MdStyle::Text),
                ("b", MdStyle::Bold),
                (" ", MdStyle::Text),
                ("c", MdStyle::Code),
                (" ", MdStyle::Text),
                ("d", MdStyle::Link),
                (" ", MdStyle::Text),
                ("e", MdStyle::Italic),
                (" f", MdStyle::Text),
            ]
        );
        // snake_case words are not italic.
        assert_eq!(inline("a_b_c", MdStyle::Text).len(), 1);
        assert_eq!(inline("**", MdStyle::Text)[0].text, "**");
    }

    #[test]
    fn renders_like_the_ts_tui() {
        let src = "## 目标\n\n- **先**做接口\n- 再做页面\n\n```\n[api] --> [page]\n```\n> 引用\n---\n1. 一\n";
        let rows = render_markdown(src, 40);
        let t = texts(&rows);
        assert_eq!(t[0], "目标");
        assert_eq!(rows[0].segs[0].style, MdStyle::H2);
        assert!(t.contains(&"• 先做接口".to_owned()));
        assert!(t.contains(&"[api] --> [page]".to_owned()));
        assert!(t.contains(&"│ 引用".to_owned()));
        assert!(t.contains(&"1. 一".to_owned()));
        assert!(
            t.iter()
                .any(|l| l.starts_with("────") && l.chars().count() == 40)
        );
        assert!(!t.iter().any(|l| l.contains("##")));
    }

    #[test]
    fn generated_headings_read_in_chinese_but_source_keeps_the_file() {
        let src = "# 删旧笔记\n\n**Done when**\n\n删掉了\n\n## Plan\n\n_No plan prose yet._\n";
        let t = texts(&render_markdown(src, 40));
        assert!(t.contains(&"完成条件".to_owned()), "{t:?}");
        assert!(t.contains(&"计划".to_owned()), "{t:?}");
        assert!(t.contains(&"还没有计划说明。".to_owned()), "{t:?}");
        assert!(
            !t.iter()
                .any(|l| l.contains("Done when") || l.contains("Plan"))
        );
        let s = texts(&render_source(src, 40));
        assert!(s.iter().any(|l| l.ends_with("**Done when**")), "{s:?}");
    }

    #[test]
    fn wraps_cjk_and_hangs_bullets() {
        let rows = render_markdown("- 一二三四五六七八九十", 10);
        let t = texts(&rows);
        assert_eq!(t, vec!["• 一二三四", "  五六七八", "  九十"]);
        for r in &t {
            assert!(text_width(r) <= 10);
        }
        // Words break at spaces.
        let t = texts(&render_markdown("hello world again", 12));
        assert_eq!(t, vec!["hello world", "again"]);
    }

    #[test]
    fn source_has_a_gutter_and_keeps_markup() {
        let t = texts(&render_source("## a\n**b**\n", 20));
        assert_eq!(t, vec!["1 ## a", "2 **b**"]);
    }
}
