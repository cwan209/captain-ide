//! Bold in Chinese text. Markdown lets `**` end bold after punctuation only when a space or more
//! punctuation follows, and Chinese has no spaces: `**先看这里：**然后…` showed its asterisks (Mac
//! mini 12/23). A zero-width space on the inner side makes it bold, and nothing else changes.
//! And links to files with a space in their name, which Markdown ends at the space:
//! `[周报](报告 v2/周报.md)` showed as written.

use super::marks::code_spans;
use super::paths::{percent_decode, reads_as_file};

const NOTHING: char = '\u{200B}';

/// `text` with the bold and the links to files its writer meant. Code stays as it is.
#[must_use]
pub fn as_meant(text: &str) -> String {
    if !text.contains("**") && !text.contains("](") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|m| start.starts_with(m));
        match (fence, mark) {
            (None, Some(m)) => fence = Some(m),
            (Some(open), Some(m)) if open == m => fence = None,
            (None, None) => {
                out.push_str(&bold_line(&link_line(line)));
                continue;
            }
            _ => {}
        }
        out.push_str(line);
    }
    out
}

/// `line` with the spaces in its links' file names written as Markdown takes them.
fn link_line(line: &str) -> String {
    let code = code_spans(line);
    let mut out = String::with_capacity(line.len() + 8);
    let mut done = 0;
    for (at, _) in line.match_indices("](") {
        let start = at + 2;
        if start < done || code.iter().any(|c| c.contains(&at)) {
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

/// Up to the `)` that ends a link's destination, which may hold pairs of its own.
fn destination(rest: &str) -> Option<&str> {
    let mut open = 0;
    for (i, c) in rest.char_indices() {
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
