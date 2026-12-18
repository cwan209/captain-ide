//! Cleanup jobs (§5.9): files left to remove after a task delete commits. Bookkeeping, not
//! history: no events, and replay does not rebuild them.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::error::{OrInternal, internal, not_found};
use crate::sql::{execute, query};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CleanupItemKind {
    File,
    Dir,
    Worktree,
    Branch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupItem {
    pub kind: CleanupItemKind,
    /// Path for file/dir/worktree, branch name for branch.
    pub target: String,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupState {
    Pending,
    Done,
    NeedsAttention,
}

impl CleanupState {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Done => "done",
            Self::NeedsAttention => "needs_attention",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupJob {
    pub id: String,
    pub created_at: String,
    pub items: Vec<CleanupItem>,
    pub state: CleanupState,
}

/// One item's outcome: no error means it is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupResult {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportParams {
    pub id: String,
    pub results: Vec<CleanupResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobResult {
    pub job: CleanupJob,
}

fn job_from_row(r: &rusqlite::Row<'_>) -> Result<CleanupJob> {
    let items: String = r.get(2).or_internal()?;
    let state: String = r.get(3).or_internal()?;
    Ok(CleanupJob {
        id: r.get(0).or_internal()?,
        created_at: r.get(1).or_internal()?,
        items: serde_json::from_str(&items).map_err(|_| internal("bad cleanup item"))?,
        state: serde_json::from_value(serde_json::Value::String(state))
            .map_err(|_| internal("bad cleanup_jobs row"))?,
    })
}

const SELECT: &str = "SELECT id, created_at, items, state FROM cleanup_jobs";

fn load_job(conn: &Connection, id: &str) -> Result<CleanupJob> {
    query(
        conn,
        &format!("{SELECT} WHERE id = ?1"),
        &[&id],
        job_from_row,
    )?
    .into_iter()
    .next()
    .ok_or_else(|| not_found(format!("no cleanup job {id}")))
}

pub(crate) fn insert_job(conn: &Connection, job: &CleanupJob) -> Result<()> {
    execute(
        conn,
        "INSERT INTO cleanup_jobs (id, created_at, items, state) VALUES (?1, ?2, ?3, ?4)",
        &[
            &job.id,
            &job.created_at,
            &serde_json::to_string(&job.items).or_internal()?,
            &job.state.as_str(),
        ],
    )
    .map(drop)
}

impl Core {
    /// The daemon reports progress on a cleanup job (§5.9 step 3), item by item, possibly across
    /// a restart.
    pub fn cleanup_report(
        &mut self,
        ctx: &Ctx,
        p: &ReportParams,
    ) -> Result<CommandOutput<JobResult>> {
        self.command("cleanup.report", ctx, p, |tx| {
            let job = load_job(tx.conn, &p.id)?;
            let items: Vec<CleanupItem> = job
                .items
                .iter()
                .map(
                    |it| match p.results.iter().rev().find(|r| r.target == it.target) {
                        None => it.clone(),
                        Some(CleanupResult { error: None, .. }) => CleanupItem {
                            kind: it.kind,
                            target: it.target.clone(),
                            done: true,
                            error: None,
                        },
                        Some(CleanupResult { error: Some(e), .. }) => CleanupItem {
                            done: false,
                            error: Some(e.clone()),
                            ..it.clone()
                        },
                    },
                )
                .collect();
            // Files, worktrees and branches are removed by different daemon domains, one report
            // each: the job needs attention only once every unfinished item has failed.
            let open: Vec<&CleanupItem> = items.iter().filter(|i| !i.done).collect();
            let state = if open.is_empty() {
                CleanupState::Done
            } else if open.iter().all(|i| i.error.is_some()) {
                CleanupState::NeedsAttention
            } else {
                CleanupState::Pending
            };
            execute(
                tx.conn,
                "UPDATE cleanup_jobs SET items = ?1, state = ?2 WHERE id = ?3",
                &[
                    &serde_json::to_string(&items).or_internal()?,
                    &state.as_str(),
                    &job.id,
                ],
            )?;
            Ok(JobResult {
                job: CleanupJob {
                    items,
                    state,
                    ..job
                },
            })
        })
    }

    pub fn cleanup_pending(&self) -> Result<Vec<CleanupJob>> {
        query(
            &self.conn,
            &format!("{SELECT} WHERE state = 'pending' ORDER BY id"),
            &[],
            job_from_row,
        )
    }
}
