//! Steps that agents took again and again in the finished tasks of one repository. Counted each time
//! a task is finished, so this costs nothing; `lessons` asks a model only about what is new here.

use std::sync::Arc;

use captain_core::TaskIntent;
use captain_protocol::CaptainError;

use super::super::{Report, off_thread};
use super::gather::{MOST_TASKS, duration, families, told};

/// Below this, over all tasks, a script is not worth the person's look.
const WORTH_MS: u64 = 10 * 60_000;
/// Quoll's own commands: nothing in the repository can replace them. Working a page can be scripted.
const OWN: &str = "capi ";
const PAGE: &str = "capi browser";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The kind of command, the same each time.
    pub name: String,
    pub ms: u64,
    /// What was counted, for the person.
    pub counted: String,
    /// The same with how some runs began it, for the model. Holds words of agents: data only.
    pub text: String,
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
            .filter(|(name, f)| f.cost.ms >= WORTH_MS && (name == PAGE || !name.starts_with(OWN)))
            .map(|(name, f)| Step {
                ms: f.cost.ms,
                counted: format!(
                    "{name} × {}, {}, ${:.2}",
                    f.runs,
                    duration(f.cost.ms),
                    f.cost.usd
                ),
                text: told(&name, &f),
                name,
            })
            .collect();
        steps.sort_by_key(|s| std::cmp::Reverse(s.ms));
        Ok(steps)
    }
}
