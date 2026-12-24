//! Work the person asked for "once I have merged that PR". Captain knew the PR and still asked to be
//! told of the merge (real Claude, 12/24). Such a task waits for the merge, not only for the other
//! task to be done, and then starts by itself. What stands in the database decides, so that a merge
//! during a restart is not missed.

use std::collections::HashSet;

use captain_core::domains::tasks::{HistoryParams, LogParams};
use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{Core, Task, TaskDep, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Scheduler;
use crate::clock::ms_from_iso;
use crate::domains::git::land::needs_no_pr;
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::subscriptions::pr_links::prs_in;

/// Begins the note on a task whose turn will not come by itself. Captain reads it.
const NEVER: &str = "Waits for a merge that will not come: ";
/// Shipping opens the PR right after the check; checks of a push can take a while.
const PR_COMES_MS: i64 = 10 * 60_000;

#[derive(Debug, PartialEq, Eq)]
enum Stand {
    Waits,
    Merged,
    Never(&'static str),
}

/// The PRs of `task` and of those under it.
fn prs_under(c: &Core, task: &str) -> Result<Vec<String>, CaptainError> {
    let prs = c.artifact_list(&ArtifactListParams {
        root_id: Some(task.to_owned()),
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    Ok(prs
        .iter()
        .flat_map(|a| prs_in(&a.ref_))
        .map(|(key, _)| key)
        .collect())
}

/// The PRs that bring the work of `task`: its own and those under it, else those of the nearest task
/// above it that has any.
fn prs_of(c: &Core, task: &str) -> Result<Vec<String>, CaptainError> {
    let mut at = Some(task.to_owned());
    while let Some(id) = at {
        let keys = prs_under(c, &id)?;
        if !keys.is_empty() {
            return Ok(keys);
        }
        at = c.task_row(&id)?.parent_id;
    }
    Ok(Vec::new())
}

/// The PRs whose merge a task waits for: their sources are looked at often.
pub fn prs_waited_for(c: &Core) -> Result<HashSet<String>, CaptainError> {
    let mut out = HashSet::new();
    for dep in c.deps_until_merged()? {
        out.extend(prs_of(c, &dep.blocker_id)?);
    }
    Ok(out)
}

fn is_under(c: &Core, task: &str, top: &str) -> Result<bool, CaptainError> {
    let mut at = Some(task.to_owned());
    while let Some(id) = at {
        if id == top {
            return Ok(true);
        }
        at = c.task_row(&id)?.parent_id;
    }
    Ok(false)
}

/// `task` landed without a PR or had nothing for one. Where there is nowhere to open PRs, the whole
/// tree lands at once.
fn went_without_pr(c: &Core, task: &str) -> Result<bool, CaptainError> {
    let mut at = Some(task.to_owned());
    while let Some(id) = at {
        let past = c.task_past(&id)?;
        if (past.iter()).any(|i| i.kind == "task.logged" && needs_no_pr(&i.text)) {
            return Ok(true);
        }
        at = c.task_row(&id)?.parent_id;
    }
    Ok(false)
}

/// The tasks at or under `task` that go out as a PR each and still have none, though there is
/// something to merge. `None` when it has no such tasks at all.
fn without_pr(c: &Core, task: &str) -> Result<Option<Vec<Task>>, CaptainError> {
    let (mut any, mut out) = (false, Vec::new());
    for unit in c.pr_units_of(task)? {
        // One that `task` is inside of goes out later, with more than this in it.
        if !is_under(c, &unit.id, task)? {
            continue;
        }
        any = true;
        if unit.intent != TaskIntent::Cancelled
            && c.worktree_for_task(&unit.id)?.is_some()
            && prs_under(c, &unit.id)?.is_empty()
            && !went_without_pr(c, &unit.id)?
        {
            out.push(unit);
        }
    }
    Ok(any.then_some(out))
}

fn is_old(t: &Task, now_ms: i64) -> bool {
    ms_from_iso(&t.updated_at).is_some_and(|at| now_ms - at > PR_COMES_MS)
}

fn stand(c: &Core, dep: &TaskDep, now_ms: i64) -> Result<Stand, CaptainError> {
    let first = c.task_row(&dep.blocker_id)?;
    match first.intent {
        TaskIntent::Cancelled => return Ok(Stand::Never("it was cancelled")),
        TaskIntent::Done => {}
        _ if first.archived_at.is_some() => return Ok(Stand::Never("it was archived unfinished")),
        _ => return Ok(Stand::Waits),
    }
    let prs = match without_pr(c, &first.id)? {
        // The PRs that are there may all be merged while one could not be opened yet.
        Some(units) if !units.is_empty() => {
            return Ok(if !units.iter().all(|t| is_old(t, now_ms)) {
                Stand::Waits
            } else if units.iter().any(|t| t.id == first.id) {
                Stand::Never("it is done and has no PR")
            } else {
                Stand::Never("a subtask of it has no PR")
            });
        }
        Some(_) => {
            let prs = prs_under(c, &first.id)?;
            if prs.is_empty() {
                return Ok(Stand::Merged);
            }
            prs
        }
        None => prs_of(c, &first.id)?,
    };
    if prs.is_empty() {
        let tree = c.worktree_for_task(&first.id)?;
        // A subtask is merged into the task above it, whose PR is still to come. One in the same
        // tree does not wait for that: the PR waits for it.
        if tree.is_some()
            && let Some(above) = &first.parent_id
            && !is_under(c, &dep.blocked_id, above)?
        {
            let dep = TaskDep {
                blocker_id: above.clone(),
                ..dep.clone()
            };
            return stand(c, &dep, now_ms);
        }
        // Without a repository there is nothing to merge, and Captain may have merged it itself.
        if tree.is_none_or(|w| w.merged_sha.is_some()) {
            return Ok(Stand::Merged);
        }
        return Ok(if is_old(&first, now_ms) {
            Stand::Never("it is done and has no PR")
        } else {
            Stand::Waits
        });
    }
    let mut states = Vec::new();
    for key in &prs {
        states.push(last_seen(c, key)?.map(|s| s.state));
    }
    let all = |over: &[&str]| {
        states
            .iter()
            .all(|s| s.as_deref().is_some_and(|s| over.contains(&s)))
    };
    Ok(if all(&["CLOSED"]) {
        Stand::Never("its PR was closed without a merge")
    } else if all(&["MERGED", "CLOSED"]) {
        Stand::Merged
    } else {
        Stand::Waits
    })
}

/// What Captain reads when such a note is written; `None` for any other.
#[must_use]
pub fn news(event: &Value) -> Option<&str> {
    event
        .pointer("/payload/text")?
        .as_str()
        .filter(|t| t.starts_with(NEVER))
}

fn never(c: &Core, dep: &TaskDep, why: &str) -> Result<String, CaptainError> {
    let (first, then) = (c.task_row(&dep.blocker_id)?, c.task_row(&dep.blocked_id)?);
    Ok(format!(
        "{NEVER}\"{}\" was to start once the PR of \"{}\" is merged, but {why}. It does not start by itself now. Ask the person in one line with `capi captain say` whether they still want it. If they do: `capi task unblock {} {then}`, then `capi run start {then}`; if not, cancel it.",
        then.title,
        first.title,
        first.id,
        then = then.id,
    ))
}

impl Scheduler {
    /// Lets the tasks go whose PR is merged, and says once which will wait in vain.
    pub(super) async fn settle_merges(&self) -> Result<(), CaptainError> {
        let now = self.rt.clock.now_ms();
        let looked = self.store.query(|c| {
            let mut out = Vec::new();
            for dep in c.deps_until_merged()? {
                let then = c.task_row(&dep.blocked_id)?;
                if then.archived_at.is_some() || then.intent != TaskIntent::Todo {
                    continue;
                }
                let note = match stand(c, &dep, now)? {
                    Stand::Waits => continue,
                    Stand::Merged => None,
                    Stand::Never(why) => Some(never(c, &dep, why)?),
                };
                out.push((dep, note));
            }
            Ok::<_, CaptainError>(out)
        })?;
        for (dep, note) in looked {
            let Some(text) = note else {
                tracing::info!(task = dep.blocked_id, after = dep.blocker_id, "merged");
                // A tree whose leader planned it meanwhile has its branch already, without the
                // merged work; its subtasks are cut from that (exploratory TQ76, 12/24).
                if let Some(w) = &self.worktrees
                    && let Err(err) = w.start_from_newest(&dep.blocked_id).await
                {
                    tracing::warn!(task = dep.blocked_id, error = %err, "it starts without what was merged");
                }
                self.store
                    .command_as("system", |c, ctx| c.task_dep_merged(ctx, &dep))?;
                continue;
            };
            let p = HistoryParams {
                id: dep.blocked_id.clone(),
                limit: Some(200),
                ..HistoryParams::default()
            };
            let said = self.store.query(|c| c.task_history(&p))?;
            if said.items.iter().any(|i| i.text.contains(&text)) {
                continue;
            }
            let p = LogParams {
                id: dep.blocked_id,
                kind: "note".into(),
                text,
            };
            self.store
                .command_as("system", |c, ctx| c.task_log(ctx, &p))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "after_merge_tests.rs"]
mod tests;
