//! Archive and unarchive (§5.9). Archiving takes a subtree's worktrees off the disk and keeps
//! everything in them that is not committed; unarchiving puts it back.

use std::sync::Arc;

use captain_core::TaskTreeParams;
use captain_core::domains::tasks::IdParams;
use captain_protocol::CaptainError;
use futures_util::future::join_all;
use serde_json::{Map, Value, json};

use super::{ArchiveParams, Tasks};
use crate::domain::Call;
use crate::run_control::StopOptions;

/// Rounds of stopping agents before an archive gives up on a tree that keeps starting new ones.
const STOP_TRIES: u32 = 5;

impl Tasks {
    fn subtree(&self, id: &str) -> Result<Vec<String>, CaptainError> {
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(id.to_owned()),
                depth: Some(32),
                include_archived: Some(true),
            })
        })?;
        Ok(tree.nodes.into_iter().map(|n| n.task.id).collect())
    }

    fn live_in_subtree(&self, id: &str) -> Result<Vec<String>, CaptainError> {
        let ids = self.subtree(id)?;
        let active = self.store.query(captain_core::Core::runs_active)?;
        Ok(active
            .into_iter()
            .filter(|r| r.run.task_id.as_ref().is_some_and(|t| ids.contains(t)))
            .map(|r| r.run.id)
            .collect())
    }

    /// Live runs block it (core checks) unless `--stop-runs` stops them. Uncommitted work is kept
    /// for the unarchive, unless `--force` says to drop it; work that cannot be kept blocks it.
    pub async fn archive(&self, p: ArchiveParams, call: &Call) -> Result<Value, CaptainError> {
        if call.opts.dry_run {
            // Core refuses live runs, which these would be stopped for.
            if p.stop_runs == Some(true) && !self.live_in_subtree(&p.id)?.is_empty() {
                return self.preview_stopping(&p).await;
            }
            return self.archive_once(p, call).await;
        }
        let _held = self.rt.archiving.hold(self.subtree(&p.id)?);
        if p.stop_runs != Some(true) {
            return self.archive_once(p, call).await;
        }
        // What would refuse it refuses it now, while every agent still runs.
        let state = self.worktrees.inspect(&p.id).await?;
        if p.force != Some(true) {
            self.worktrees.save_dirty(&state, true).await?;
        }
        // An agent the scheduler started meanwhile is one more to stop. Refused for it, the tree
        // was left without its leader and never finished (D16).
        let mut tries = STOP_TRIES;
        loop {
            // All at once: each may take its few seconds to close, and a tree of five kept the
            // person waiting for the sum of them (exploratory test 12/23).
            let live = self.live_in_subtree(&p.id)?;
            let control = self.rt.run_control();
            let stops = live
                .iter()
                .map(|run| control.stop_run(run, StopOptions::default()));
            for stopped in join_all(stops).await {
                stopped?;
            }
            tries -= 1;
            match self.archive_once(p.clone(), call).await {
                Err(_) if tries > 0 && !self.live_in_subtree(&p.id)?.is_empty() => {}
                done => return done,
            }
        }
    }

    async fn preview_stopping(&self, p: &ArchiveParams) -> Result<Value, CaptainError> {
        let state = self.worktrees.inspect(&p.id).await?;
        if p.force != Some(true) {
            self.worktrees.save_dirty(&state, true).await?;
        }
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(p.id.clone()),
                depth: Some(32),
                include_archived: None,
            })
        })?;
        Ok(json!({ "archived": tree.nodes.len(), "worktreesRemoved": state.live.len() }))
    }

    async fn archive_once(&self, p: ArchiveParams, call: &Call) -> Result<Value, CaptainError> {
        let dry = call.opts.dry_run;
        let force = p.force == Some(true);
        let state = self.worktrees.inspect(&p.id).await?;
        let saved = if force {
            Vec::new()
        } else {
            self.worktrees.save_dirty(&state, dry).await?
        };
        let mut extra = Map::new();
        if let Some(f) = p.force {
            extra.insert("force".into(), json!(f));
        }
        if let Some(s) = p.stop_runs {
            extra.insert("stopRuns".into(), json!(s));
        }
        let core_p = IdParams { id: p.id, extra };
        let archived = match self
            .store
            .command(call, |c, ctx| c.task_archive(ctx, &core_p))
        {
            Ok(r) => r.archived.len(),
            Err(e) => {
                self.worktrees.unsave(&saved).await;
                return Err(e);
            }
        };
        let removed = if dry {
            state.live.len()
        } else {
            self.worktrees.remove_subtree(&state).await?
        };
        Ok(json!({ "archived": archived, "worktreesRemoved": removed }))
    }

    /// Worktrees an archive did not get to before the daemon ended: nothing else removes them, and
    /// with its dependencies one can take gigabytes. What is not committed is kept as an archive
    /// keeps it.
    pub(super) async fn finish_archives(&self) -> Result<(), CaptainError> {
        let left = self.store.query(|c| {
            let mut left = Vec::new();
            for w in c.worktrees_all()? {
                if w.removed_at.is_none() && c.task_row(&w.task_id)?.archived_at.is_some() {
                    left.push(w.task_id);
                }
            }
            Ok(left)
        })?;
        for id in left {
            let _held = self.rt.archiving.hold(vec![id.clone()]);
            if let Err(e) = self.finish_archive(&id).await {
                tracing::warn!(task_id = id, error = %e, "worktree of an archived task not removed");
            }
        }
        Ok(())
    }

    async fn finish_archive(&self, id: &str) -> Result<(), CaptainError> {
        let state = self.worktrees.inspect(id).await?;
        self.worktrees.save_dirty(&state, false).await?;
        self.worktrees.remove_subtree(&state).await?;
        Ok(())
    }

    pub async fn unarchive(&self, id: String, call: &Call) -> Result<Value, CaptainError> {
        let core_p = IdParams::new(id);
        let out = self
            .store
            .command(call, |c, ctx| c.task_unarchive(ctx, &core_p))?;
        if !call.opts.dry_run {
            for id in &out.restored {
                if self.worktrees.has_saved(id).await? {
                    // Its worktree now, so the work is there to look at before any run. Not
                    // waited for: preparing a worktree may install dependencies.
                    let (worktrees, id) = (Arc::clone(&self.worktrees), id.clone());
                    tokio::spawn(async move {
                        if let Err(e) = worktrees.ensure(&id).await {
                            tracing::warn!(task_id = id, error = %e, "worktree not made after unarchive");
                        }
                    });
                }
            }
        }
        Ok(json!({ "restored": out.restored.len() }))
    }
}
