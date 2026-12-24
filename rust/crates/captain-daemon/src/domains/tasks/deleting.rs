//! Deleting a task tree: what it ends, what it leaves and what refuses it.

use std::path::Path;

use captain_core::domains::tasks::DeleteParams;
use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};
use serde_json::Map;

use super::{Tasks, live_runs_hint};
use crate::domain::Call;
use crate::domains::cleanup;
use crate::domains::git::{StillShips, Worktrees, branch_target};
use crate::domains::subscriptions::task_prs::task_prs;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRequest {
    pub id: String,
    pub force: Option<bool>,
    pub delete_branches: Option<bool>,
    pub drop_lessons: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteOut {
    pub tasks: i64,
    pub runs: i64,
    pub bytes_freed: u64,
    pub dirty_worktrees: Vec<String>,
    pub unmerged_branches: Vec<String>,
    pub open_prs: Vec<String>,
    pub repo: Option<String>,
    pub dir: Option<String>,
    pub still_ships: Option<StillShips>,
    pub lessons: i64,
}

impl Tasks {
    /// §5.9: core deletes rows and purges events in one transaction; directories and branches go
    /// after.
    pub async fn delete(&self, p: DeleteRequest, call: &Call) -> Result<DeleteOut, CaptainError> {
        let dry = call.opts.dry_run;
        let mut state = self.worktrees.inspect(&p.id).await?;
        // Which repository it is matters when the workspace holds many (Luke's ~/repos). Read
        // before the delete: afterwards the task is gone.
        let repo = match &state.repo {
            Some(r) => Some(r.clone()),
            None => self.worktrees.repo_of_tree(&p.id).await?,
        };
        let dir = self.worktrees.plain_path_of(&p.id)?;
        let title = self.store.query(|c| c.task_get(&p.id))?.task.task.title;
        let still_ships = self.worktrees.still_ships(&p.id).await?;
        let open_prs = self.open_prs(&p.id)?;
        // A tree without a repository keeps its work only in its directory (§15.2): files there
        // count like uncommitted work.
        if let Some(plain) = state
            .plain
            .clone()
            .filter(|pl| !pl.files.is_empty() && !self.worktrees.is_persons(Path::new(&pl.path)))
        {
            state.dirty.push(plain);
        }
        state.dirty.append(&mut state.saved);
        if !dry {
            Worktrees::refuse_dirty(&state, p.force == Some(true))?;
        }
        // Only --delete-branches removes branches, merged too: they are the person's (12/19).
        let all_branches = p.delete_branches == Some(true);
        let branches = if all_branches {
            [state.merged.as_slice(), &state.unmerged].concat()
        } else {
            Vec::new()
        };
        // Trials go with their task (§21.6): every variant's worktree, and its branch, which only
        // ever held an experiment.
        let trials = self.trials_in(&p.id)?;
        let trial_repo = match (&state.repo, trials.is_empty()) {
            (Some(r), _) => Some(r.clone()),
            (None, false) => self.worktrees.repo_for(Some(&p.id)).await.ok(),
            (None, true) => None,
        };
        let core_p = DeleteParams {
            id: p.id.clone(),
            delete_branches: Some(
                branches
                    .iter()
                    .map(|b| branch_target(state.repo.as_deref(), b))
                    .chain(
                        trials
                            .iter()
                            .map(|(_, b)| branch_target(trial_repo.as_deref(), b)),
                    )
                    .collect(),
            ),
            drop_lessons: p.drop_lessons,
            extra: Map::new(),
        };
        if !dry && !all_branches {
            self.worktrees.keep_subtree_commits(&state).await?;
        }
        let r = self
            .store
            .command(call, |c, ctx| c.task_delete(ctx, &core_p))
            .map_err(live_runs_hint)?;
        let runs_dir = &self.rt.config.runs_dir;
        let bytes_freed = cleanup::bytes_of(&r.log_paths, runs_dir);
        if !dry {
            if let Some(s) = &still_ships {
                self.worktrees.note_still_ships(&title, "deleted", s);
            }
            // Before the job: git refuses to delete a branch a worktree still has checked out.
            // Their rows are gone now, so these are found through the repository, not pinned by
            // row (`remove` does that).
            for (path, _) in &trials {
                let path = Path::new(path);
                if path.exists()
                    && let Err(e) = self.worktrees.remove(path, true).await
                {
                    tracing::warn!(path = %path.display(), error = %e, "trial worktree not removed");
                }
            }
            // Their refs hold what the person was just told would go.
            self.worktrees.drop_kept(&state).await;
            if let Some(job) = &r.cleanup_job_id {
                cleanup::run_cleanups(&self.store, &self.worktrees, runs_dir, Some(job)).await?;
            }
            if let Some(plain) = state
                .plain
                .as_ref()
                .filter(|pl| !self.worktrees.is_persons(Path::new(&pl.path)))
            {
                self.worktrees.remove_plain(Path::new(&plain.path)).await?;
            }
        }
        Ok(DeleteOut {
            tasks: r.tasks,
            runs: r.runs,
            bytes_freed,
            dirty_worktrees: state.dirty.iter().map(|d| d.path.clone()).collect(),
            unmerged_branches: if all_branches {
                Vec::new()
            } else {
                state.unmerged
            },
            open_prs,
            repo,
            dir,
            still_ships,
            lessons: r.lessons,
        })
    }

    /// The PRs of a task's subtree that stay open on GitHub, where nothing here points to them any
    /// more. As last read: one nobody has looked at yet is not among them.
    fn open_prs(&self, id: &str) -> Result<Vec<String>, CaptainError> {
        let prs = self.store.query(|c| task_prs(c, id, &|_| None))?;
        let open = prs
            .items
            .into_iter()
            .filter(|pr| pr.status.as_ref().is_some_and(|s| s.state == "OPEN"));
        Ok(open.map(|pr| pr.url).collect())
    }

    /// Every trial variant's (worktree path, branch) in a task's subtree. Trials are few, so a
    /// walk up from each one is cheaper than listing the subtree.
    fn trials_in(&self, task_ref: &str) -> Result<Vec<(String, String)>, CaptainError> {
        use crate::permissions::ScopeLookup;
        let root = self.store.task(task_ref)?.id;
        let all = self
            .store
            .query(|c| c.trial_list(&captain_core::domains::trials::TrialListParams::default()))?;
        let mut out = Vec::new();
        for t in all {
            let mut cur = Some(t.trial.task_id.clone());
            let mut inside = false;
            while let Some(id) = cur {
                if id == root {
                    inside = true;
                    break;
                }
                cur = self.store.task(&id).ok().and_then(|x| x.parent_id);
            }
            if inside {
                out.extend(t.variants.into_iter().map(|v| (v.worktree_path, v.branch)));
            }
        }
        Ok(out)
    }
}
