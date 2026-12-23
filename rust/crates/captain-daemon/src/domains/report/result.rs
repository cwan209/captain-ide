//! `task.result` (1.48.0): what a task's agent said when it finished, for the desktop's 结果 tab.
//! Captain records that a task is done and how its check went, but the answer itself, all there is
//! of a task that only finds something out, was in the agent's terminal and nowhere else.

use captain_core::{Run, RunPurpose, RunRole, Task};
use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};

use super::Report;

/// A closing reply is a page at most; a runaway one must not fill the wire.
const MAX_CHARS: usize = 60_000;
/// Of a subtask's: enough to say what it did beside its title.
const MAX_SUBTASK_CHARS: usize = 600;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResultParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskReply {
    pub task_id: String,
    pub run_id: String,
    pub role: RunRole,
    pub model: String,
    pub text: String,
    /// `Some(true)` or absent, never `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_cut: Option<bool>,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskResult {
    pub reply: Option<TaskReply>,
    pub subtasks: Vec<TaskReply>,
}

impl Report {
    pub fn result(&self, p: &ResultParams) -> Result<TaskResult, CaptainError> {
        let tasks = self.subtree(&p.id)?;
        let mut tasks = tasks.iter();
        let Some(root) = tasks.next() else {
            return Ok(TaskResult {
                reply: None,
                subtasks: Vec::new(),
            });
        };
        let mut subtasks = Vec::new();
        for t in tasks.filter(|t| t.depth == 1) {
            subtasks.extend(self.reply_of(&t.task, MAX_SUBTASK_CHARS)?);
        }
        Ok(TaskResult {
            reply: self.reply_of(&root.task, MAX_CHARS)?,
            subtasks,
        })
    }

    fn reply_of(&self, task: &Task, max: usize) -> Result<Option<TaskReply>, CaptainError> {
        let runs = speakers(self.runs_of(&task.id)?, task.picked_run_id.as_deref());
        Ok(runs.into_iter().find_map(|run| {
            let said = self.closing_of(&run)?;
            let (text, text_cut) = cut(said.text, max);
            Some(TaskReply {
                task_id: task.id.clone(),
                run_id: run.id,
                role: run.role,
                model: run.model,
                text,
                text_cut,
                at: said.at,
            })
        }))
    }
}

/// The runs that can speak for a task, newest first. Verifiers and plan checks judge the work, and
/// of an eval's runs only the one the person picked was taken.
fn speakers(runs: Vec<Run>, picked: Option<&str>) -> Vec<Run> {
    let mut runs: Vec<Run> = runs
        .into_iter()
        .filter(|r| {
            matches!(r.role, RunRole::Worker | RunRole::Leader)
                && r.purpose != Some(RunPurpose::PlanCheck)
                && (r.trial_id.is_none() || picked == Some(r.id.as_str()))
        })
        .collect();
    runs.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    runs
}

fn cut(text: String, max: usize) -> (String, Option<bool>) {
    match text.char_indices().nth(max) {
        Some((end, _)) => (text[..end].to_owned(), Some(true)),
        None => (text, None),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn run(id: &str, role: &str, minute: u32, trial: Option<&str>) -> Run {
        let at = format!("2026-12-23T08:{minute:02}:00.000Z");
        serde_json::from_value(json!({
            "id": id, "taskId": "t_a", "role": role, "adapter": "claude-code", "model": "opus",
            "effort": null, "cwd": "/w", "sessionRef": "s1", "resumedFrom": null,
            "state": "exited", "confidence": "certain", "takenOver": false, "lastSignal": null,
            "lastSignalAt": null, "tokensIn": 0, "tokensOut": 0, "costUsd": 0.0,
            "costIsEstimate": false, "ctxTokens": null, "ctxWindow": null, "ctxPct": null,
            "diffStat": null, "exitCode": null, "createdAt": at, "startedAt": at, "endedAt": at,
            "trialId": trial,
        }))
        .unwrap()
    }

    fn order(runs: Vec<Run>, picked: Option<&str>) -> Vec<String> {
        speakers(runs, picked).into_iter().map(|r| r.id).collect()
    }

    #[test]
    fn the_newest_worker_or_leader_speaks_for_the_task() {
        let runs = vec![
            run("r_old", "worker", 1, None),
            run("r_new", "worker", 5, None),
            run("r_check", "verifier", 9, None),
        ];
        assert_eq!(order(runs, None), ["r_new", "r_old"]);
    }

    #[test]
    fn an_eval_speaks_only_through_the_run_that_was_picked() {
        let runs = || {
            vec![
                run("r_first", "worker", 1, None),
                run("r_a", "worker", 2, Some("x_1")),
                run("r_b", "worker", 3, Some("x_1")),
            ]
        };
        assert_eq!(order(runs(), None), ["r_first"]);
        assert_eq!(order(runs(), Some("r_a")), ["r_a", "r_first"]);
        assert_eq!(order(runs(), Some("r_first")), ["r_first"]);
        // Sent back to a worker after the pick: the newer words count.
        let mut more = runs();
        more.push(run("r_fix", "worker", 8, None));
        assert_eq!(order(more, Some("r_a")), ["r_fix", "r_a", "r_first"]);
    }

    #[test]
    fn a_long_reply_is_cut_between_characters() {
        assert_eq!(cut("你好吗".into(), 2), ("你好".into(), Some(true)));
        assert_eq!(cut("你好".into(), 2), ("你好".into(), None));
    }
}
