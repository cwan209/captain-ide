//! `run.steps` (1.67.0): what an agent said and ran, with how each command ended. Its log was there
//! only as raw bytes, so whoever asked why a check failed had nothing to read (Luke 12/24).

use captain_core::Run;
use captain_protocol::CaptainError;
use captain_protocol::agent_log::{Item, Log};
use serde::{Deserialize, Serialize};

use super::Report;
use crate::clock::{iso_from_ms, ms_from_iso};
use crate::domains::text::clip;

const LAST: usize = 100;
/// Of one text: the wire carries up to a thousand of them.
const MAX_CHARS: usize = 4000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepsParams {
    pub id: String,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Said,
    Ran,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStep {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_cut: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunSteps {
    pub steps: Vec<RunStep>,
    pub earlier: usize,
}

impl Report {
    pub fn steps(&self, p: &StepsParams) -> Result<RunSteps, CaptainError> {
        let run = self.store.query(|c| c.run_get(&p.id))?.run;
        let mut steps = self.told_by(&run).unwrap_or_default();
        let earlier = steps.len().saturating_sub(p.limit.unwrap_or(LAST));
        steps.drain(..earlier);
        Ok(RunSteps { steps, earlier })
    }

    /// From its session file, else from its output: a verifier's is the same kind of log, and
    /// Claude deletes session files after a while.
    fn told_by(&self, run: &Run) -> Option<Vec<RunStep>> {
        let since = ms_from_iso(&run.created_at).unwrap_or_default() / 1000;
        let ended = run.ended_at.as_deref().and_then(ms_from_iso);
        let until = ended.map(|ms| ms / 1000);
        self.read_session(run, |_, log| Some(told(log.as_bytes(), since, until)))
            .filter(|steps| !steps.is_empty())
            .or_else(|| {
                let log = self.rt.config.runs_dir.join(&run.id).join("output.log");
                Some(told(&std::fs::read(log).ok()?, since, None))
            })
    }
}

/// `since`, `until`: a session that was taken up again holds what the runs before and after did too.
fn told(log: &[u8], since: i64, until: Option<i64>) -> Vec<RunStep> {
    let mut read = Log::between(since, until);
    read.push(log);
    // The last line may have no end yet.
    read.push(b"\n");
    read.items.into_iter().map(step).collect()
}

fn step(item: Item) -> RunStep {
    let empty = RunStep {
        kind: Kind::Said,
        text: None,
        tool: None,
        what: None,
        why: None,
        ok: None,
        exit_code: None,
        started_at: None,
        ended_at: None,
        out: None,
        out_cut: None,
    };
    let at = |s: i64| iso_from_ms(s * 1000);
    match item {
        Item::Note(text) => RunStep {
            text: Some(clip(&text, MAX_CHARS)),
            ..empty
        },
        Item::Failed(text) => RunStep {
            kind: Kind::Failed,
            text: Some(clip(&text, MAX_CHARS)),
            ..empty
        },
        Item::Step(s) => {
            let (out, cut) = end_of(&s.out);
            RunStep {
                kind: Kind::Ran,
                exit_code: s.code(),
                what: Some(clip(&s.what, MAX_CHARS)),
                why: s.why,
                ok: s.ok,
                started_at: s.start.map(at),
                ended_at: s.end.map(at),
                out: (!out.is_empty()).then(|| out.to_owned()),
                out_cut: (s.cut || cut).then_some(true),
                tool: Some(s.tool),
                ..empty
            }
        }
    }
}

fn end_of(out: &str) -> (&str, bool) {
    match out.char_indices().rev().nth(MAX_CHARS) {
        Some((at, c)) => (&out[at + c.len_utf8()..], true),
        None => (out, false),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn line(kind: &str, minute: u32, part: &Value) -> String {
        let at = format!("2026-12-24T06:{minute:02}:00.000Z");
        format!(
            "{}\n",
            json!({"type": kind, "timestamp": at, "message": {"content": [part]}})
        )
    }

    #[test]
    fn a_resumed_session_tells_only_what_this_run_did() {
        let call = |id: &str, minute, command: &str| {
            let part = json!({"type": "tool_use", "id": id, "name": "Bash",
                "input": {"command": command}});
            line("assistant", minute, &part)
        };
        let answer = json!({"type": "tool_result", "tool_use_id": "b", "is_error": true,
            "content": format!("Exit code 2\n{}last words", "x".repeat(MAX_CHARS))});
        let log = [
            call("a", 1, "make old"),
            call("b", 10, "make test"),
            line("user", 13, &answer),
            call("c", 14, "sleep 9"),
        ]
        .concat();
        let since = ms_from_iso("2026-12-24T06:05:00.000Z").unwrap() / 1000;
        let steps = told(log.trim_end().as_bytes(), since, None);
        assert_eq!(steps.len(), 2);
        let s = &steps[0];
        assert_eq!((s.ok, s.exit_code), (Some(false), Some(2)));
        assert_eq!(s.what.as_deref(), Some("make test"));
        assert_eq!(s.ended_at.as_deref(), Some("2026-12-24T06:13:00.000Z"));
        let out = s.out.as_deref().unwrap();
        assert!(out.ends_with("last words") && out.chars().count() == MAX_CHARS);
        assert_eq!(s.out_cut, Some(true));
        assert_eq!((steps[1].ok, &steps[1].ended_at), (None, &None));
        assert_eq!(told(log.as_bytes(), 0, None).len(), 3);
        // The run before it, which ended when this one took the session up.
        let before = told(log.as_bytes(), 0, Some(since));
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].what.as_deref(), Some("make old"));
    }
}
