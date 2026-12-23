//! Hard limits on what agents may start or create (§10.4), so an agent that splits tasks or starts
//! runs in a loop can't eat the machine and the quota. The person is never limited.

use std::collections::HashMap;
use std::sync::Mutex;

use captain_core::{Core, TaskPhase};
use captain_protocol::{CaptainError, ErrorCode, Role};
use serde_json::json;

use super::plans::top_of;
use super::system::AgentLimits;
use crate::caller::Caller;
use crate::clock::{Clock, iso_from_ms};
use crate::store::Store;

#[derive(Debug)]
pub struct Limiter {
    pub values: AgentLimits,
    clock: Clock,
    spawns: Mutex<HashMap<String, Vec<i64>>>,
}

fn limit(msg: String, hint: &str, which: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Forbidden, msg)
        .with_hint(hint)
        .with_data(json!({ "limit": which }))
}

/// Whether the top-level task above `task_id` (itself for one) is still a draft.
fn draft_tree(c: &Core, task_id: &str) -> Result<bool, CaptainError> {
    let nodes = c.task_nodes()?;
    let top = nodes.get(task_id).and_then(|n| top_of(&nodes, n));
    Ok(top.is_some_and(|t| nodes[&t].task.phase == TaskPhase::Draft))
}

impl Limiter {
    #[must_use]
    pub fn new(values: AgentLimits, clock: Clock) -> Self {
        Self {
            values,
            clock,
            spawns: Mutex::default(),
        }
    }

    /// `run.start` by an agent: at most `spawns_per_minute` in any 60 s. Counted when allowed.
    pub fn spawn(&self, caller: &Caller) -> Result<(), CaptainError> {
        let Some(run) = &caller.run else {
            return Ok(());
        };
        let now = self.clock.now_ms();
        let mut m = self
            .spawns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let recent = m.entry(run.id.clone()).or_default();
        recent.retain(|t| now - t < 60_000);
        if recent.len() >= self.values.spawns_per_minute as usize {
            return Err(limit(
                format!(
                    "run {} started {} runs in the last minute (limit {})",
                    run.id,
                    recent.len(),
                    self.values.spawns_per_minute
                ),
                "wait, or ask the person to start more",
                "spawnsPerMinute",
            ));
        }
        recent.push(now);
        Ok(())
    }

    /// `task.create` by an agent: the new task's depth and the agent's total of created tasks.
    pub fn create_task(
        &self,
        caller: &Caller,
        parent: Option<&str>,
        store: &Store,
        draft: bool,
    ) -> Result<(), CaptainError> {
        if caller.run.is_none() {
            return Ok(());
        }
        if let Some(p) = parent {
            let depth = store.query(|c| c.task_depth(p))? + 1;
            if depth > i64::from(self.values.max_tree_depth) {
                return Err(limit(
                    format!(
                        "a task at depth {depth} is deeper than agents may go (limit {})",
                        self.values.max_tree_depth
                    ),
                    "do the work in this task, or ask the person to restructure the tree",
                    "maxTreeDepth",
                ));
            }
        }
        // Captain is one actor across all its runs and plans for the person all day: a lifetime
        // count locked it out after its eighth task ever. Drafts do nothing until a person
        // approves them, so Captain counts only approved tasks, per hour. Workers and leaders keep
        // the lifetime count: each run is one task's worth of work.
        //
        // The limit is against an agent that goes on by itself, so what the person says starts the
        // count again. Without that a busy hour refused every new request, and the card "may I make
        // one more?" changed nothing when it was answered (real use, 12/23).
        if caller.kind == Role::Captain && draft {
            return Ok(());
        }
        //
        // A plan is the same for whoever writes it: nothing under a draft top-level task runs, and
        // only the person approves that one. A leader could not write a plan of nine subtasks, and
        // the subtasks of an approved plan are not what its leader made on its own.
        let approved = match parent {
            Some(p) if store.query(|c| draft_tree(c, p))? => return Ok(()),
            Some(p) => store.query(|c| c.tree_approved_at(p))?.unwrap_or_default(),
            None => String::new(),
        };
        let told = store
            .query(|c| c.person_last_told(&caller.actor))?
            .unwrap_or_default()
            .max(approved);
        let (made, hint) = if caller.kind == Role::Captain {
            let since = iso_from_ms(self.clock.now_ms() - 3_600_000).max(told);
            (
                store.query(|c| c.count_approved_created_since(&caller.actor, &since))?,
                "create it with `--phase draft`: drafts have no limit and the person approves them; or ask the person (`capi ask create`): once they answer you may go on",
            )
        } else {
            (
                store.query(|c| c.count_created_since(&caller.actor, &told))?,
                "ask (`capi ask create --route-to user`) if the work really needs more tasks: once the person answers you may go on",
            )
        };
        if made >= i64::from(self.values.max_children_per_agent) {
            let hour = if caller.kind == Role::Captain {
                " in the last hour"
            } else {
                ""
            };
            return Err(limit(
                format!(
                    "you created {made} tasks{hour} without a word from the person (limit {})",
                    self.values.max_children_per_agent
                ),
                hint,
                "maxChildrenPerAgent",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
