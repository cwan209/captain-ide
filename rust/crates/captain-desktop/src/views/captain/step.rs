//! The small line under "Thinking…": what Quoll did last, as the person would say it. The command
//! itself stood there, with Claude's own folders in it (real Claude, 12/25); whoever wants it opens
//! the terminal.

use crate::{t, tf};

/// Commands after which the one that matters comes.
const FIRST: &[&str] = &[
    "cd", "export", "set", "sleep", "echo", "printf", "true", "mkdir",
];

/// `step` is a tool call as the daemon keeps it, `Bash: capi whoami --json`. `None` for one that
/// tells the person nothing.
#[must_use]
pub fn in_words(step: &str) -> Option<String> {
    let (tool, what) = step.split_once(": ")?;
    let what = what.trim();
    Some(match tool {
        "Bash" => return command(what),
        "Read" => tf!("读 {}", "read {}", file(what)),
        "Edit" | "Write" => tf!("改 {}", "edited {}", file(what)),
        "Grep" | "Glob" => t!("在文件里找东西", "searched the files").to_owned(),
        "WebFetch" | "WebSearch" => tf!("上网查 {what}", "looked up {what}"),
        _ => return None,
    })
}

/// The name of the file alone: folders fill the narrow line, and the name tells two steps apart.
fn file(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

fn command(line: &str) -> Option<String> {
    let simple = line
        .split(['|', ';', '\n', '&'])
        .map(|c| {
            let words = c.split_whitespace();
            let words = words.skip_while(|w| w.contains('=') && !w.starts_with('-'));
            words.collect::<Vec<_>>()
        })
        .filter(|w| w.first().is_some_and(|p| !FIRST.contains(p)));
    let all: Vec<Vec<&str>> = simple.collect();
    // Whatever stands around it, that is what Quoll came for.
    let capi = all
        .iter()
        .find(|w| w.first().is_some_and(|p| file(p) == "capi"));
    if let Some(words) = capi {
        return Some(own_command(words).to_owned());
    }
    let words = all.first()?;
    let program = file(words.first()?);
    let said = match program {
        "grep" | "rg" | "find" | "fd" => t!("在文件里找东西", "searched the files"),
        "ls" | "cat" | "head" | "tail" | "sed" | "awk" | "jq" | "wc" | "tree" | "stat" | "diff" => {
            t!("看文件", "looked at files")
        }
        "git" => t!("看代码的改动记录", "looked at the code's history"),
        "gh" => t!("看 GitHub", "looked at GitHub"),
        _ if program
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) =>
        {
            // `npm run check`, without what is a path, a flag or a text.
            let plain = |w: &&&str| {
                w.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_:".contains(c))
            };
            let rest = words.iter().skip(1).take(2);
            let rest = rest.take_while(|w| plain(w) && !w.starts_with('-'));
            let short = std::iter::once(program).chain(rest.copied());
            let short = short.collect::<Vec<_>>().join(" ");
            return Some(tf!("运行 {short}", "ran {short}"));
        }
        _ => return None,
    };
    Some(said.to_owned())
}

fn own_command(words: &[&str]) -> &'static str {
    match (words.get(1).copied(), words.get(2).copied()) {
        (Some("task"), Some("create" | "new" | "add")) => t!("建任务", "created a task"),
        (Some("task"), Some("update" | "set" | "move")) => t!("改任务", "changed a task"),
        (Some("plan"), Some("show" | "get")) => t!("看计划", "read the plan"),
        (Some("plan"), _) => t!("改计划", "worked on the plan"),
        (Some("wiki" | "artifact"), _) => t!("查资料库", "looked in the library"),
        _ => t!("查看任务情况", "looked at the tasks"),
    }
}

#[cfg(test)]
mod tests {
    use super::in_words;

    #[test]
    fn a_step_is_told_without_commands_and_folders() {
        for (step, said) in [
            ("Read: /Users/a/b/repo/src/main.rs", "读 main.rs"),
            ("Edit: src/a.ts", "改 a.ts"),
            (
                "Grep: /Users/a/.claude/projects/-Users-a-repo",
                "在文件里找东西",
            ),
            (
                "Bash: grep -rn x /Users/a/.claude/projects/-Users-a-repo/tool-results | head",
                "在文件里找东西",
            ),
            (
                "Bash: cd /Users/a/repo && git log --oneline",
                "看代码的改动记录",
            ),
            ("Bash: gh pr view 1 --json title", "看 GitHub"),
            ("Bash: cat /tmp/x.json | jq .a", "看文件"),
            ("Bash: CI=1 npm run check --silent", "运行 npm run check"),
            ("Bash: python3 /Users/a/x.py", "运行 python3"),
            (
                "Bash: /Users/a/.captain/bin/capi whoami --json",
                "查看任务情况",
            ),
            ("Bash: cd /tmp && capi plan show t_1 | head -5", "看计划"),
        ] {
            assert_eq!(in_words(step).as_deref(), Some(said), "{step}");
        }
        for step in [
            "TodoWrite",
            "ToolSearch: select:Read",
            "Bash: $X",
            "Bash: cd /tmp",
        ] {
            assert_eq!(in_words(step), None, "{step}");
        }
    }
}
