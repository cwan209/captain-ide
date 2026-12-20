//! Moves and dependencies, whose deadlock refusals name tasks by title.

use std::sync::Arc;

use captain_core::domains::tasks::{AddDepParams, MoveParams};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Tasks;
use crate::domain::{Call, Registry};

impl Tasks {
    /// Moves and dependencies: their deadlock refusals name tasks by title.
    pub(super) fn register_moves(this: &Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(this);
        reg.sync("task.move", move |p: MoveParams, call: &Call| {
            me.store
                .command(call, |c, ctx| c.task_move(ctx, &p))
                .map_err(|e| me.name_deadlocked(e))
        })?;
        let me = Arc::clone(this);
        reg.sync("task.addDep", move |p: AddDepParams, call: &Call| {
            // `added` is core's own; the protocol result is the dep alone (TS strips it).
            let out = me
                .store
                .command(call, |c, ctx| c.task_add_dep(ctx, &p))
                .map_err(|e| me.name_deadlocked(e))?;
            Ok(serde_json::json!({ "dep": out.dep }))
        })?;
        Ok(())
    }

    /// A deadlock refusal names the tasks that could never start by their titles, not raw ids
    /// (desktop acceptance 12/20): the person reads it in the plan view; the ids stay in `data`.
    fn name_deadlocked(&self, mut e: CaptainError) -> CaptainError {
        let ids: Vec<String> = e
            .body
            .data
            .as_ref()
            .and_then(|d| d.get("deadlocked"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            if let Ok(t) = self.store.query(|c| c.task_get(&id)) {
                e.body.message = e
                    .body
                    .message
                    .replace(&id, &format!("\"{}\"", t.task.task.title));
            }
        }
        e
    }
}
