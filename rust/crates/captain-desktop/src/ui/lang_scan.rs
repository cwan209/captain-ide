//! The check that keeps the English UI whole: a Chinese string literal in app code must sit inside
//! `tr!(…)` or `trf!(…)`, or carry `// lang: as-is` on its line (daemon wording it is matched
//! against, a label that is the same in both languages). Tests, demo data and comments are free.

use std::path::{Path, PathBuf};

/// Files still being converted; each may only leave this list. The test fails when a listed file
/// is already clean, so the list shrinks with every conversion.
const NOT_YET: &[&str] = &[
    "app/frame.rs",
    "app/palette.rs",
    "app/panes.rs",
    "app/routes.rs",
    "store/handle.rs",
    "store/live.rs",
    "store/model.rs",
    "store/notice.rs",
    "store/start.rs",
    "term/pane/find.rs",
    "term/pane/menu.rs",
    "term/pane.rs",
    "ui/menu.rs",
    "views/archive/model.rs",
    "views/archive/page.rs",
    "views/artifacts/model.rs",
    "views/artifacts/view.rs",
    "views/asks/card.rs",
    "views/asks/page.rs",
    "views/asks/view.rs",
    "views/asks/wording.rs",
    "views/call.rs",
    "views/captain/chat.rs",
    "views/captain/title.rs",
    "views/captain/view.rs",
    "views/code/model.rs",
    "views/code/view.rs",
    "views/connectors/page.rs",
    "views/connectors/view.rs",
    "views/home/table.rs",
    "views/home/view.rs",
    "views/newtask/flow.rs",
    "views/newtask/form.rs",
    "views/newtask/page.rs",
    "views/plan/actions.rs",
    "views/plan/bar.rs",
    "views/plan/comments.rs",
    "views/plan/data.rs",
    "views/plan/edits.rs",
    "views/plan/labels.rs",
    "views/plan/model.rs",
    "views/plan/outline.rs",
    "views/plan/page.rs",
    "views/report/chart.rs",
    "views/report/model.rs",
    "views/report/page.rs",
    "views/report/summary.rs",
    "views/settings/browser.rs",
    "views/settings/view.rs",
    "views/sidebar/menu.rs",
    "views/sidebar/view.rs",
    "views/status.rs",
    "views/task/detail.rs",
    "views/task/detail_view.rs",
    "views/task/empty.rs",
    "views/task/fixtures.rs",
    "views/task/forms.rs",
    "views/task/forms_view.rs",
    "views/task/links.rs",
    "views/task/links_view.rs",
    "views/task/menu/calls.rs",
    "views/task/menu.rs",
    "views/task/page.rs",
    "views/task/pick.rs",
    "views/task/replay.rs",
    "views/task/rows.rs",
    "views/task/sequence.rs",
    "views/task/tree_list.rs",
    "views/tree/view.rs",
    "views/trial/diff.rs",
    "views/trial/diffview.rs",
    "views/trial/labels.rs",
    "views/trial/launch.rs",
    "views/trial/page.rs",
    "views/trial/reply.rs",
    "views/trial/req.rs",
    "views/trial/state.rs",
    "views/trial/view.rs",
    "views/wiki/edit.rs",
    "views/wiki/model.rs",
    "views/wiki/view.rs",
];

fn is_han(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3000}'..='\u{303f}').contains(&c)
}

/// Lines (1-based) holding a Chinese literal outside `tr!`/`trf!`.
fn bare_lines(src: &str) -> Vec<usize> {
    // App code ends where the unit tests begin.
    let code = src.split("#[cfg(test)]\nmod tests").next().unwrap_or(src);
    let lines: Vec<&str> = code.lines().collect();
    let chars: Vec<char> = code.chars().collect();
    let mut found = Vec::new();
    let mut line = 1usize;
    let mut i = 0usize;
    // One entry per open paren: whether it opened a `tr!`/`trf!` call (or sits inside one).
    let mut parens: Vec<bool> = Vec::new();
    let mut word = String::new();
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                line += usize::from(chars[i] == '\n');
                i += 1;
            }
            i += 2;
            continue;
        }
        if c == '\'' {
            // A char literal ('"', '\'', 'x'); a lifetime has no closing quote two or three on.
            if chars.get(i + 2) == Some(&'\'') {
                i += 3;
                continue;
            }
            if next == Some('\\')
                && let Some(end) = chars[i + 2..].iter().position(|&x| x == '\'')
            {
                i += end + 3;
                continue;
            }
        }
        let raw_hashes = if c == 'r' && !word_continues(&word) {
            let n = chars[i + 1..].iter().take_while(|&&x| x == '#').count();
            (chars.get(i + 1 + n) == Some(&'"')).then_some(n)
        } else {
            None
        };
        if c == '"' || raw_hashes.is_some() {
            let start_line = line;
            let (end, text) = literal(&chars, i, raw_hashes);
            line += text.matches('\n').count();
            i = end;
            let inside = parens.last().copied().unwrap_or(false);
            let as_is = lines
                .get(start_line - 1)
                .is_some_and(|l| l.contains("// lang: as-is"));
            if text.chars().any(is_han) && !inside && !as_is {
                found.push(start_line);
            }
            word.clear();
            continue;
        }
        match c {
            '(' => {
                let opens = word == "tr!" || word == "trf!";
                parens.push(opens || parens.last().copied().unwrap_or(false));
            }
            ')' => {
                parens.pop();
            }
            '\n' => line += 1,
            _ => {}
        }
        if c.is_alphanumeric() || c == '_' || c == '!' {
            word.push(c);
        } else if !c.is_whitespace() {
            word.clear();
        }
        i += 1;
    }
    found
}

/// Reads the string literal starting at `i` (`"…"`, or raw with `hashes` #s): where it ends and its
/// text.
fn literal(chars: &[char], mut i: usize, hashes: Option<usize>) -> (usize, String) {
    let mut text = String::new();
    if let Some(n) = hashes {
        i += n + 2;
        let close: Vec<char> = std::iter::once('"')
            .chain(std::iter::repeat_n('#', n))
            .collect();
        while i < chars.len() && !chars[i..].starts_with(&close) {
            text.push(chars[i]);
            i += 1;
        }
        return (i + close.len(), text);
    }
    i += 1;
    while i < chars.len() && chars[i] != '"' {
        if chars[i] == '\\' {
            i += 1;
        }
        if let Some(&x) = chars.get(i) {
            text.push(x);
        }
        i += 1;
    }
    (i + 1, text)
}

fn word_continues(word: &str) -> bool {
    word.chars()
        .last()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

fn app_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if name != "demo" && name != "bin" && name != "tests" {
                app_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs")
            && !name.contains("tests")
            && name != "lang_scan.rs"
        {
            out.push(p);
        }
    }
}

#[test]
fn chinese_labels_have_an_english_twin() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    app_files(&root, &mut files);
    files.sort();
    let mut bare = Vec::new();
    let mut clean_but_listed = Vec::new();
    for f in &files {
        let rel = f
            .strip_prefix(&root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let src = std::fs::read_to_string(f).unwrap_or_default();
        let lines = bare_lines(&src);
        let listed = NOT_YET.contains(&rel.as_str());
        if listed && lines.is_empty() {
            clean_but_listed.push(rel);
        } else if !listed && !lines.is_empty() {
            bare.push(format!("{rel}: lines {lines:?}"));
        }
    }
    assert!(
        bare.is_empty(),
        "Chinese text outside tr!/trf! (write tr!(\"中文\", \"English\")):\n{}",
        bare.join("\n")
    );
    assert!(
        clean_but_listed.is_empty(),
        "now clean, drop from NOT_YET: {clean_but_listed:?}"
    );
}

#[test]
fn scanner_sees_through_comments_and_macros() {
    let src = "let a = tr!(\"计划\", \"Plan\");\n// \"注释\"\nlet b = \"裸\";\nlet c = trf!(\n  \"{n} 个\",\n  \"{n}\",\n);\nlet d = \"是\"; // lang: as-is\nlet e = r#\"原\"#;\nlet f = '\"';\nlet g = \"x\";\n";
    assert_eq!(bare_lines(src), vec![3, 9]);
}
