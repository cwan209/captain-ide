//! Markdown as its writer meant it, before any text view parses it:
//! - Bold in Chinese text. Markdown lets `**` end bold after punctuation only when a space or more
//!   punctuation follows, and Chinese has no spaces: `**先看这里：**然后…` showed its asterisks (Mac
//!   mini 12/23). A zero-width space on the inner side makes it bold, and nothing else changes.
//! - Links to files with a space in their name, which Markdown ends at the space:
//!   `[周报](报告 v2/周报.md)` showed as written.
//! - A bare address with Chinese right after it, which Markdown reads as part of the address.
//! - Code that starts on a list item's own line and goes on without its indent. Markdown ends the
//!   code there, and the parser panics when the next line starts with `-`.
//! - Hundreds of quotes or lists in one another, which overflow the parser's stack.

use super::marks::code_spans;
use super::nesting::Nesting;
use super::paths::{percent_decode, reads_as_file};

const NOTHING: char = '\u{200B}';

/// `text` with the bold, links and code its writer meant. Code stays as it is.
#[must_use]
pub fn as_meant(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    // What closes the code we are in, and the spaces its lines and its end lack.
    let mut fence: Option<(&str, [usize; 2])> = None;
    let mut nesting = Nesting::default();
    let mut rest = text;
    for line in text.split_inclusive('\n') {
        rest = &rest[line.len()..];
        let start = line.trim_start();
        if let Some((open, [body, end])) = fence {
            let ends = start.starts_with(open);
            if !start.is_empty() {
                out.extend(std::iter::repeat_n(' ', if ends { end } else { body }));
            }
            out.push_str(line);
            if ends {
                fence = None;
            }
            continue;
        }
        let item = item_width(line);
        if let Some(open) = fence_of(&line[item..]) {
            fence = Some((open, lacking(rest, open, item)));
            out.push_str(line);
            continue;
        }
        let rest = nesting.too_deep(line).map_or(line, |at| {
            out.push_str(&line[..at]);
            out.push('\\');
            &line[at..]
        });
        out.push_str(&bold_line(&address_line(&link_line(rest))));
    }
    out
}

fn fence_of(line: &str) -> Option<&'static str> {
    let start = line.trim_start();
    ["```", "~~~"].into_iter().find(|m| start.starts_with(m))
}

/// How far a list item's own text is from the start of its line; 0 for any other line.
fn item_width(line: &str) -> usize {
    let start = line.trim_start();
    let digits = start.len() - start.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let marks: &[char] = if digits == 0 {
        &['-', '*', '+']
    } else {
        &['.', ')']
    };
    match start[digits..].strip_prefix(marks) {
        Some(text) if text.starts_with(' ') => line.len() - text.trim_start().len(),
        _ => 0,
    }
}

/// The spaces that the lines of the code before `rest`, and the line that closes it, lack to be in
/// a list item this wide. The lines move together: some of their indent is their own.
fn lacking(rest: &str, open: &str, item: usize) -> [usize; 2] {
    let mut body = 0;
    for line in rest.lines().filter(|_| item > 0) {
        let start = line.trim_start();
        let out = line.len() - start.len() < item;
        if start.starts_with(open) {
            return [body, if out { item } else { 0 }];
        }
        if out && !start.is_empty() {
            body = item;
        }
    }
    // Never closed: nobody knows where it was to end.
    [0, 0]
}

/// `line` with the spaces in its links' file names written as Markdown takes them.
fn link_line(line: &str) -> String {
    let code = code_spans(line);
    let mut code = code.iter().peekable();
    let mut out = String::with_capacity(line.len() + 8);
    let mut done = 0;
    for (at, _) in line.match_indices("](") {
        let start = at + 2;
        while code.next_if(|c| c.end <= at).is_some() {}
        if start < done || code.peek().is_some_and(|c| c.contains(&at)) {
            continue;
        }
        let Some(dest) = destination(&line[start..]) else {
            continue;
        };
        let name = dest.trim();
        if !name.contains(' ') || name.contains(['<', '"', '\'']) || !reads_as_file(name) {
            continue;
        }
        out.push_str(&line[done..start]);
        let name = match percent_decode(name) {
            Some(_) => name.to_owned(),
            None => name.replace('%', "%25"),
        };
        out.push_str(&name.replace(' ', "%20"));
        done = start + dest.len();
    }
    out.push_str(&line[done..]);
    out
}

/// `line` with an end to each bare address that Chinese follows: `见 https://a.b/9，先别合并` was one
/// link to the end of the sentence, and opened nothing (real Claude, 12/23).
fn address_line(line: &str) -> String {
    let code = code_spans(line);
    let mut code = code.iter().peekable();
    let mut out = String::with_capacity(line.len() + 8);
    let mut done = 0;
    for (sep, _) in line.match_indices("://") {
        let head = &line[done..sep];
        let Some(scheme) = ["https", "http"].into_iter().find(|s| head.ends_with(s)) else {
            continue;
        };
        let at = sep - scheme.len();
        while code.next_if(|c| c.end <= at).is_some() {}
        // A link's destination, its words, or an address with an end already.
        let taken = line[..at].ends_with("](") || line[..at].ends_with(['[', '<', '"', '\'']);
        if taken || code.peek().is_some_and(|c| c.contains(&at)) {
            continue;
        }
        let Some(end) = chinese_after(&line[at..]) else {
            continue;
        };
        out.push_str(&line[done..at]);
        out.push('<');
        out.push_str(&line[at..at + end]);
        out.push('>');
        done = at + end;
    }
    out.push_str(&line[done..]);
    out
}

/// Where the address that `rest` starts with ends, when Chinese and not a space follows it. A
/// Chinese word after `/` or `=` is the address's own: `/wiki/餐馆`, `?q=餐馆`.
fn chinese_after(rest: &str) -> Option<usize> {
    let mut before = ' ';
    for (i, c) in rest.char_indices().take(LONGEST) {
        if c.is_whitespace() || matches!(c, '<' | '>' | '`' | '|' | '[' | ']' | '\\') {
            return None;
        }
        if chinese_sign(c) || (chinese(c) && before.is_ascii_alphanumeric()) {
            let address =
                rest[..i].trim_end_matches(['.', ',', ':', ';', '!', '?', '*', '_', '~', ')', '(']);
            return (!address.ends_with('/') || address.matches('/').count() > 2)
                .then_some(address.len());
        }
        before = c;
    }
    None
}

/// No file's name is longer. Looked for to the end of the line, one with many openings took minutes.
const LONGEST: usize = 1024;

/// Up to the `)` that ends a link's destination, which may hold pairs of its own.
fn destination(rest: &str) -> Option<&str> {
    let mut open = 0;
    for (i, c) in rest.char_indices().take(LONGEST) {
        match c {
            '(' => open += 1,
            ')' if open == 0 => return Some(&rest[..i]),
            ')' => open -= 1,
            _ => {}
        }
    }
    None
}

fn bold_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let marks = marks(&chars);
    let at = |i: Option<usize>| i.and_then(|i| chars.get(i)).copied();
    let mut before = Vec::new();
    for &[open, close] in marks.as_chunks::<2>().0 {
        if at(open.checked_sub(1)).is_some_and(chinese) && at(Some(open + 2)).is_some_and(sign) {
            before.push(open + 2);
        }
        if at(close.checked_sub(1)).is_some_and(sign) && at(Some(close + 2)).is_some_and(chinese) {
            before.push(close);
        }
    }
    let mut out = String::with_capacity(line.len() + 8);
    for (i, c) in chars.iter().enumerate() {
        if before.contains(&i) {
            out.push(NOTHING);
        }
        out.push(*c);
    }
    out
}

/// Where each `**` of a line is, outside code spans; not `***`, and not an escaped one.
fn marks(chars: &[char]) -> Vec<usize> {
    let run = |i: usize, c: char| chars[i..].iter().take_while(|x| **x == c).count();
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '`' => {
                let n = run(i, '`');
                let mut end = i + n;
                while end < chars.len() && (chars[end] != '`' || run(end, '`') != n) {
                    end += run(end, '`').max(1);
                }
                // A backtick without its partner is only a backtick.
                i = if end < chars.len() { end + n } else { i + n };
            }
            '*' => {
                let n = run(i, '*');
                if n == 2 {
                    found.push(i);
                }
                i += n;
            }
            _ => i += 1,
        }
    }
    found
}

fn sign(c: char) -> bool {
    !c.is_alphanumeric() && !c.is_whitespace()
}

fn chinese_sign(c: char) -> bool {
    matches!(c, '\u{3001}'..='\u{301F}' | '\u{FF01}'..='\u{FF0F}' | '\u{FF1A}'..='\u{FF20}')
        || "“”‘’—…·".contains(c)
}

/// A Chinese character (or kana): not its punctuation, which needs no help.
fn chinese(c: char) -> bool {
    c.is_alphanumeric()
        && matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> String {
        as_meant(text).replace(NOTHING, "|")
    }

    #[test]
    fn bold_beside_chinese_punctuation_gets_its_help() {
        assert_eq!(shown("**改选弹窗：**先做"), "**改选弹窗：|**先做");
        assert_eq!(shown("看**「结果」**页"), "看**|「结果」|**页");
        assert_eq!(
            shown("1. **甲。**乙\n2. **丙！**丁"),
            "1. **甲。|**乙\n2. **丙！|**丁"
        );
        // An unpaired one after a pair changes nothing.
        assert_eq!(shown("**甲：**乙 ** 丙"), "**甲：|**乙 ** 丙");
    }

    #[test]
    fn a_link_to_a_file_with_a_space_in_its_name_works() {
        for (text, want) in [
            (
                "[周报](报告 v2/周报.md)，好",
                "[周报](报告%20v2/周报.md)，好",
            ),
            (
                "[a](x y (1).md:3) [b](c.md)",
                "[a](x%20y%20(1).md:3) [b](c.md)",
            ),
            ("![图](a b.png)", "![图](a%20b.png)"),
            (
                "[涨](涨 5%.md) [b](c d.md)",
                "[涨](涨%205%25.md) [b](c%20d.md)",
            ),
        ] {
            assert_eq!(as_meant(text), want);
        }
        for text in [
            "[a](b.md \"the title.md\")",
            "[a](b.md 'the title.md')",
            "[a](b.md (title))",
            "[a](<b c.md>)",
            "[x](not a file)",
            "[x](https://a.b/c d.md)",
            "`[a](b c.md)`",
            "[a](b c.md",
        ] {
            assert_eq!(as_meant(text), text);
        }
        // Far from what a slow, busy machine needs, and from what a quadratic rule would take.
        let start = std::time::Instant::now();
        for part in ["[a](", "`x`[a](", "[a](b c.md)"] {
            let _ = as_meant(&part.repeat(50_000));
        }
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    #[test]
    fn a_bare_address_ends_where_chinese_begins() {
        for (text, want) in [
            (
                "先别合并 https://a.b/pull/9，它在改",
                "先别合并 <https://a.b/pull/9>，它在改",
            ),
            (
                "在http://localhost:4000打开，或 https://a.b/9。",
                "在<http://localhost:4000>打开，或 <https://a.b/9>。",
            ),
            ("（https://a.b/x_1）", "（<https://a.b/x_1>）"),
            ("**https://a.b/9**，好", "**<https://a.b/9>**，好"),
            (
                "https://a.b/wiki/餐馆?q=订位，见",
                "<https://a.b/wiki/餐馆?q=订位>，见",
            ),
        ] {
            assert_eq!(as_meant(text).replace(NOTHING, ""), want);
        }
        for text in [
            "https://a.b/9 先看",
            "[看](https://a.b/9，好)",
            "[https://a.b/9，好](https://a.b/9)",
            "<https://a.b/9>，好",
            "`https://a.b/9，好`",
            "https://，好",
            "```\nhttps://a.b/9，好\n```",
        ] {
            assert_eq!(as_meant(text), text);
        }
        let start = std::time::Instant::now();
        let _ = as_meant(&"`x`https://a".repeat(50_000));
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    #[test]
    fn code_on_a_list_items_line_stays_code() {
        assert_eq!(
            as_meant("1. ```diff\n- **旧：**a\n\n+ b\n```\n2. **新：**丙"),
            "1. ```diff\n   - **旧：**a\n\n   + b\n   ```\n2. **新：\u{200B}**丙"
        );
        assert_eq!(as_meant("- ```\n  ls\n```"), "- ```\n  ls\n  ```");
        for text in [
            "1. ```sh\n   ls\n   ```\n2. x",
            "- ```\n  ls\n  ```",
            "1. ```\n- a",
        ] {
            assert_eq!(as_meant(text), text);
        }
    }

    #[test]
    fn a_line_of_quote_signs_is_text() {
        let line = ">".repeat(300);
        assert_eq!(as_meant(&line), format!("{}\\{}", &line[..32], &line[32..]));
        assert_eq!(as_meant(">>>>>>> main"), ">>>>>>> main");
    }

    #[test]
    fn what_works_already_and_code_stay_as_they_are() {
        for text in [
            "**建议**用它",
            "**甲：** 乙",
            "**Note:** text",
            "a**(b)**c",
            "用 `**甲：**乙` 写",
            "```\n**甲：**乙\n```",
            "***甲：***乙",
            "\\**甲：**乙",
            "没有粗体",
        ] {
            assert_eq!(as_meant(text), text);
        }
    }
}
