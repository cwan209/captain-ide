//! Work the person asked for "once I have merged that PR". Captain knew the PR and still asked to be
//! told of the merge (real Claude, 12/24). Such a task waits for the merge, not only for the other
//! task to be done, and then starts by itself. What stands in the database decides, so that a merge
//! during a restart is not missed.

use std::collections::HashSet;
use std::path::Path;

use captain_core::domains::tasks::{HistoryParams, LogParams};
use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{Core, Task, TaskDep, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Scheduler;
use crate::clock::ms_from_iso;
use crate::domains::git::land::needs_no_pr;
use crate::domains::git::worktrees::is_task_branch;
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

/// The PRs of `task` and of those under it, each with the task it belongs to.
pub(super) fn prs_under(c: &Core, task: &str) -> Result<Vec<(String, String)>, CaptainError> {
    let prs = c.artifact_list(&ArtifactListParams {
        root_id: Some(task.to_owned()),
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    Ok(prs
        .iter()
        .flat_map(|a| {
            prs_in(&a.ref_)
                .into_iter()
                .map(|(key, _)| (key, a.task_id.clone()))
        })
        .collect())
}

/// The PRs that bring the work of `task`, each with the task it belongs to: its own and those under
/// it, else those of the nearest task above it that has any.
pub(super) fn prs_of(c: &Core, task: &str) -> Result<Vec<(String, String)>, CaptainError> {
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

/// The PRs of the task whose branch the merged PR `key` went into: they bring its work further.
/// `None` when it went anywhere else, so it is where the person wanted it.
fn carriers(c: &Core, key: &str) -> Result<Option<Vec<String>>, CaptainError> {
    let Some(pr) = last_seen(c, key)?.filter(|s| s.state == "MERGED") else {
        return Ok(None);
    };
    if !is_task_branch(&pr.base_ref) {
        return Ok(None);
    }
    let Some(tree) = (c.worktrees_all()?.into_iter()).find(|w| w.branch == pr.base_ref) else {
        return Ok(None);
    };
    let prs = prs_under(c, &tree.task_id)?;
    Ok(Some(prs.into_iter().map(|(key, _)| key).collect()))
}

/// How the work of the PR `key` stands. GitHub says "merged" also of one that went into the branch
/// of a PR still open below it, and a task that waited for it started without that work (random
/// test, 12/24).
fn reached(c: &Core, key: &str, past: &mut Vec<String>) -> Result<Stand, CaptainError> {
    past.push(key.to_owned());
    match last_seen(c, key)?.map(|s| s.state).as_deref() {
        Some("MERGED") => {}
        Some("CLOSED") => return Ok(Stand::Never("its PR was closed without a merge")),
        _ => return Ok(Stand::Waits),
    }
    let Some(further) = carriers(c, key)? else {
        return Ok(Stand::Merged);
    };
    if further.is_empty() {
        return Ok(Stand::Waits);
    }
    let mut out = Stand::Never("its PR was merged into a branch whose own PR was closed");
    for key in further {
        if past.contains(&key) {
            continue;
        }
        match reached(c, &key, past)? {
            Stand::Waits => return Ok(Stand::Waits),
            Stand::Merged => out = Stand::Merged,
            Stand::Never(_) => {}
        }
    }
    Ok(out)
}

/// The PRs whose merge a task waits for: their sources are looked at often.
pub fn prs_waited_for(c: &Core) -> Result<HashSet<String>, CaptainError> {
    let mut out = HashSet::new();
    for dep in c.deps_until_merged()? {
        for (key, _) in prs_of(c, &dep.blocker_id)? {
            out.extend(carriers(c, &key)?.into_iter().flatten());
            out.insert(key);
        }
    }
    Ok(out)
}

/// So long that its PR should be there.
fn done_long_ago(task: &Task, now_ms: i64) -> bool {
    ms_from_iso(&task.updated_at).is_some_and(|at| now_ms - at > PR_COMES_MS)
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

/// Left undone there, it is not done any more: nothing under a cancelled task starts.
fn in_cancelled_part(c: &Core, task: &Task) -> Result<bool, CaptainError> {
    let mut at = task.parent_id.clone();
    while let Some(id) = at {
        let above = c.task_row(&id)?;
        if above.intent == TaskIntent::Cancelled {
            return Ok(true);
        }
        at = above.parent_id;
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
            && (unit.intent == TaskIntent::Done || !in_cancelled_part(c, &unit)?)
            && c.worktree_for_task(&unit.id)?.is_some()
            && prs_under(c, &unit.id)?.is_empty()
            && !went_without_pr(c, &unit.id)?
        {
            out.push(unit);
        }
    }
    Ok(any.then_some(out))
}

fn stand(c: &Core, dep: &TaskDep, now_ms: i64) -> Result<Stand, CaptainError> {
    let first = c.task_row(&dep.blocker_id)?;
    match first.intent {
        TaskIntent::Cancelled => return Ok(Stand::Never("it was cancelled")),
        TaskIntent::Done => {}
        _ if first.archived_at.is_some() => return Ok(Stand::Never("it was archived unfinished")),
        _ if in_cancelled_part(c, &first)? => {
            return Ok(Stand::Never("the part it is in was cancelled"));
        }
        _ => return Ok(Stand::Waits),
    }
    let prs = match without_pr(c, &first.id)? {
        // The PRs that are there may all be merged while one could not be opened yet.
        Some(units) if !units.is_empty() => {
            return Ok(if !units.iter().all(|t| done_long_ago(t, now_ms)) {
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
        return Ok(if done_long_ago(&first, now_ms) {
            Stand::Never("it is done and has no PR")
        } else {
            Stand::Waits
        });
    }
    let mut stands = Vec::new();
    for (key, _) in &prs {
        stands.push(reached(c, key, &mut Vec::new())?);
    }
    // One that was closed is left out by the person; the others bring the work.
    Ok(if stands.contains(&Stand::Waits) {
        Stand::Waits
    } else if stands.contains(&Stand::Merged) {
        Stand::Merged
    } else {
        stands.swap_remove(0)
    })
}

/// A branch that may have grown since its PRs were merged.
#[derive(Debug, PartialEq, Eq)]
struct Shipped {
    task: String,
    repo: String,
    /// What the merged PRs had last.
    heads: Vec<String>,
}

/// The branches behind the merged PRs of `task`, and its own when a PR above brought it.
fn shipped(c: &Core, task: &str) -> Result<Vec<Shipped>, CaptainError> {
    let mut found: Vec<(String, Vec<String>)> = Vec::new();
    for (key, owner) in prs_of(c, task)? {
        let Some(pr) = last_seen(c, &key)?.filter(|s| s.state == "MERGED") else {
            continue;
        };
        match found.iter_mut().find(|(t, _)| *t == owner) {
            Some((_, heads)) => heads.push(pr.head_sha),
            None => found.push((owner, vec![pr.head_sha])),
        }
    }
    // Without any PR it landed here, and there is nothing to compare with.
    if !found.is_empty() && prs_under(c, task)?.is_empty() {
        let heads = found.iter().flat_map(|(_, h)| h.clone()).collect();
        found.push((task.to_owned(), heads));
    }
    let mut out = Vec::new();
    for (task, heads) in found {
        if let Some(w) = c.worktree_for_task(&task)? {
            let repo = w.repo;
            out.push(Shipped { task, repo, heads });
        }
    }
    Ok(out)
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
    /// Whether the merged PRs of `task` lack work it did since: a finished task that was opened
    /// again is done a moment before its next PR is there, or long before when GitHub is away.
    async fn grew(&self, task: &str) -> Result<bool, CaptainError> {
        let Some(trees) = &self.worktrees else {
            return Ok(false);
        };
        for s in self.store.query(|c| shipped(c, task))? {
            if trees.has_more(Path::new(&s.repo), &s.task, &s.heads).await {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Lets the tasks go whose PR is merged, and says once which will wait in vain.
    pub(super) async fn settle_merges(&self) -> Result<(), CaptainError> {
        let now = self.rt.clock.now_ms();
        let deps = self.store.query(|c| {
            let mut out = Vec::new();
            for dep in c.deps_until_merged()? {
                let then = c.task_row(&dep.blocked_id)?;
                if then.archived_at.is_none() && then.intent == TaskIntent::Todo {
                    out.push((stand(c, &dep, now)?, dep));
                }
            }
            Ok::<_, CaptainError>(out)
        })?;
        let mut looked = Vec::new();
        for (mut how, dep) in deps {
            if how == Stand::Merged && self.off_main(&dep.blocker_id).await? {
                // Another PR is on its way, or the person was asked for one.
                continue;
            }
            if how == Stand::Merged && self.grew(&dep.blocker_id).await? {
                let first = self.store.query(|c| c.task_row(&dep.blocker_id))?;
                how = if done_long_ago(&first, now) {
                    Stand::Never("it has newer work that is in no PR")
                } else {
                    Stand::Waits
                };
            }
            let note = match how {
                Stand::Waits => continue,
                Stand::Merged => None,
                Stand::Never(why) => Some(self.store.query(|c| never(c, &dep, why))?),
            };
            looked.push((dep, note));
        }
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
