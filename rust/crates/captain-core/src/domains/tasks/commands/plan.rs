//! `plan_approve` and `plan_pick`: a draft tree becomes work, one option of a split wins.

use std::collections::{HashMap, HashSet};

use serde_json::json;

use super::seen::refuse_unseen;
use super::{
    ApproveParams, ApproveResult, PickResult, archive_ids, cas_load, live_runs_in, ord_for,
    remove_dep_row, reopen_above, write_change,
};
use crate::domains::asks::dismiss_open_asks;
use crate::domains::tasks::derive::deadlocked;
use crate::domains::tasks::rows::{all_deps, all_tasks, children_of, load_task, subtree_ids};
use crate::error::{ErrorExt, conflict, forbidden, validation};
use crate::model::{Task, TaskIntent, TaskPhase};
use crate::sql::object;
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

/// Archives what was cancelled while the plan was written and never was work. A task with nothing
/// but such a subtask read as a tree whose work is all finished: approved, it went straight to its
/// check with an empty branch, and no agent had started (real Claude, 12/26).
fn put_away(tx: &mut Tx<'_>, cancelled: &[&Task]) -> Result<()> {
    for t in cancelled {
        let ids = subtree_ids(tx.conn, &t.id)?;
        let mut only_drafts = true;
        for id in &ids {
            only_drafts &= load_task(tx.conn, id)?.phase == TaskPhase::Draft;
        }
        if !only_drafts || !live_runs_in(tx.conn, &ids)?.is_empty() {
            continue;
        }
        let archived = archive_ids(tx, &ids)?;
        // One inside another that was cancelled too.
        if archived.is_empty() {
            continue;
        }
        dismiss_open_asks(tx, &ids, "left out of the plan")?;
        let now = tx.now().to_owned();
        tx.emit(
            "task.archived",
            "task",
            &t.id,
            object(json!({ "ids": archived, "archivedAt": now })),
        )?;
    }
    Ok(())
}

impl Core {
    /// Approve a plan (§5.2, §12): validate the draft part of the subtree and turn it approved in
    /// one transaction. Only drafts change; approved tasks in the subtree are left as they are.
    #[allow(clippy::too_many_lines)]
    pub fn plan_approve(
        &mut self,
        ctx: &Ctx,
        p: &ApproveParams,
    ) -> Result<CommandOutput<ApproveResult>> {
        self.command("plan.approve", ctx, p, |tx| {
            let conn = tx.conn;
            let root = cas_load(conn, &p.id, p.expect_version)?;
            let tasks = all_tasks(conn)?;
            let by_id: HashMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
            let in_subtree: HashSet<String> = subtree_ids(conn, &root.id)?.into_iter().collect();
            let live = |t: &Task| t.archived_at.is_none() && t.intent != TaskIntent::Cancelled;
            let drafts: Vec<&Task> = tasks
                .iter()
                .filter(|t| in_subtree.contains(&t.id) && t.phase == TaskPhase::Draft && live(t))
                .collect();
            if !drafts.is_empty()
                && let Some(seen) = &p.seen
            {
                refuse_unseen(conn, &root, &tasks, &in_subtree, seen)?;
            }
            if drafts.is_empty() {
                return Ok(ApproveResult {
                    approved: Vec::new(),
                    task: root,
                });
            }

            let mut problems: Vec<serde_json::Value> = Vec::new();
            let mut problem = |task_id: &str, kind: &str, message: String| {
                problems.push(json!({ "taskId": task_id, "problem": kind, "message": message }));
            };
            if let Some(parent) = root.parent_id.as_deref().and_then(|p| by_id.get(p))
                && parent.phase == TaskPhase::Draft {
                    problem(
                        &root.id,
                        "parent_is_draft",
                        format!(
                            "its parent {} is still a draft: approve the parent's plan",
                            parent.id
                        ),
                    );
                }
            let has_kids: HashSet<Option<&str>> = tasks
                .iter()
                .filter(|t| live(t))
                .map(|t| t.parent_id.as_deref())
                .collect();
            for t in &drafts {
                if has_kids.contains(&Some(t.id.as_str())) {
                    continue;
                }
                if t.brief.trim().is_empty() {
                    problem(&t.id, "no_brief", format!("\"{}\" has no brief", t.title));
                }
                if t.acceptance.trim().is_empty() {
                    problem(
                        &t.id,
                        "no_acceptance",
                        format!("\"{}\" has no acceptance criteria", t.title),
                    );
                }
            }
            let mut option_parents: Vec<&str> = Vec::new();
            for t in &tasks {
                if in_subtree.contains(&t.id) && t.is_option && live(t)
                    && let Some(pid) = t.parent_id.as_deref()
                        && !option_parents.contains(&pid) {
                            option_parents.push(pid);
                        }
            }
            for id in option_parents {
                if let Some(t) = by_id.get(id) {
                    problem(
                        &t.id,
                        "unpicked_options",
                        format!(
                            "\"{}\" still has plan options to choose from: pick one (capi plan pick)",
                            t.title
                        ),
                    );
                }
            }
            let stuck: HashSet<String> = deadlocked(&tasks, &all_deps(conn)?).into_iter().collect();
            for t in &drafts {
                if stuck.contains(&t.id) {
                    problem(
                        &t.id,
                        "deadlock",
                        format!(
                            "\"{}\" waits on a cycle of dependencies and could never start",
                            t.title
                        ),
                    );
                }
            }
            if !problems.is_empty() {
                let messages: Vec<&str> = problems
                    .iter()
                    .filter_map(|x| x.get("message").and_then(serde_json::Value::as_str))
                    .collect();
                let unpicked = problems
                    .iter()
                    .any(|x| x.get("problem").and_then(serde_json::Value::as_str) == Some("unpicked_options"));
                return Err(validation(format!(
                    "the plan has {} problem(s): {}",
                    problems.len(),
                    messages.join("; ")
                ))
                .hint(if unpicked {
                    "pick one option first (capi plan pick <option> --expect-version <v>), then approve again"
                } else {
                    "fix them (capi task set / task unblock) and approve again"
                })
                .data(json!({ "problems": problems })));
            }

            let given_up: Vec<&Task> = (tasks.iter())
                .filter(|t| in_subtree.contains(&t.id) && t.id != root.id)
                .filter(|t| t.archived_at.is_none() && t.intent == TaskIntent::Cancelled)
                .collect();
            put_away(tx, &given_up)?;
            let drafts: Vec<Task> = drafts.into_iter().cloned().collect();
            let mut approved = Vec::new();
            for t in drafts {
                let after = Task {
                    phase: TaskPhase::Approved,
                    version: t.version + 1,
                    updated_at: tx.now().to_owned(),
                    ..t.clone()
                };
                write_change(tx, "task.updated", &t, &after)?;
                approved.push(t.id.clone());
            }
            reopen_above(tx, &approved)?;
            let task = load_task(tx.conn, &root.id)?;
            Ok(ApproveResult { approved, task })
        })
    }

    /// Pick one plan option (#108): its subtasks move up under the planned task, in place of the
    /// options; every option (the picked one, now empty, included) is archived with its subtree,
    /// so the ones not picked stay readable and can be unarchived. Dependencies between a kept
    /// task and an archived one are removed.
    pub fn plan_pick(&mut self, ctx: &Ctx, p: &ApproveParams) -> Result<CommandOutput<PickResult>> {
        self.command("plan.pick", ctx, p, |tx| {
            let conn = tx.conn;
            let option = cas_load(conn, &p.id, p.expect_version)?;
            let Some(parent_id) = option.parent_id.clone().filter(|_| option.is_option) else {
                return Err(validation(format!("{} is not a plan option", option.id)));
            };
            if option.archived_at.is_some() || option.intent == TaskIntent::Cancelled {
                return Err(conflict(format!(
                    "option {} is archived or cancelled",
                    option.id
                )));
            }
            let options: Vec<Task> = children_of(conn, Some(&parent_id))?
                .into_iter()
                .filter(|t| t.is_option && t.archived_at.is_none())
                .collect();
            let dropped: Vec<String> = options
                .iter()
                .filter(|t| t.id != option.id)
                .map(|t| t.id.clone())
                .collect();

            let mut kept = Vec::new();
            for kid in children_of(conn, Some(&option.id))? {
                if kid.archived_at.is_some() {
                    continue;
                }
                let after = Task {
                    parent_id: Some(parent_id.clone()),
                    // Before the option itself: the kept subtasks take the options' place.
                    ord: ord_for(conn, Some(&parent_id), Some(&option.id), Some(&kid.id))?,
                    version: kid.version + 1,
                    updated_at: tx.now().to_owned(),
                    ..kid.clone()
                };
                write_change(tx, "task.moved", &kid, &after)?;
                kept.push(kid.id.clone());
            }

            let mut gone: HashSet<String> = HashSet::new();
            for o in &options {
                let ids = subtree_ids(conn, &o.id)?;
                let live = live_runs_in(conn, &ids)?;
                if !live.is_empty() {
                    return Err(forbidden(format!("option {} has active runs", o.id))
                        .hint("stop them first")
                        .data(json!({ "runs": live })));
                }
                let archived = archive_ids(tx, &ids)?;
                gone.extend(archived.iter().cloned());
                dismiss_open_asks(tx, &ids, "plan option not picked")?;
                if !archived.is_empty() {
                    let now = tx.now().to_owned();
                    tx.emit(
                        "task.archived",
                        "task",
                        &o.id,
                        object(json!({ "ids": archived, "archivedAt": now })),
                    )?;
                }
            }
            for dep in all_deps(conn)? {
                if gone.contains(&dep.blocker_id) == gone.contains(&dep.blocked_id) {
                    continue;
                }
                remove_dep_row(tx, &dep)?;
            }
            tx.emit(
                "plan.picked",
                "task",
                &parent_id,
                object(json!({
                    "picked": option.id,
                    "title": option.title,
                    "kept": kept,
                    "dropped": dropped,
                })),
            )?;
            Ok(PickResult {
                parent_id,
                kept,
                dropped,
            })
        })
    }
}
