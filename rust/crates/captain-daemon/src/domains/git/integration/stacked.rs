//! A finished subtask with its own PR is changed again, and finished subtasks are stacked on it.
//! The tree's branch has the old one and theirs, so the change can conflict there. That looked like
//! two PRs whose order somebody must decide; a leader picked the wrong one and merged the upper PRs
//! into the lower (real use, 12/23). The order is settled: the upper one takes the change in.

use std::path::Path;

use captain_core::domains::tasks::LogParams;
use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::Integration;
use crate::domains::git::cmd::{GitOptions, git, git_ok};
use crate::domains::git::ship::again::delivered;
use crate::domains::git::ship::recheck::UNCHECKED;
use crate::domains::git::worktrees::{MergeProblem, Restacked};

/// What a conflict of a subtask with its own PR is about.
pub(super) enum Above {
    /// Its PR is merged, so nothing is left to order: those that conflict with it on GitHub are
    /// looked after there.
    Settled,
    /// Nothing stacked on it.
    Nothing,
    /// A subtask stacked on it that is being worked on: it is looked at again when that finishes.
    Busy,
    /// A finished one, which has to take the change in.
    Conflicts(MergeProblem),
}

/// Those of `passed` that `on` builds on, directly or not, nearest to the bottom first.
fn between<'a>(
    passed: &'a [(Task, Vec<Task>)],
    on: &[Task],
) -> impl Iterator<Item = &'a (Task, Vec<Task>)> {
    let mut wanted: Vec<&str> = on.iter().map(|t| t.id.as_str()).collect();
    let mut found = Vec::new();
    for one in passed.iter().rev() {
        if wanted.contains(&one.0.id.as_str()) {
            wanted.extend(one.1.iter().map(|t| t.id.as_str()));
            found.push(one);
        }
    }
    found.into_iter().rev()
}

impl Integration {
    /// The conflict `p` as one of the subtask above it, which is where it is resolved.
    pub(super) async fn above(&self, p: &MergeProblem) -> Result<Above, CaptainError> {
        let lower = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&lower.id))? else {
            return Ok(Above::Nothing);
        };
        let repo = Path::new(&rec.repo);
        if delivered(&self.worktrees, repo, &p.branch).await? {
            return Ok(Above::Settled);
        }
        let from = format!("refs/heads/{}", p.branch);
        let mut settled = false;
        let mut passed: Vec<(Task, Vec<Task>)> = Vec::new();
        for (upper, on) in self.stack_above(repo, &lower).await? {
            let branch = self.worktrees.branch_of(&upper.id);
            let into = format!("refs/heads/{branch}");
            let tried = self
                .worktrees
                .merged_commit(repo, &into, &from, None, "try")
                .await?;
            if let Err(conflicts) = tried {
                // Finished: taking the change in would open another PR for it, with this one's work
                // inside.
                if delivered(&self.worktrees, repo, &branch).await? {
                    settled = true;
                    continue;
                }
                if upper.intent != TaskIntent::Done {
                    return Ok(Above::Busy);
                }
                for (mid, under) in between(&passed, &on) {
                    if let Some(stop) = self.bring_up(repo, p, mid, under).await? {
                        return Ok(stop);
                    }
                }
                // The one right below it, once that has the change.
                let mut into = p.branch.clone();
                for below in on.iter().map(|t| self.worktrees.branch_of(&t.id)) {
                    let at = format!("refs/heads/{below}");
                    if self.worktrees.is_ancestor(repo, &from, &at).await {
                        into = below;
                        break;
                    }
                }
                return Ok(Above::Conflicts(MergeProblem {
                    task_id: upper.id,
                    branch,
                    into,
                    conflicts,
                    ..p.clone()
                }));
            }
            passed.push((upper, on));
        }
        // It may be the upper one itself that does not take in what is below it: just as settled.
        for below in self.worktrees.stacked_on(repo, &lower).await? {
            let into = self.worktrees.branch_of(&below.id);
            let theirs = format!("refs/heads/{into}");
            if self.worktrees.is_ancestor(repo, &theirs, &from).await
                || delivered(&self.worktrees, repo, &into).await?
            {
                continue;
            }
            let tried = self
                .worktrees
                .merged_commit(repo, &from, &theirs, None, "try")
                .await?;
            if let Err(conflicts) = tried {
                // GitHub's news of the same conflict may have opened it again already.
                if lower.intent != TaskIntent::Done || below.intent != TaskIntent::Done {
                    return Ok(Above::Busy);
                }
                return Ok(Above::Conflicts(MergeProblem {
                    into,
                    conflicts,
                    ..p.clone()
                }));
            }
        }
        // One of them has the change, or got it while git was asked: it comes along with that one.
        if self.worktrees.taken_in(repo, p).await? {
            return Ok(Above::Busy);
        }
        // One above it that is being worked on has its answer to this: the tree's branch still has
        // the old one. A card came 40 s before that was there (real Claude, 12/25).
        let tree = format!("refs/heads/{}", p.into);
        for (t, _) in passed.iter().filter(|(t, _)| t.intent == TaskIntent::Todo) {
            let has = format!("refs/heads/{}", self.worktrees.branch_of(&t.id));
            if !self.worktrees.is_ancestor(repo, &has, &tree).await {
                return Ok(Above::Busy);
            }
        }
        Ok(if settled {
            Above::Settled
        } else {
            Above::Nothing
        })
    }

    /// `mid` takes the change without a conflict, but one above it does not. That one follows `mid`:
    /// given the change alone it would show it in its own PR, and `mid` would never get it (real
    /// use, 12/23). `Some`: what to do instead.
    async fn bring_up(
        &self,
        repo: &Path,
        p: &MergeProblem,
        mid: &Task,
        under: &[Task],
    ) -> Result<Option<Above>, CaptainError> {
        let branch = self.worktrees.branch_of(&mid.id);
        let full = format!("refs/heads/{branch}");
        let from = format!("refs/heads/{}", p.branch);
        if self.worktrees.is_ancestor(repo, &from, &full).await
            || delivered(&self.worktrees, repo, &branch).await?
        {
            return Ok(None);
        }
        if mid.intent != TaskIntent::Done {
            return Ok(Some(Above::Busy));
        }
        let mut below = p.branch.clone();
        for b in under.iter().map(|t| self.worktrees.branch_of(&t.id)) {
            let at = format!("refs/heads/{b}");
            if self.worktrees.is_ancestor(repo, &from, &at).await {
                below = b;
                break;
            }
        }
        let opts = GitOptions {
            network: true,
            ..self.worktrees.git_options(repo)
        };
        let old = Box::pin(git_ok(repo, &["rev-parse", &full], &opts)).await?;
        let other = format!("refs/heads/{below}");
        let message = format!("Merge {below}");
        let new = match self
            .worktrees
            .merged_commit(repo, &old, &other, None, &message)
            .await?
        {
            Ok(new) => new,
            Err(conflicts) => {
                return Ok(Some(Above::Conflicts(MergeProblem {
                    task_id: mid.id.clone(),
                    branch,
                    into: below,
                    conflicts,
                    ..p.clone()
                })));
            }
        };
        let moved = self.worktrees.advance(repo, mid, &full, &old, &new).await?;
        if let Restacked::Busy(why) = moved {
            tracing::warn!(
                task = mid.id,
                why,
                "a change below does not go up the stack"
            );
            return Ok(None);
        }
        let refspec = format!("{full}:{full}");
        let pushed = Box::pin(git(repo, &["push", "origin", &refspec], &opts)).await;
        let sent = if pushed.code == 0 {
            "and pushed".to_owned()
        } else {
            format!("but not pushed: {}", pushed.stderr.trim())
        };
        let note = LogParams {
            id: mid.id.clone(),
            kind: "note".into(),
            text: format!(
                "{below}, which its PR is stacked on, has changed: merged in {sent}. {UNCHECKED}"
            ),
        };
        self.store
            .command_as("system", |c, ctx| c.task_log(ctx, &note))?;
        Ok(None)
    }

    /// The subtasks stacked on `lower`, directly or on one another, nearest first, each with what
    /// it is stacked on.
    async fn stack_above(
        &self,
        repo: &Path,
        lower: &Task,
    ) -> Result<Vec<(Task, Vec<Task>)>, CaptainError> {
        let mut left = Vec::new();
        for t in self.worktrees.other_units(lower)? {
            if t.archived_at.is_none() {
                let on = self.worktrees.stacked_on(repo, &t).await?;
                left.push((t, on));
            }
        }
        let mut found = vec![(lower.clone(), Vec::new())];
        let mut at = 0;
        while let Some(below) = found.get(at).map(|(t, _)| t.id.clone()) {
            let (on_it, others): (Vec<_>, Vec<_>) = left
                .into_iter()
                .partition(|(_, on): &(Task, Vec<Task>)| on.iter().any(|t| t.id == below));
            left = others;
            found.extend(on_it);
            at += 1;
        }
        found.remove(0);
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::domains::asks::Asks;
    use crate::domains::git::worktrees::{WorktreeDeps, Worktrees};
    use crate::testkit::{commit_file, create, init_repo, runtime_at, set_intent, sh_git, store};

    /// Real use, 12/23: the third of three PRs was told to merge the first one, and the second,
    /// which merged without a conflict, never got the change.
    #[tokio::test]
    async fn the_one_in_between_takes_the_change_in_first() {
        let dir = tempfile::tempdir().unwrap();
        let (ws, hub) = (dir.path().join("ws"), dir.path().join("hub.git"));
        init_repo(&ws);
        let at = hub.to_str().unwrap();
        sh_git(&ws, &["init", "-q", "--bare", at]);
        sh_git(&ws, &["remote", "add", "origin", at]);
        sh_git(&ws, &["push", "-q", "origin", "main"]);
        let rt = runtime_at(&dir.path().join("home"));
        let st = store(&rt);
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&st),
            workspace: ws.clone(),
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        // First, so that it stays: each conflict is looked at here, step by step.
        wt.set_on_merge_problem(Arc::new(|_| {}));
        let asks = Asks::new(Arc::clone(&rt), Arc::clone(&st));
        let integ = Integration::new(Arc::clone(&rt), Arc::clone(&st), &wt, asks);
        let root = create(&st, json!({"title": "root", "prPerSubtask": true}));
        let mut stack: Vec<Task> = Vec::new();
        for (title, file) in [("a", "f.txt"), ("b", "g.txt"), ("c", "f.txt")] {
            let t = create(&st, json!({"title": title, "parentId": root.id}));
            if let Some(below) = stack.last() {
                let dep = captain_core::domains::tasks::AddDepParams {
                    blocker_id: below.id.clone(),
                    blocked_id: t.id.clone(),
                };
                st.command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
                    .unwrap();
            }
            let w = wt.ensure(&t.id).await.unwrap();
            commit_file(Path::new(&w.path), file, &format!("{title}\n"));
            set_intent(&st, &t.id, TaskIntent::Done);
            stack.push(t);
        }
        assert!(wt.integrate(&root.id).await.unwrap().is_empty());
        let a = wt.ensure(&stack[0].id).await.unwrap();
        commit_file(Path::new(&a.path), "f.txt", "a again\n");
        let p = wt.integrate(&root.id).await.unwrap().remove(0);

        let branches: Vec<String> = stack.iter().map(|t| wt.branch_of(&t.id)).collect();
        let Above::Conflicts(q) = integ.above(&p).await.unwrap() else {
            panic!("c conflicts");
        };
        assert_eq!((&q.task_id, &q.into), (&stack[2].id, &branches[1]));
        let b = wt.ensure(&stack[1].id).await.unwrap();
        let text = std::fs::read_to_string(Path::new(&b.path).join("f.txt")).unwrap();
        assert_eq!(text, "a again\n");
        let sha = |dir: &Path| sh_git(dir, &["rev-parse", &branches[1]]);
        assert_eq!(sha(&hub), sha(&ws), "pushed");

        // The same seen from c, which has nothing above it.
        let of_c = MergeProblem {
            task_id: stack[2].id.clone(),
            branch: branches[2].clone(),
            ..p
        };
        let Above::Conflicts(q) = integ.above(&of_c).await.unwrap() else {
            panic!("c conflicts");
        };
        assert_eq!((&q.task_id, &q.into), (&stack[2].id, &branches[1]));
        set_intent(&st, &stack[2].id, TaskIntent::Todo);
        assert!(matches!(integ.above(&of_c).await.unwrap(), Above::Busy));

        // c takes it in. Before that is checked, a gets main: c lacks this, and has no conflict.
        let upper = wt.ensure(&stack[2].id).await.unwrap();
        let upper = Path::new(&upper.path);
        sh_git(upper, &["merge", "-q", "-X", "theirs", &branches[1]]);
        commit_file(upper, "f.txt", "a again, and c\n");
        commit_file(Path::new(&a.path), "main.txt", "x\n");
        let p = wt.integrate(&root.id).await.unwrap().remove(0);
        assert_eq!(p.task_id, stack[0].id);
        assert!(matches!(integ.above(&p).await.unwrap(), Above::Busy));
        // With c finished nothing is left to ask.
        set_intent(&st, &stack[2].id, TaskIntent::Done);
        assert!(wt.integrate(&root.id).await.unwrap().is_empty());
        let tree = wt.ensure(&root.id).await.unwrap();
        let has = |f: &str| std::fs::read_to_string(Path::new(&tree.path).join(f)).unwrap();
        assert_eq!(
            (has("f.txt"), has("main.txt")),
            ("a again, and c\n".into(), "x\n".into())
        );
    }
}
