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
            State::Failed => Some(t!("没过", "failed").to_owned()),
            State::Running | State::Passed => None,
        };
        let words: Vec<String> = how.into_iter().chain(took).collect();
        words.join(" · ")
    }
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
}
