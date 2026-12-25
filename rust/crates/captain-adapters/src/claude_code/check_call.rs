//! Commands that check the code, as the hooks around them show them. What the daemon saw pass, a
//! verifier need not run again.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::activity::is_test_command;
use super::check_places::{Where, places};
use super::no_tests::ran_no_tests;
use crate::types::{CheckCall, CheckEnd, RawSignal};

/// Checks that are not tests, run as a command: a target named for one, a linter, a compiler.
static CHECKS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?m)(?:^|[;&|(])\s*(?:\w+=[^\s(]*[ \t]+)*(?:(?:g?timeout\s+\S+|time|nice|npx|bunx|uv\s+run|poetry\s+run)\s+)*",
        r"(?:(?:make|just|task|(?:npm|pnpm|yarn|bun)(?:\s+run)?)[ \t]+(?:[^\s;&|]+[ \t]+)*?",
        r"[\w:./-]*(?:test|check|lint|style|verify|fmt|format|build|typecheck)[\w:./-]*",
        r"|cargo\s+(?:\+\S+\s+)?(?:clippy|fmt|check|build)|go\s+(?:vet|build)",
        r"|golangci-lint|eslint|ruff|mypy|pyright|tsc|prettier|flake8|rubocop)(?:\s|[;&|)]|$)"
    ))
    .ok()
});

pub(super) fn is_check(command: &str) -> bool {
    is_test_command(command) || CHECKS.as_ref().is_some_and(|re| re.is_match(command))
}

#[must_use]
pub fn check_call(raw: &RawSignal) -> Option<CheckCall> {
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
    let command = text(input, "command");
    let in_background = |v: &Value| v.get("run_in_background") == Some(&Value::Bool(true));
    if data.get("tool_name").and_then(Value::as_str) != Some("Bash")
        || input.is_some_and(in_background)
        || !is_check(&command)
    {
        return None;
    }
    let Where {
        places,
        edits,
        sure,
        checks,
        again,
    } = places(&command, &text(Some(data), "cwd"), is_check)?;
    let end = match name.as_str() {
        "PreToolUse" => None,
        "PostToolUse" => {
            let response = data.get("tool_response");
            let flag = |key: &str| response.and_then(|r| r.get(key));
            // It goes on in the background, or was stopped: how it ends is not known.
            if flag("backgroundTaskId").is_some_and(|v| !v.is_null())
                || flag("interrupted") == Some(&Value::Bool(true))
            {
                return None;
            }
            let output = [text(response, "stdout"), text(response, "stderr")]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            Some(CheckEnd {
                ok: true,
                sure,
                output,
            })
        }
        "PostToolUseFailure" => Some(CheckEnd {
            ok: false,
            sure,
            output: text(Some(data), "error"),
        }),
        _ => return None,
    };
    let id = text(Some(data), "tool_use_id");
    let run = again.as_deref().unwrap_or(&command);
    let none_ran = end
        .as_ref()
        .is_some_and(|e| e.ok && ran_no_tests(run, &e.output));
    Some(CheckCall {
        key: if id.is_empty() { command.clone() } else { id },
        places,
        edits,
        dir: text(Some(data), "cwd").into(),
        tests: is_test_command(run) && !none_ran,
        again,
        command: if edits { checks } else { command },
        end,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn hook(name: &str, command: &str, response: &Value) -> Option<CheckCall> {
        check_call(&RawSignal::Hook {
            name: name.into(),
            data: json!({
                "tool_name": "Bash", "tool_use_id": "u1", "cwd": "/w",
                "tool_input": { "command": command }, "tool_response": response,
            }),
        })
    }

    #[test]
    fn a_check_is_told_from_other_commands() {
        for command in [
            "make test",
            "make -j4 lint",
            "make test-e2e",
            "cd app && npm run lint",
            "cargo clippy --all-targets",
            "npx tsc --noEmit",
            "go test ./...",
            "golangci-lint run",
        ] {
            assert!(
                hook("PreToolUse", command, &json!(null)).is_some(),
                "{command}"
            );
        }
        for command in [
            "git status",
            "cat Makefile",
            "echo make test",
            "grep -rn eslint .",
            "V=$(capi task get t --json)\ncapi task set t --intent verify",
        ] {
            assert_eq!(hook("PreToolUse", command, &json!(null)), None, "{command}");
        }
    }

    #[test]
    fn a_filter_that_matches_nothing_tests_nothing() {
        let call = |output: &str| {
            let out = json!({ "stdout": output, "stderr": "", "interrupted": false });
            hook("PostToolUse", "cargo test kits_ar_listed", &out).unwrap()
        };
        let result = |n: u8| format!("test result: ok. {n} passed; 0 failed; 0 ignored\n");
        assert!(!call(&result(0)).tests);
        assert!(call(&result(2)).tests);
    }

    #[test]
    fn a_pipe_hides_how_a_check_ended() {
        let out = json!({ "stdout": "ok\n", "stderr": "", "interrupted": false });
        let sure = |command: &str| hook("PostToolUse", command, &out)?.end.map(|e| e.sure);
        assert_eq!(sure("make test"), Some(true));
        assert_eq!(sure("cd a && make test > /tmp/x 2>&1"), Some(true));
        for command in [
            "make test 2>&1 | tail -20",
            "make test; echo done",
            "make test || true",
            "make test &",
            "make test\necho done",
        ] {
            assert_eq!(sure(command), Some(false), "{command}");
        }
    }

    #[test]
    fn one_that_goes_on_or_was_stopped_has_no_end() {
        for response in [
            json!({ "stdout": "", "backgroundTaskId": "b1" }),
            json!({ "stdout": "..", "interrupted": true }),
        ] {
            assert_eq!(hook("PostToolUse", "make test", &response), None);
        }
        let failed = hook("PostToolUseFailure", "make test", &json!(null)).unwrap();
        assert!(!failed.end.unwrap().ok);
    }
}
