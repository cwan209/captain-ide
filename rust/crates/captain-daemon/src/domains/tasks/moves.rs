//! Changes of a tree's shape: moves, dependencies, splits and merges. Their deadlock refusals name
//! tasks by title.

use std::sync::Arc;

use captain_core::domains::tasks::{BlockParams, MergeParams, MoveParams, SplitParams};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::{Tasks, input};
use crate::domain::{Call, Registry};

impl Tasks {
    /// What changes a tree's shape.
    pub(super) fn register_moves(this: &Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(this);
        reg.sync("task.move", move |p: MoveParams, call: &Call| {
            me.store
                .command(call, |c, ctx| c.task_move(ctx, &p))
                .map_err(|e| me.name_deadlocked(e))
        })?;
        let me = Arc::clone(this);
        reg.sync("task.addDep", move |p: BlockParams, call: &Call| {
            // `added` is core's own; the protocol result is the dep alone (TS strips it).
            let out = me
                .store
                .command(call, |c, ctx| c.task_block(ctx, &p))
                .map_err(|e| me.name_deadlocked(e))?;
            Ok(serde_json::json!({ "dep": out.dep }))
        })?;
        let me = Arc::clone(this);
        reg.sync("task.split", move |mut p: SplitParams, call: &Call| {
            input::split_off(&mut p, call.caller.kind)?;
            me.store
                .command(call, |c, ctx| c.task_split(ctx, &p))
                .map_err(|e| me.name_deadlocked(e))
        })?;
        let me = Arc::clone(this);
        reg.sync("task.merge", move |mut p: MergeParams, call: &Call| {
            let (gone, into) = me
                .store
                .query(|c| Ok((c.task_get(&p.id)?.task.task, c.task_get(&p.into)?.task.task)))?;
            input::merged(&mut p, call.caller.kind, &gone, &into)?;
            me.store
                .command(call, |c, ctx| c.task_merge(ctx, &p))
                .map_err(|e| me.name_deadlocked(e))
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
