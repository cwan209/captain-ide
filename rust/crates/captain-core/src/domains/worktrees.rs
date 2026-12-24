//! One git worktree per task (§19.3) and the commits found on its branch. Bookkeeping like
//! cleanup jobs: git holds the truth, so these rows carry no events.

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::domains::tasks::{load_task, subtree_ids};
use crate::error::{OrInternal, conflict, internal};
use crate::sql::{execute, object, query, resolve_id};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

/// A task's worktree. `removed_at` set: gone from disk, branch kept for a later run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRecord {
    pub task_id: String,
    pub repo: String,
    pub path: String,
    pub branch: String,
    pub base_sha: String,
    pub created_at: String,
    pub removed_at: Option<String>,
    /// The merge commit this task's branch made on its parent's branch, once merged.
    pub merged_sha: Option<String>,
}

/// A commit found on a task's branch, and the run whose worktree it was found in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCommit {
    pub task_id: String,
    pub sha: String,
    pub run_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordWorktreeParams {
    pub task_id: String,
    pub repo: String,
    pub path: String,
    pub branch: String,
    pub base_sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeResult {
    pub worktree: WorktreeRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskIdParams {
    pub task_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedParams {
    pub task_id: String,
    pub merged_sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitsParams {
    pub task_id: String,
    pub run_id: Option<String>,
    pub shas: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitsChangedParams {
    pub task_id: String,
    pub added: i64,
}

/// A task whose branch was replaced (a trial re-pick, §21.2): its old commits are no longer on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DropCommitsParams {
    pub task_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Added {
    pub added: i64,
}

const SELECT: &str = "SELECT task_id, repo, path, branch, base_sha, created_at, removed_at, merged_sha FROM worktrees";

fn from_row(r: &rusqlite::Row<'_>) -> Result<WorktreeRecord> {
    Ok(WorktreeRecord {
        task_id: r.get(0).or_internal()?,
        repo: r.get(1).or_internal()?,
        path: r.get(2).or_internal()?,
        branch: r.get(3).or_internal()?,
        base_sha: r.get(4).or_internal()?,
        created_at: r.get(5).or_internal()?,
        removed_at: r.get(6).or_internal()?,
        merged_sha: r.get(7).or_internal()?,
    })
}

pub(crate) fn find_worktree(conn: &Connection, task_id: &str) -> Result<Option<WorktreeRecord>> {
    Ok(query(
        conn,
        &format!("{SELECT} WHERE task_id = ?1"),
        &[&task_id],
        from_row,
    )?
    .into_iter()
    .next())
}

/// Worktrees of these tasks, removed ones included (their branches still exist).
pub(crate) fn worktrees_of(conn: &Connection, task_ids: &[String]) -> Result<Vec<WorktreeRecord>> {
    let ids = serde_json::to_string(task_ids).or_internal()?;
    query(
        conn,
        &format!("{SELECT} WHERE task_id IN (SELECT value FROM json_each(?1)) ORDER BY task_id"),
        &[&ids],
        from_row,
    )
}

impl Core {
    /// The daemon made (or re-made) a task's worktree. Re-making after an archive keeps the branch
    /// and its base, so only the path and the removal mark change.
    pub fn worktree_record(
        &mut self,
        ctx: &Ctx,
        p: &RecordWorktreeParams,
    ) -> Result<CommandOutput<WorktreeResult>> {
        self.command("worktree.record", ctx, p, |tx| {
            let task = load_task(tx.conn, &p.task_id)?;
            match find_worktree(tx.conn, &task.id)? {
                None => {
                    execute(
                        tx.conn,
                        "INSERT INTO worktrees (task_id, repo, path, branch, base_sha, created_at, removed_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
                        &[&task.id, &p.repo, &p.path, &p.branch, &p.base_sha, &tx.now()],
                    )?;
                }
                Some(prev) => {
                    if prev.branch != p.branch {
                        return Err(conflict(format!(
                            "task {} already has branch {}, not {}",
                            task.id, prev.branch, p.branch
                        )));
                    }
                    execute(
                        tx.conn,
                        "UPDATE worktrees SET repo = ?1, path = ?2, removed_at = NULL WHERE task_id = ?3",
                        &[&p.repo, &p.path, &task.id],
                    )?;
                }
            }
            let worktree = find_worktree(tx.conn, &task.id)?
                .ok_or_else(|| internal("worktree row vanished"))?;
            Ok(WorktreeResult { worktree })
        })
    }

    /// The worktree directory is gone (archive); the row stays so the branch and base are known.
    /// Returns whether a row changed.
    pub fn worktree_removed(&mut self, ctx: &Ctx, task_id: &str) -> Result<CommandOutput<bool>> {
        let p = TaskIdParams {
            task_id: task_id.to_owned(),
        };
        self.command("worktree.removed", ctx, &p, |tx| {
            let n = execute(
                tx.conn,
                "UPDATE worktrees SET removed_at = ?1 WHERE task_id = ?2 AND removed_at IS NULL",
                &[&tx.now(), &p.task_id],
            )?;
            Ok(n == 1)
        })
    }

    /// A finished subtask's branch was merged into its parent's branch (§19.3).
    pub fn worktree_merged(&mut self, ctx: &Ctx, p: &MergedParams) -> Result<CommandOutput<bool>> {
        self.command("worktree.merged", ctx, p, |tx| {
            let n = execute(
                tx.conn,
                "UPDATE worktrees SET merged_sha = ?1 WHERE task_id = ?2",
                &[&p.merged_sha, &p.task_id],
            )?;
            Ok(n == 1)
        })
    }

    /// Forget every commit recorded for a task, for a branch that was swapped out under it.
    pub fn task_commits_dropped(
        &mut self,
        ctx: &Ctx,
        p: &DropCommitsParams,
    ) -> Result<CommandOutput<Added>> {
        self.command("task.commits_dropped", ctx, p, |tx| {
            let task = load_task(tx.conn, &p.task_id)?;
            let gone = execute(
                tx.conn,
                "DELETE FROM task_commits WHERE task_id = ?1",
                &[&task.id],
            )?;
            Ok(Added {
                added: -i64::try_from(gone).unwrap_or(i64::MAX),
            })
        })
    }

    /// Commits found on a task's branch; ones already known are kept as first recorded.
    pub fn task_commits_scanned(
        &mut self,
        ctx: &Ctx,
        p: &CommitsParams,
    ) -> Result<CommandOutput<Added>> {
        self.command("task.commits_scanned", ctx, p, |tx| {
            let task = load_task(tx.conn, &p.task_id)?;
            let mut added = 0;
            for sha in &p.shas {
                added += execute(
                    tx.conn,
                    "INSERT OR IGNORE INTO task_commits (task_id, sha, run_id, created_at) VALUES (?1, ?2, ?3, ?4)",
                    &[&task.id, sha, &p.run_id, &tx.now()],
                )?;
            }
            Ok(Added {
                added: i64::try_from(added).unwrap_or(i64::MAX),
            })
        })
    }

    /// Says a task's commits changed (`added`, negative when dropped), for clients showing them
    /// (the desktop's code tab); since 1.27. Its own command, after a scan or a drop, so those
    /// stay as the TS core wrote them.
    pub fn task_commits_changed(
        &mut self,
        ctx: &Ctx,
        p: &CommitsChangedParams,
    ) -> Result<CommandOutput<Added>> {
        self.command("task.commits_changed", ctx, p, |tx| {
            let task = load_task(tx.conn, &p.task_id)?;
            tx.emit(
                "task.commits_changed",
                "task",
                &task.id,
                object(json!({ "added": p.added })),
            )?;
            Ok(Added { added: p.added })
        })
    }

    pub fn worktree_for_task(&self, task_id: &str) -> Result<Option<WorktreeRecord>> {
        find_worktree(&self.conn, task_id)
    }

    /// The task whose branch is called `branch`, in whichever repository.
    pub fn task_of_branch(&self, branch: &str) -> Result<Option<String>> {
        let found = query(
            &self.conn,
            &format!("{SELECT} WHERE branch = ?1 ORDER BY created_at DESC LIMIT 1"),
            &[&branch],
            from_row,
        )?;
        Ok(found.into_iter().next().map(|w| w.task_id))
    }

    /// Every task under `ref` (itself included) that has had a worktree.
    pub fn worktrees_in_subtree(&self, r: &str) -> Result<Vec<WorktreeRecord>> {
        let id = resolve_id(&self.conn, IdKind::Task, r)?;
        worktrees_of(&self.conn, &subtree_ids(&self.conn, &id)?)
    }

    pub fn worktrees_all(&self) -> Result<Vec<WorktreeRecord>> {
        query(
            &self.conn,
            &format!("{SELECT} ORDER BY task_id"),
            &[],
            from_row,
        )
    }

    /// A task's commits, oldest first.
    pub fn task_commits(&self, task_id: &str) -> Result<Vec<TaskCommit>> {
        query(
            &self.conn,
            "SELECT task_id, sha, run_id, created_at FROM task_commits WHERE task_id = ?1 ORDER BY created_at, rowid",
            &[&task_id],
            |r| {
                Ok(TaskCommit {
                    task_id: r.get(0).or_internal()?,
                    sha: r.get(1).or_internal()?,
                    run_id: r.get(2).or_internal()?,
                    created_at: r.get(3).or_internal()?,
                })
            },
        )
    }
}
