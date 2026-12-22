//! Plan checks a daemon restart cut off (P6, 12/22). Only memory knew of them: the plan went from
//! "being checked" to "waits for your approval" with no check done and no word about it. They are
//! kept in `plan-check-in-flight.json` until they end, and the next daemon starts them again. What
//! the first checker already found stays on the nodes, and the new one is told about it.

use std::collections::HashMap;
use std::sync::Arc;

use super::{Check, PlanCheck};
use crate::domains::plans::is_live_node;
use crate::domains::verify::in_flight::Saved;
use crate::run_control::short_id;

/// Checkers started for one check before it is given up: a check that is under way at every crash
/// may be what crashes.
const MAX_RUNS: usize = 4;

impl PlanCheck {
    /// Keep a started check for the next daemon. Not a reshape check: it is a suggestion for a
    /// running tree and comes round again by itself.
    pub(super) fn save(&self, check: &Check) {
        if check.reshape {
            return;
        }
        self.saved.update(|m| {
            let s = m.entry(check.task_id.clone()).or_default();
            s.models = vec![check.model.clone()];
            s.by = Some(check.requester.clone());
            s.runs.push(check.run_id.clone());
        });
    }

    pub(super) async fn check_again(self: Arc<Self>, pending: HashMap<String, Saved>) {
        for (id, saved) in pending {
            let live = self
                .store
                .query(|c| c.task_get(&id))
                .is_ok_and(|t| is_live_node(&t.task));
            if !live {
                self.saved.forget(&id);
                continue;
            }
            let model = saved.models.first().cloned();
            let by = saved.by.clone().unwrap_or_else(|| "system".to_owned());
            let failed = if saved.runs.len() >= MAX_RUNS {
                Some("it was cut off too often".to_owned())
            } else {
                self.note(
                    &id,
                    "plan check cut off by a daemon restart; starting it again",
                );
                self.check(&id, model.clone(), &by)
                    .await
                    .err()
                    .map(|e| e.body.message)
            };
            let Some(why) = failed else { continue };
            tracing::warn!(
                task = id,
                why,
                "a plan check cut off by a restart is not done"
            );
            let check = Check {
                run_id: saved.runs.last().cloned().unwrap_or_default(),
                nodes: std::collections::HashSet::new(),
                findings: 0,
                requester: by,
                model: model.unwrap_or_default(),
                brief: String::new(),
                retried: true,
                done: false,
                reshape: false,
                task_id: id.clone(),
            };
            self.finish(
                &check,
                &format!(
                    "the plan check was cut off by a daemon restart and not finished ({why}): the plan is only partly checked. Check it again: `capi plan check {}`",
                    short_id(&id)
                ),
            );
        }
    }

    /// Who asked, as they are reachable now: after a restart a leader goes on as another run.
    pub(super) fn requester_now(&self, requester: &str) -> String {
        requester
            .strip_prefix("run:")
            .and_then(|run| self.store.query(|c| c.run_carrying_on(run)).ok().flatten())
            .map_or_else(|| requester.to_owned(), |r| format!("run:{}", r.id))
    }
}

#[cfg(test)]
#[path = "restart_tests.rs"]
mod tests;
