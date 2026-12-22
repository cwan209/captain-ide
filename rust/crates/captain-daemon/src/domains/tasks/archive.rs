//! Archive and unarchive (§5.9). Archiving takes a subtree's worktrees off the disk and keeps
//! everything in them that is not committed; unarchiving puts it back.

use std::sync::Arc;

use captain_core::TaskTreeParams;
use captain_core::domains::tasks::IdParams;
use captain_protocol::CaptainError;
use serde_json::{Map, Value, json};

use super::{ArchiveParams, Tasks};
use crate::domain::Call;
use crate::run_control::StopOptions;

impl Tasks {
    /// `--stop-runs`: stop every active run in the subtree before archiving it.
    async fn stop_subtree_runs(&self, id: &str) -> Result<(), CaptainError> {
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(id.to_owned()),
                depth: Some(32),
                include_archived: Some(true),
            })
        })?;
        let ids: std::collections::HashSet<String> =
            tree.nodes.into_iter().map(|n| n.task.id).collect();
        for r in self.store.query(captain_core::Core::runs_active)? {
            if r.run.task_id.as_ref().is_some_and(|t| ids.contains(t)) {
                self.rt
                    .run_control()
                    .stop_run(&r.run.id, StopOptions::default())
                    .await?;
            }
        }
        Ok(())
    }

    /// Live runs block it (core checks). Uncommitted work is kept for the unarchive, unless
    /// `--force` says to drop it; work that cannot be kept blocks it.
    pub async fn archive(&self, p: ArchiveParams, call: &Call) -> Result<Value, CaptainError> {
        let dry = call.opts.dry_run;
        let force = p.force == Some(true);
        if p.stop_runs == Some(true) && !dry {
            self.stop_subtree_runs(&p.id).await?;
        }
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
