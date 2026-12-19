//! Merging finished subtasks into their parent's branch (§19.3).

use std::path::Path;
use std::sync::PoisonError;

use captain_core::TaskIntent;
use captain_core::domains::worktrees::MergedParams;
use captain_protocol::CaptainError;

use super::{IntegrationMode, MergeProblem, Worktrees, lock_for};
use crate::domain::BoxFuture;

impl Worktrees {
    /// Merge every finished (done) child of `parent_id` that is not on the parent's branch yet, in
    /// its worktree, one merge commit each (§19.3). A conflict is aborted and reported, never
    /// resolved here.
    pub fn integrate<'a>(
        &'a self,
        parent_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<MergeProblem>, CaptainError>> {
        Box::pin(async move {
            let lock = lock_for(&self.merging, parent_id);
            let _held = lock.lock().await;
            self.do_integrate(parent_id).await
        })
    }

    async fn do_integrate(&self, parent_id: &str) -> Result<Vec<MergeProblem>, CaptainError> {
        if self.mode() == IntegrationMode::Direct {
            return Ok(Vec::new());
        }
        let all = self.store().query(captain_core::Core::worktrees_all)?;
        let mut children = Vec::new();
        for w in all {
            let t = self.task(&w.task_id)?;
            if t.parent_id.as_deref() == Some(parent_id) && t.intent == TaskIntent::Done {
                children.push(w);
            }
        }
        if children.is_empty() {
            return Ok(Vec::new());
        }
        let parent = self.ensure(parent_id).await?;
        let repo = self.repo_for(Some(parent_id)).await?;
        let repo_p = Path::new(&repo);
        let parent_path = Path::new(&parent.path);
        let mut problems = Vec::new();
        for child in children {
            if !self.branch_exists(repo_p, &child.branch).await {
                continue;
            }
            let contained = self
                .raw(
                    repo_p,
                    &[
                        "merge-base",
                        "--is-ancestor",
                        &format!("refs/heads/{}", child.branch),
                        &format!("refs/heads/{}", parent.branch),
                    ],
                )
                .await;
            if contained.code == 0 {
                continue;
            }
            match self.merge_one(parent_path, &child.branch).await {
                None => {
                    let sha = self.g(parent_path, &["rev-parse", "HEAD"]).await?;
                    let p = MergedParams {
                        task_id: child.task_id.clone(),
                        merged_sha: sha.clone(),
                    };
                    self.store()
                        .command_as("system", |c, ctx| c.worktree_merged(ctx, &p))?;
                    tracing::info!(
                        task = child.task_id,
                        into = parent.branch,
                        sha,
                        "subtask merged into its parent branch"
                    );
                }
                Some((conflicts, detail)) => {
                    let p = MergeProblem {
                        task_id: child.task_id.clone(),
                        parent_id: parent_id.to_owned(),
                        branch: child.branch.clone(),
                        into: parent.branch.clone(),
                        conflicts,
                        detail,
                    };
                    let head = self
                        .g(
                            repo_p,
                            &["rev-parse", &format!("refs/heads/{}", child.branch)],
                        )
                        .await?;
                    let into = self
                        .g(
                            repo_p,
                            &["rev-parse", &format!("refs/heads/{}", parent.branch)],
                        )
                        .await?;
                    let key = format!("{}:{head}:{into}", child.task_id);
                    let fresh = self
                        .reported
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(key);
                    if fresh && let Some(f) = self.on_merge_problem.get() {
                        f(&p);
                    }
                    problems.push(p);
                }
            }
        }
        Ok(problems)
    }

    /// One `git merge --no-ff`; `None` when it merged, else the conflicting files and git's output
    /// (the merge is aborted).
    async fn merge_one(&self, cwd: &Path, branch: &str) -> Option<(Vec<String>, String)> {
        // The person's identity when git has one, else a plain Captain one: the merge must not
        // fail for want of user.name on a fresh machine.
        let ident = self.raw(cwd, &["var", "GIT_COMMITTER_IDENT"]).await;
        let mut args: Vec<String> = if ident.code == 0 {
            vec![]
        } else {
            [
                "-c",
                "user.name=Captain",
                "-c",
                "user.email=captain@localhost",
            ]
            .map(str::to_owned)
            .to_vec()
        };
        args.extend([
            "merge".into(),
            "--no-ff".into(),
            "--no-edit".into(),
            // The task title is in the language the person talks to Captain in, not always the
            // repository's (dogfood #305): git's own wording, and the subjects of the commits it
            // brings, which the worker wrote for this repository.
            "--log".into(),
            "-m".into(),
            format!("Merge {branch}"),
            format!("refs/heads/{branch}"),
        ]);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let r = self.raw(cwd, &arg_refs).await;
        if r.code == 0 {
            return None;
        }
        let unmerged = self
            .raw(cwd, &["diff", "--name-only", "--diff-filter=U"])
            .await;
        let conflicts = unmerged
            .stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect();
        let merging = self
            .raw(cwd, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])
            .await;
        if merging.code == 0 {
            self.raw(cwd, &["merge", "--abort"]).await;
        }
        Some((
            conflicts,
            format!("{}{}", r.stdout, r.stderr).trim().to_owned(),
        ))
    }
}
