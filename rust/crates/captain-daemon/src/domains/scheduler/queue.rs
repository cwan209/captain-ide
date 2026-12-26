//! Which tasks the scheduler may start, and how many agents it still has room for. The watchdog
//! (watchdog.rs) asks the same, to tell a task that waits its turn from one nobody will start.

use std::collections::HashSet;

use captain_core::{Core, RunRecord, RunRole, TaskNode};
use captain_protocol::CaptainError;

use super::stuck::{changed_at, start_blocked};
use super::{Scheduler, busy, unsplit};

impl Scheduler {
    /// Whether it starts tasks by itself (off is manual mode).
    pub(super) const fn enabled(&self) -> bool {
        self.config.enabled
    }

    /// Whether it is starting agents right now. It does so one after another, and a checkout or an
    /// install takes minutes: the others wait their turn.
    pub(super) fn is_starting(&self) -> bool {
        self.passing.try_lock().is_err()
    }

    /// Workers that may still start now.
    pub(super) fn free_slots(&self, active: &[RunRecord]) -> usize {
        let workers = active
            .iter()
            .filter(|r| r.run.role == RunRole::Worker && busy(r.run.state))
            .count();
        self.config.max_workers.saturating_sub(workers)
    }

    /// Every task a pass would start, had it room for all of them.
    pub(super) fn startable(
        &self,
        c: &Core,
        active: &[RunRecord],
    ) -> Result<Vec<TaskNode>, CaptainError> {
        // One worker per task: a reopened task's last session may still be ending, or be the
        // one the person's message resumed.
        let taken: HashSet<&str> = active
            .iter()
            .filter(|r| r.run.role == RunRole::Worker && r.run.trial_id.is_none())
            .filter_map(|r| r.run.task_id.as_deref())
            .collect();
        let mut out = Vec::new();
        for n in c.task_nodes()?.values() {
            let eligible = n.ready
                && !taken.contains(n.task.id.as_str())
                && (n.task.parent_id.is_some()
                    || (n.child_count == 0
                        // One the person started counts once its agent ended before it worked.
                        && (c.approved_from_draft(&n.task.id)?
 || c.waited_for_merge(&n.task.id)?
 || unsplit::failed_start(c, n)?.is_some())))
                && unsplit::not_taken(c, n)?
                && !self.failed_as_it_is(c, &n.task.id)?
                // Its variants compete for it until one is picked (§21.2).
                && !c.trial_active_for_task(&n.task.id)?;
            if eligible {
                out.push(n.clone());
            }
        }
        Ok(out)
    }

    /// Its last start found no network, and the next try is not due.
    pub(super) fn waits_for_network(&self, task_id: &str) -> bool {
        let now = std::time::Instant::now();
        self.leaders.lock().away.waits(task_id, now)
    }

    /// It could not start, and nothing it starts with has changed since.
    fn failed_as_it_is(&self, c: &Core, task_id: &str) -> Result<bool, CaptainError> {
        let changed = changed_at(c, task_id)?;
        // A change that came during the start is older than the card and yet unheard of.
        if let Some(at) = self.lock().failed.get(task_id) {
            return Ok(*at == changed);
        }
        start_blocked(c, task_id, &changed, &self.rt.started_at)
    }

    /// Whether a picked task may still start, now that its turn has come.
    pub(super) fn still_startable(&self, task: &TaskNode) -> Result<bool, CaptainError> {
        self.store.query(|c| {
            let ready = self.startable(c, &c.runs_active()?)?;
            Ok(ready.iter().any(|n| n.task.id == task.task.id))
        })
    }
}
