//! Lines of a plan's Markdown as plain words, for the bar that lists what changed: there is no room
//! there for a table or a code block, and the source with its bars and backticks read as noise
//! (seen with a real leader, 12/24).

use crate::t;

/// Each line of `text` that says something, as it stands and as it is shown. `prose`: it is the
/// plan's own text, where core starts some lines with a word of its own (`plans/parts.rs`).
#[must_use]
pub fn lines(text: &str, prose: bool) -> Vec<(String, String)> {
    let mut code = false;
    let mut out = Vec::new();
    for raw in text.lines().map(str::trim_end) {
        if raw.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        let shown = if code {
            raw.to_owned()
        } else {
            words(raw, prose)
        };
        if !shown.trim().is_empty() {
            out.push((raw.to_owned(), shown));
        }
    }
    out
}

fn words(raw: &str, prose: bool) -> String {
    let row = raw
        .trim()
        .strip_prefix('|')
        .and_then(|r| r.strip_suffix('|'));
    if let Some(row) = row {
        if row.chars().all(|c| matches!(c, '-' | ':' | '|' | ' ')) {
            return String::new();
        }
        let cells = row.split('|').map(|c| inline(c.trim()));
        return cells.collect::<Vec<_>>().join(" · ");
    }
    let hashes = raw.len() - raw.trim_start_matches('#').len();
    let raw = match raw.get(hashes..).and_then(|r| r.strip_prefix(' ')) {
        Some(title) if (1..=6).contains(&hashes) => title,
        _ => raw,
    };
    match raw.split_once(": ").filter(|_| prose) {
        Some((label, rest)) => match in_words(label) {
            Some(label) => format!("{label}{}", inline(rest)),
            None => inline(raw),
        },
        None => inline(raw),
    }
}

const LABELS: [&str; 14] = [
    "Background",
    "To decide",
    "Alternative",
    "What it does",
    "For",
    "Against",
    "Effort",
    "Problem",
    "Today",
    "After",
    "Approach",
    "Left out",
    "Subtasks",
    "Sites for the browser",
];

/// Core's word for a line, as the page says it.
fn in_words(label: &str) -> Option<&'static str> {
    Some(match label {
        "Background" => t!("背景：", "Background: "),
        "To decide" => t!("要决定：", "To decide: "),
        "Alternative" => t!("另一个选项：", "Another option: "),
        "What it does" => t!("做法：", "What it does: "),
        "For" => t!("好处：", "For: "),
        "Against" => t!("坏处：", "Against: "),
        "Effort" => t!("工作量：", "Effort: "),
        "Problem" => t!("问题：", "Problem: "),
        "Today" => t!("现在：", "Today: "),
        "After" => t!("改完以后：", "After: "),
        "Approach" => t!("怎么做：", "How: "),
        "Left out" => t!("这次故意不做：", "Left out on purpose: "),
        "Subtasks" => t!("对计划的影响：", "Effect on the plan: "),
        "Sites for the browser" => t!(
            "agent 会在浏览器里操作：",
            "Agents will use in the browser: "
        ),
        _ => return None,
    })
}

/// The words `in_words` put in front of a shown line, or nothing.
#[must_use]
pub fn label(shown: &str) -> &str {
    let known = LABELS.iter().filter_map(|l| in_words(l));
    let len = known.filter(|l| shown.starts_with(l)).map(str::len).max();
    shown.get(..len.unwrap_or(0)).unwrap_or_default()
}

/// Without the marks around bold words and code. A mark that has no partner is a character of the
/// text and stays.
fn inline(text: &str) -> String {
    let mut out = String::new();
    // Code first: marks inside it are part of it.
    let mut parts = text.split('`').peekable();
    let whole = text.matches('`').count().is_multiple_of(2);
    let mut code = false;
    while let Some(part) = parts.next() {
        if code || !part.matches("**").count().is_multiple_of(2) {
            out.push_str(part);
        } else {
            out.push_str(&part.replace("**", ""));
        }
        if !whole && parts.peek().is_some() {
            out.push('`');
        }
        code = whole && !code;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> Vec<String> {
        lines(text, true).into_iter().map(|(_, s)| s).collect()
    }

    #[test]
    fn a_line_reads_as_words() {
        assert_eq!(
            shown(
                "### 接口\n\n| 方法 | 路径 |\n| --- | :-: |\n| POST | `/login` |\n\n**开放注册**\n\nAgainst: 陌生人也能**注册**\n\nLeft out: 网页\n\nNote: 不变"
            ),
            [
                "接口",
                "方法 · 路径",
                "POST · /login",
                "开放注册",
                "坏处：陌生人也能注册",
                "这次故意不做：网页",
                "Note: 不变",
            ]
        );
    }

    #[test]
    fn code_and_lone_marks_stay_as_written() {
        assert_eq!(
            shown("```js\n# a | b\nx = `${2**3}`;\n```\n一个 ` 和 2**3\n`a**b**c` #1"),
            ["# a | b", "x = `${2**3}`;", "一个 ` 和 2**3", "a**b**c #1"]
        );
    }

    #[test]
    fn a_tasks_own_words_get_no_label() {
        let (_, said) = lines("Background: jobs run at night", false).remove(0);
        assert_eq!(said, "Background: jobs run at night");
    }
}
