//! The repository's own checks, which run before a verifier starts (`verdict.checks`).

use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::Value;

use crate::store::model::unix_seconds;
use crate::{t, tf};

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum State {
    #[default]
    Waiting,
    Running,
    Passed,
    Failed,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Check {
    pub command: String,
    pub state: State,
    started_at: Option<String>,
    ended_at: Option<String>,
    pub output: String,
}

impl Check {
    /// What a failed command's verdict tells: "`make test` failed:", then what it printed.
    #[must_use]
    pub fn of_verdict(summary: &str) -> Option<Self> {
        let (command, output) = summary.strip_prefix('`')?.split_once("` failed:")?;
        Some(Self {
            command: command.to_owned(),
            state: State::Failed,
            output: output.trim().to_owned(),
            ..Self::default()
        })
    }

    /// Whether `self` is the failure that `other` tells of, not one of another round.
    #[must_use]
    pub fn same_failure(&self, other: &Self) -> bool {
        self.state == State::Failed
            && self.command == other.command
            && self.output.trim() == other.output
    }

    /// What it printed, and how it ended where the daemon wrote that under it.
    #[must_use]
    pub fn said(&self) -> (&str, Option<String>) {
        let (before, last) = self.output.rsplit_once('\n').unwrap_or(("", &self.output));
        let ended = (self.state == State::Failed)
            .then(|| ending(last))
            .flatten();
        match ended {
            Some(words) => (before.trim_end(), Some(words)),
            None => (&self.output, None),
        }
    }

    /// When it started, in seconds since 1970.
    #[must_use]
    pub fn began(&self) -> Option<i64> {
        self.started_at.as_deref().and_then(unix_seconds)
    }

    /// `1 分 20 秒`, up to now for the one that runs; for the others what they ended with.
    #[must_use]
    pub fn at_the_right(&self, now_s: i64) -> String {
        let ended = self.ended_at.as_deref().and_then(unix_seconds);
        let end = ended.or((self.state == State::Running).then_some(now_s));
        let took = self.began().zip(end).map(|(a, b)| lasted(b - a));
        let how = match self.state {
            State::Waiting => Some(t!("还没开始", "not started").to_owned()),
            State::Failed => {
                let failed = t!("没过", "failed").to_owned();
                Some(match self.said().1 {
                    Some(ended) => format!("{failed} · {ended}"),
                    None => failed,
                })
            }
            State::Running | State::Passed => None,
        };
        let words: Vec<String> = how.into_iter().chain(took).collect();
        words.join(" · ")
    }
}

/// The daemon's own last line of a failed command (`verify/shell.rs`), in the app's words.
fn ending(line: &str) -> Option<String> {
    let said = line.strip_prefix('(')?.strip_suffix(')')?;
    if let Some(code) = said.strip_prefix("exit code ") {
        let code: i32 = code.parse().ok()?;
        return Some(tf!("退出码 {code}", "exit code {code}"));
    }
    let after = said.strip_prefix("timed out after ")?.strip_suffix(" s")?;
    let after = lasted(after.parse().ok()?);
    Some(tf!("超过 {after}，被停下", "stopped after {after}"))
}

/// `verdict.checks`'s answer. An older daemon has no such method: nothing to show.
#[must_use]
pub fn checks(answer: &Result<Value, CaptainError>) -> Option<Vec<Check>> {
    let items = answer.as_ref().ok()?.get("commands")?;
    serde_json::from_value(items.clone()).ok()
}

/// How long something took: `45 秒`, `1 分 20 秒`, `2 小时 5 分`.
#[must_use]
pub fn lasted(s: i64) -> String {
    let s = s.max(0);
    let (h, m, left) = (s / 3600, s / 60 % 60, s % 60);
    match s {
        0..60 => tf!("{s} 秒", "{s} s"),
        60..3600 => tf!("{m} 分 {left} 秒", "{m} min {left} s"),
        _ => tf!("{h} 小时 {m} 分", "{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_command_says_how_long_it_took_or_has_run() {
        let answer = Ok(json!({"commands": [
            {"command": "make lint", "state": "passed", "startedAt": "2026-12-24T06:00:00Z",
             "endedAt": "2026-12-24T06:00:45Z", "output": "ok"},
            {"command": "make test", "state": "running", "startedAt": "2026-12-24T06:00:45Z",
             "endedAt": null, "output": ""},
            {"command": "make e2e", "state": "waiting", "startedAt": null, "endedAt": null,
             "output": ""}]}));
        let now = unix_seconds("2026-12-24T06:02:05Z").unwrap();
        let all = checks(&answer).unwrap();
        let words: Vec<String> = all.iter().map(|c| c.at_the_right(now)).collect();
        assert_eq!(words, ["45 秒", "1 分 20 秒", "还没开始"]);
        assert_eq!(lasted(2 * 3600 + 300), "2 小时 5 分");
    }

    #[test]
    fn a_failure_tells_how_it_ended_apart_from_what_it_printed() {
        let c =
            Check::of_verdict("`make test` failed:\nFAILED (errors=1)\n\n(exit code 2)").unwrap();
        assert_eq!(c.command, "make test");
        assert_eq!(c.said(), ("FAILED (errors=1)", Some("退出码 2".to_owned())));
        assert_eq!(c.at_the_right(0), "没过 · 退出码 2");
        let silent = Check::of_verdict("`test -f x` failed:\n(timed out after 90 s)").unwrap();
        assert_eq!(silent.said().0, "");
        assert_eq!(silent.at_the_right(0), "没过 · 超过 1 分 30 秒，被停下");
        // Printed by the command itself, and it passed.
        let mut passed = silent.clone();
        passed.state = State::Passed;
        assert_eq!(passed.said(), ("(timed out after 90 s)", None));
        assert_eq!(Check::of_verdict("not on its branch"), None);
    }

    #[test]
    fn another_rounds_failure_is_not_this_one() {
        let told = Check::of_verdict("`make` failed:\nb\n(exit code 2)").unwrap();
        let mut kept = told.clone();
        assert!(kept.same_failure(&told));
        kept.output = "a\n(exit code 2)".into();
        assert!(!kept.same_failure(&told));
    }
}
