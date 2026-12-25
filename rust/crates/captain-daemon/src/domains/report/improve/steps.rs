//! Steps that agents took again and again in the finished tasks of one repository. Counted each time
//! a task is finished, so this costs nothing; `lessons` asks a model only about what is new here.

use std::sync::Arc;

use captain_core::TaskIntent;
use captain_protocol::CaptainError;

use super::super::{Report, off_thread};
use super::gather::{MOST_TASKS, families, told};

/// Below this, over all tasks, a script is not worth the person's look.
const WORTH_MS: u64 = 10 * 60_000;
/// One turn a run is one command already, such as a build: there are no steps to put together.
const TURNS_EACH: usize = 2;
/// Quoll's own commands: nothing in the repository can replace them. Working a page can be scripted.
const OWN: &str = "capi ";
const PAGE: &str = "capi browser";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The kind of command, the same each time.
    pub name: String,
    pub ms: u64,
    /// Agent runs that took it.
    pub runs: usize,
    /// The same with how some runs began it, for the model. Holds words of agents: data only.
    pub text: String,
}

impl Step {
    /// What was counted, for the person. Time the agents spent looking and thinking is in it, and
    /// "× 50" was read as fifty commands (Mac mini 12/25).
    #[must_use]
    pub fn counted(&self, chinese: bool) -> String {
        let (name, runs, min) = (&self.name, self.runs, self.ms / 60_000);
        if chinese {
            format!("{runs} 次 agent 运行用到 {name}，共 {min} 分钟，包括看和判断的时间")
        } else {
            format!(
                "{name} in {runs} agent runs, {min} minutes in all, looking and judging included"
            )
        }
    }
}

impl Report {
    /// The longest first.
    pub async fn repeated_steps(self: Arc<Self>, task_id: &str) -> Result<Vec<Step>, CaptainError> {
        let id = task_id.to_owned();
        off_thread(move || self.count_steps(&id)).await
    }

    fn count_steps(&self, task_id: &str) -> Result<Vec<Step>, CaptainError> {
        let now = self.rt.clock.now_ms();
        let mut all = Vec::new();
        let beside = self.tasks_beside(task_id)?;
        let done = beside.iter().filter(|t| t.intent == TaskIntent::Done);
        for root in done.take(MOST_TASKS) {
            for t in self.subtree(&root.id)? {
                for run in self.runs_of(&t.task.id)? {
                    all.push(self.turns_of(run, now));
                }
            }
        }
        let mut steps: Vec<Step> = families(&all)
            .into_iter()
            .filter(|(name, f)| {
                f.cost.ms >= WORTH_MS
                    && f.turns >= TURNS_EACH * f.runs
                    && (name == PAGE || !name.starts_with(OWN))
            })
            .map(|(name, f)| Step {
                ms: f.cost.ms,
                runs: f.runs,
                text: told(&name, &f),
                name,
            })
            .collect();
        steps.sort_by_key(|s| std::cmp::Reverse(s.ms));
        Ok(steps)
    }
}
