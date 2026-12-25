//! What one hook says about the kind of work an agent does. Only what the tool itself shows: a
//! wrong word is worse than none, so anything else is [`ToolStep::Other`].

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::types::{RawSignal, ToolStep};

/// A test runner run as a command, not named in an argument: at the start of a line or after a
/// separator, behind variables, a time limit or a package runner if need be.
static TESTS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?m)(?:^|[;&|(])\s*(?:\w+=\S*\s+)*(?:(?:g?timeout(?:\s+-\S+)*\s+\S+|time|nice)\s+)?(?:\w+=\S*\s+)*",
        r"(?:(?:npx|bunx|uv\s+run|poetry\s+run|bundle\s+exec|(?:pnpm|yarn)(?:\s+exec|\s+dlx)?)\s+)?(?:\./|\S*/bin/)?",
        r"(?:cargo\s+(?:\+\S+\s+)?(?:test|nextest)",
        r"|(?:npm|pnpm|yarn|bun)\s+(?:-\S+\s+)*(?:run\s+)?(?:test|t|e2e)(?::\S+)?",
        r"|vitest|jest|mocha|ava|playwright\s+test|cypress\s+run|node\s+(?:-\S+\s+)*--test",
        r"|pytest|python[\d.]*\s+-m\s+(?:pytest|unittest)|tox|go\s+test|make\s+(?:test|check)",
        r"|gradlew?\s+(?:\S+\s+)*?(?:\S*:)?(?:test|check)|mvnw?\s+(?:\S+\s+)*?(?:test|verify)",
        r"|rspec|phpunit|ctest|(?:swift|dotnet|deno|mix|flutter|dart|zig\s+build)\s+test",
        r"|xcodebuild\s+(?:[^;&|\n]+\s)?test)(?:\s|[;&|)]|$)"
    ))
    .ok()
});

/// Prose: who writes it is not writing code.
const PROSE: [&str; 5] = [".md", ".mdx", ".txt", ".rst", ".adoc"];

/// Whether `file`, in any case, holds prose.
pub(crate) fn is_prose(file: &str) -> bool {
    let file = file.to_lowercase();
    PROSE.iter().any(|end| file.ends_with(end))
}

pub(super) fn is_test_command(command: &str) -> bool {
    TESTS.as_ref().is_some_and(|re| re.is_match(command))
}

#[must_use]
pub fn tool_step(raw: &RawSignal) -> Option<ToolStep> {
    let RawSignal::Hook { name, data } = raw else {
        return None;
    };
    let text = |v: Option<&Value>, key: &str| {
        v.and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let input = data.get("tool_input");
    let tool = text(Some(data), "tool_name");
    let tests = tool == "Bash" && is_test_command(&text(input, "command"));
    Some(match name.as_str() {
        "PreToolUse" => return tests.then_some(ToolStep::TestsStart),
        "PostToolUse" if tests => ToolStep::TestsPass,
        // Interrupted, it says nothing about the tests.
        "PostToolUseFailure" if tests => {
            if data.get("is_interrupt").and_then(Value::as_bool) == Some(true) {
                ToolStep::Other
            } else {
                ToolStep::TestsFail
            }
        }
        "PostToolUse" => match tool.as_str() {
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                if is_prose(&text(input, "file_path")) {
                    ToolStep::Other
                } else {
                    ToolStep::Edit
                }
            }
            "Read" | "Grep" | "Glob" | "LS" | "WebFetch" | "WebSearch" => ToolStep::Read,
            _ => ToolStep::Other,
        },
        "PostToolUseFailure" => ToolStep::Other,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn step(hook: &str, tool: &str, input: &Value) -> Option<ToolStep> {
        tool_step(&RawSignal::Hook {
            name: hook.into(),
            data: json!({ "tool_name": tool, "tool_input": input }),
        })
    }

    #[test]
    fn a_test_runner_is_told_from_a_command_that_only_names_one() {
        for command in [
            "cargo test -p core",
            "cd app && RUST_LOG=debug timeout 300 cargo nextest run",
            "pnpm test",
            "npm run test:unit -- --watch=false",
            "pnpm --silent test",
            "pnpm vitest run a.test.ts",
            "npx jest a",
            "npx playwright test",
            "python3 -m pytest tests",
            ".venv/bin/pytest -q",
            "uv run pytest",
            "go test ./...",
            "./gradlew :app:test",
            "xcodebuild -scheme App test",
            "cargo test 2>&1 | tail -20",
        ] {
            let input = json!({ "command": command });
            let start = step("PreToolUse", "Bash", &input);
            assert_eq!(start, Some(ToolStep::TestsStart), "{command}");
        }
        for command in [
            "cargo build",
            "grep -rn 'cargo test' docs",
            "git commit -m 'run pytest in CI'",
            "npm install jest",
            "cat test/readme",
            "npm run testing-server",
            "ls && echo test",
        ] {
            let input = json!({ "command": command });
            assert_eq!(step("PreToolUse", "Bash", &input), None, "{command}");
            let after = step("PostToolUse", "Bash", &input);
            assert_eq!(after, Some(ToolStep::Other), "{command}");
        }
    }

    #[test]
    fn each_tool_says_what_it_shows_and_no_more() {
        let test = json!({ "command": "pytest" });
        let code = json!({ "file_path": "/a/b.rs" });
        let prose = json!({ "file_path": "/a/README.md" });
        for (hook, tool, input, is) in [
            ("PostToolUse", "Bash", &test, Some(ToolStep::TestsPass)),
            (
                "PostToolUseFailure",
                "Bash",
                &test,
                Some(ToolStep::TestsFail),
            ),
            ("PostToolUse", "Edit", &code, Some(ToolStep::Edit)),
            ("PostToolUse", "Write", &prose, Some(ToolStep::Other)),
            ("PostToolUseFailure", "Edit", &code, Some(ToolStep::Other)),
            ("PostToolUse", "Read", &code, Some(ToolStep::Read)),
            ("PostToolUse", "mcp__x__y", &code, Some(ToolStep::Other)),
            ("PreToolUse", "Edit", &code, None),
            ("Stop", "", &code, None),
        ] {
            assert_eq!(step(hook, tool, input), is, "{hook} {tool}");
        }
        let stopped = RawSignal::Hook {
            name: "PostToolUseFailure".into(),
            data: json!({ "tool_name": "Bash", "tool_input": test, "is_interrupt": true }),
        };
        assert_eq!(tool_step(&stopped), Some(ToolStep::Other));
    }
}
