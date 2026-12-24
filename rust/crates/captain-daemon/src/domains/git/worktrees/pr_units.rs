//! Trees with one PR per subtask (`Task.pr_per_subtask`, protocol 1.41; Luke 12/22). Each direct
//! subtask of the top-level task, or of a part of it that has the flag as well (Luke 12/24, core
//! `pr_units.rs`), is a unit with its own PR, so its branch must hold its own work and nothing else: it starts from the default branch, or from the branch of the unit it waits for
//! (a stacked PR), never from the parent's branch, which collects every finished subtask. Deeper
//! subtasks still merge into their unit as in any tree. Finished units are merged into the branch of
//! their part and of the top-level task too, which are never pushed: the leader and the last check
//! see the whole there.

use std::path::Path;

use captain_core::{Task, TaskIntent};
use captain_protocol::{CaptainError, ErrorCode};

use super::pin::refs;
use super::{MergeProblem, Worktrees, internal};
use crate::domains::git::land::has_no_origin;
use crate::domains::git::ship::again::delivered;

impl Worktrees {
    /// `task` has its own PR because its tree opens one per subtask.
    pub fn is_pr_unit(&self, task: &Task) -> Result<bool, CaptainError> {
        self.store().query(|c| c.is_pr_unit(task))
    }

    /// The other tasks of `unit`'s tree with a PR of their own, in whichever part they are.
    pub fn other_units(&self, unit: &Task) -> Result<Vec<Task>, CaptainError> {
        let root = self.root_of(&unit.id)?;
        let mut units = self.store().query(|c| c.pr_units_of(&root.id))?;
        units.retain(|t| t.id != unit.id);
        Ok(units)
    }

    /// The units `unit` waits for, in the order they are named: its own blockers, then those of the
    /// parts it is in. Waiting for something inside another unit is waiting for that unit's branch,
    /// and waiting for a part is waiting for everything in it.
    fn waits_for(&self, unit: &Task) -> Result<Vec<Task>, CaptainError> {
        let others = self.other_units(unit)?;
        let mut found: Vec<Task> = Vec::new();
        let mut at = Some(unit.id.clone());
        while let Some(id) = at {
            let got = self.store().query(|c| c.task_get(&id))?;
            for id in got.blockers {
                for t in self.store().query(|c| c.pr_units_of(&id))? {
                    if others.iter().any(|o| o.id == t.id) && !found.iter().any(|f| f.id == t.id) {
                        found.push(t);
                    }
                }
            }
            at = got.task.task.parent_id;
        }
        Ok(found)
    }

    /// The units `unit` waits for that its PR stacks on, nearest first; one that another of them
    /// already contains is left out.
    pub async fn stacked_on(&self, repo: &Path, unit: &Task) -> Result<Vec<Task>, CaptainError> {
        let mut found: Vec<Task> = Vec::new();
        for t in self.waits_for(unit)? {
            if t.intent != TaskIntent::Cancelled
                && self.branch_exists(repo, &self.branch_of(&t.id)).await
            {
                found.push(t);
            }
        }
        let mut out = Vec::new();
        for t in &found {
            let mut inside = false;
            for other in found.iter().filter(|o| o.id != t.id) {
                inside |= self
                    .contains(repo, &self.branch_of(&other.id), &self.branch_of(&t.id))
                    .await
                    // Two branches at the same commit contain each other: keep the first.
                    && (!self
                        .contains(repo, &self.branch_of(&t.id), &self.branch_of(&other.id))
                        .await
                        || out.iter().any(|o: &Task| o.id == other.id));
            }
            if !inside {
                out.push(t.clone());
            }
        }
        Ok(out)
    }

    /// The parent's branch or another of its subtasks has all of `p`'s commits by now: it comes
    /// along with that one, whose own merge is looked at by itself.
    pub async fn taken_in(&self, repo: &Path, p: &MergeProblem) -> Result<bool, CaptainError> {
        if self.contains(repo, &p.into, &p.branch).await {
            return Ok(true);
        }
        for w in self.store().query(captain_core::Core::worktrees_all)? {
            let t = self.task(&w.task_id)?;
            if t.id != p.task_id
                && t.parent_id.as_ref() == Some(&p.parent_id)
                && t.archived_at.is_none()
                && t.intent != TaskIntent::Cancelled
                && self.contains(repo, &w.branch, &p.branch).await
                // Two branches at the same commit contain each other.
                && !self.contains(repo, &p.branch, &w.branch).await
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `branch` has every commit of `other`.
    async fn contains(&self, repo: &Path, branch: &str, other: &str) -> bool {
        let (b, o) = (
            format!("refs/heads/{branch}"),
            format!("refs/heads/{other}"),
        );
        self.is_ancestor(repo, &o, &b).await
    }

    /// The task's branch has commits that its PR did not have when it was at `head`. Commits that
    /// somebody pushed to the PR, or that are unknown here, do not make it so.
    pub async fn ahead_of_pr(&self, repo: &Path, task_id: &str, head: &str) -> bool {
        let tip = format!("refs/heads/{}", self.branch_of(task_id));
        let r = self
            .raw(repo, &["merge-base", "--is-ancestor", &tip, head])
            .await;
        // 0: `head` has all of the branch. Above 1: git does not know one of them.
        r.code == 1
    }

    /// Whether the merge commit `made` came to origin's branch `into` only after the PRs of `into` had
    /// been merged, which ended at `heads`. `false` when git cannot tell.
    pub async fn merged_too_late(
        &self,
        repo: &Path,
        into: &str,
        made: &str,
        heads: &[String],
    ) -> bool {
        for sha in heads.iter().map(String::as_str).chain([made]) {
            let commit = format!("{sha}^{{commit}}");
            if self.raw(repo, &["cat-file", "-e", &commit]).await.code != 0 {
                let _ = self.fetch_branch(repo, into).await;
                break;
            }
        }
        let mut late = false;
        for head in heads {
            let inside = ["merge-base", "--is-ancestor", made, head];
            match self.raw(repo, &inside).await.code {
                0 => return false,
                1 => late = true,
                _ => {}
            }
        }
        late
    }

    pub(in crate::domains::git) async fn is_ancestor(
        &self,
        repo: &Path,
        older: &str,
        newer: &str,
    ) -> bool {
        let r = self
            .raw(repo, &["merge-base", "--is-ancestor", older, newer])
            .await;
        r.code == 0
    }

    /// The commit a unit's branch starts at; `None` when `task` is cut like any other. A
    /// repository with nowhere to open PRs lands the whole tree at once, so its subtasks build on
    /// each other.
    pub(super) async fn unit_cut(
        &self,
        repo: &Path,
        task: &Task,
    ) -> Result<Option<String>, CaptainError> {
        if !self.is_pr_unit(task)? || has_no_origin(self, repo).await? {
            return Ok(None);
        }
        let on = self.stacked_on(repo, task).await?;
        if on.is_empty() {
            return self.fresh_default_sha(repo).await.map(Some);
        }
        let mut tips = Vec::new();
        for t in &on {
            let branch = self.branch_of(&t.id);
            let tip = format!("refs/heads/{branch}");
            tips.push((branch, self.g(repo, &["rev-parse", &tip]).await?));
        }
        let mut cut = self.joined(repo, &tips).await?;
        if cut.is_err() {
            let mut open = Vec::new();
            for tip in &tips {
                if !delivered(self, repo, &tip.0).await? {
                    open.push(tip.clone());
                }
            }
            if open.len() < tips.len() {
                cut = self
                    .joined(repo, &self.on_default(repo, open).await?)
                    .await?;
            }
        }
        cut.map(Some).map_err(|(branch, files)| {
            CaptainError::new(
                ErrorCode::Conflict,
                format!(
                    "this task waits for several subtasks whose branches conflict: {branch} does not merge ({})",
                    files.join(", ")
                ),
            )
            .with_hint(
                "put those subtasks in order (`capi task block <first> <second>`), then reopen the second and tell its worker to merge the first one's branch",
            )
        })
    }

    /// What is `open` with the default branch in place of the units merged there. A squash merge
    /// has their work as one new commit, so an open branch that took it in conflicts with their old
    /// commits: the next subtask could not start, and the person got a card (real Claude, 12/23).
    async fn on_default(
        &self,
        repo: &Path,
        mut open: Vec<(String, String)>,
    ) -> Result<Vec<(String, String)>, CaptainError> {
        let sha = self.fresh_default_sha(repo).await?;
        let mut has = false;
        for (_, tip) in &open {
            has |= self.is_ancestor(repo, &sha, tip).await;
        }
        if !has {
            open.push((self.default_branch(repo).await, sha));
        }
        Ok(open)
    }

    /// One commit with all of `tips` (a branch's name and commit), or the first that does not merge
    /// and its files.
    async fn joined(
        &self,
        repo: &Path,
        tips: &[(String, String)],
    ) -> Result<Result<String, (String, Vec<String>)>, CaptainError> {
        let mut sha = String::new();
        for (branch, tip) in tips {
            if sha.is_empty() {
                sha.clone_from(tip);
                continue;
            }
            // Its own worktree does not exist before its branch does.
            let message = format!("Merge {branch}");
            match self.merged_commit(repo, &sha, tip, None, &message).await? {
                Ok(new) => sha = new,
                Err(files) => return Ok(Err((branch.clone(), files))),
            }
        }
        Ok(Ok(sha))
    }

    /// A merge of `other` into `sha` that no branch points at yet, made without a working tree, or
    /// the files in conflict. `base`: what both sides are compared with, when git's own choice (their
    /// newest shared commit) is not the right one.
    pub(in crate::domains::git) async fn merged_commit(
        &self,
        repo: &Path,
        sha: &str,
        other: &str,
        base: Option<&str>,
        message: &str,
    ) -> Result<Result<String, Vec<String>>, CaptainError> {
        // `merge-tree --merge-base` needs git 2.40 and Apple shipped 2.39 for years: a throwaway
        // commit with `other`'s files right on top of `base` makes git choose that base itself.
        let theirs = match base {
            None => other.to_owned(),
            Some(b) => {
                let files = format!("{other}^{{tree}}");
                let mut args = self.ident(repo).await;
                args.extend(["commit-tree", &files, "-p", b, "-m", "base"].map(str::to_owned));
                self.g(repo, &refs(&args)).await?
            }
        };
        let merge = [
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            sha,
            &theirs,
        ];
        let r = self.raw(repo, &merge).await;
        let mut lines = r.stdout.lines();
        let tree = lines.next().unwrap_or_default();
        match r.code {
            0 => {}
            1 => {
                return Ok(Err(lines
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect()));
            }
            _ => {
                return Err(internal(format!(
                    "git merge-tree failed ({}): {}",
                    r.code,
                    r.stderr.trim()
                )));
            }
        }
        let mut args = self.ident(repo).await;
        args.extend(
            ["commit-tree", tree, "-p", sha, "-p", other, "-m", message].map(str::to_owned),
        );
        self.g(repo, &refs(&args)).await.map(Ok)
    }

    /// The default branch's plain name, as a PR's base.
    pub async fn default_branch(&self, repo: &Path) -> String {
        let full = self.local_default_ref(repo).await;
        let theirs = self.remote_ref(repo, "").await;
        // GitHub does not know "origin/main".
        full.strip_prefix("refs/heads/")
            .or_else(|| full.strip_prefix(theirs.as_str()))
            .unwrap_or(&full)
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use captain_core::domains::tasks::AddDepParams;
    use captain_core::{TaskPatch, UpdateParams};
    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::store::Store;
    use crate::testkit::{commit_file, create, init_repo, runtime_at, set_intent, sh_git, store};

    struct Tree {
        _dir: tempfile::TempDir,
        repo: PathBuf,
        store: Arc<Store>,
        worktrees: Arc<Worktrees>,
        root: Task,
    }

    impl Tree {
        fn new(origin: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("ws");
            init_repo(&repo);
            if origin {
                let url = "https://github.com/acme/app.git";
                sh_git(&repo, &["remote", "add", "origin", url]);
            }
            let rt = runtime_at(&dir.path().join("home"));
            let store = store(&rt);
            let worktrees = Worktrees::new(WorktreeDeps {
                store: Arc::clone(&store),
                workspace: repo.clone(),
                worktrees_dir: dir.path().join("home/worktrees"),
                git_env: None,
                on_removed: None,
                integration: None,
            });
            let root = create(&store, json!({"title": "root", "prPerSubtask": true}));
            Self {
                _dir: dir,
                repo,
                store,
                worktrees,
                root,
            }
        }

        fn task(&self, title: &str, parent: &Task, after: &[&Task]) -> Task {
            let t = create(&self.store, json!({"title": title, "parentId": parent.id}));
            for b in after {
                let dep = AddDepParams {
                    blocker_id: b.id.clone(),
                    blocked_id: t.id.clone(),
                };
                self.store
                    .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
                    .unwrap();
            }
            t
        }

        /// Runs the task: its worktree, one file, done. Returns the files it was cut with.
        async fn work(&self, t: &Task, file: &str, text: &str) -> Vec<String> {
            let w = self.worktrees.ensure(&t.id).await.unwrap();
            let had = files(Path::new(&w.path));
            assert_eq!(
                sh_git(Path::new(&w.path), &["rev-parse", "HEAD"]),
                w.base_sha
            );
            commit_file(Path::new(&w.path), file, text);
            set_intent(&self.store, &t.id, TaskIntent::Done);
            had
        }

        async fn below(&self, t: &Task) -> Vec<String> {
            let on = self.worktrees.stacked_on(&self.repo, t).await.unwrap();
            on.into_iter().map(|t| t.title).collect()
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        sh_git(dir, &["ls-files", "*.txt"])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[tokio::test]
    async fn a_unit_starts_from_what_it_waits_for_and_nothing_else() {
        let tree = Tree::new(true);
        let a = tree.task("a", &tree.root, &[]);
        let b = tree.task("b", &tree.root, &[]);
        let c = tree.task("c", &tree.root, &[&a, &b]);
        let d = tree.task("d", &tree.root, &[&a, &c]);
        assert!(tree.work(&a, "a.txt", "a\n").await.is_empty());
        // The leader's branch has a by now; b's PR must not.
        assert!(
            tree.worktrees
                .integrate(&tree.root.id)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(tree.work(&b, "b.txt", "b\n").await.is_empty());
        assert_eq!(tree.work(&c, "c.txt", "c\n").await, ["a.txt", "b.txt"]);
        // c already contains a.
        assert_eq!(tree.below(&d).await, ["c"]);
        assert_eq!(
            tree.work(&d, "d.txt", "d\n").await,
            ["a.txt", "b.txt", "c.txt"]
        );
        // All of it still comes together on the top-level task's branch.
        assert!(
            tree.worktrees
                .integrate(&tree.root.id)
                .await
                .unwrap()
                .is_empty()
        );
        let root = tree.worktrees.ensure(&tree.root.id).await.unwrap();
        assert_eq!(files(Path::new(&root.path)).len(), 4);
    }

    /// Mac mini 12/23: the sibling's PR was squash-merged, the next subtask changed the same lines on
    /// top of it, and its leader was sent to resolve a conflict GitHub did not have.
    #[tokio::test]
    async fn a_sibling_that_was_squash_merged_is_no_conflict() {
        let tree = Tree::new(true);
        let a = tree.task("a", &tree.root, &[]);
        let b = tree.task("b", &tree.root, &[]);
        tree.work(&a, "same.txt", "one\ntwo\nthree\n").await;
        let all = tree.worktrees.integrate(&tree.root.id).await.unwrap();
        assert!(all.is_empty(), "{all:?}");
        let squash = ["merge", "--squash", &tree.worktrees.branch_of(&a.id)];
        sh_git(&tree.repo, &squash);
        sh_git(&tree.repo, &["commit", "-q", "-m", "a (#1)"]);
        assert_eq!(
            tree.work(&b, "same.txt", "one\n2\nthree\n").await,
            ["same.txt"]
        );
        let all = tree.worktrees.integrate(&tree.root.id).await.unwrap();
        assert!(all.is_empty(), "{all:?}");
        let root = tree.worktrees.ensure(&tree.root.id).await.unwrap();
        let now = std::fs::read_to_string(Path::new(&root.path).join("same.txt")).unwrap();
        assert_eq!(now, "one\n2\nthree\n");
    }

    /// Mac mini 12/23: a subtask added to a tree whose PRs had all been merged, after another
    /// tree's PR had changed the same lines, went back to its leader for four files in conflict.
    #[tokio::test]
    async fn a_subtask_added_after_all_was_merged_and_changed_again_is_no_conflict() {
        let tree = Tree::new(true);
        let a = tree.task("a", &tree.root, &[]);
        let b = tree.task("b", &tree.root, &[&a]);
        let c = tree.task("c", &tree.root, &[]);
        let land = |t: &Task| {
            sh_git(
                &tree.repo,
                &["merge", "--squash", &tree.worktrees.branch_of(&t.id)],
            );
            sh_git(&tree.repo, &["commit", "-q", "-m", &t.title]);
        };
        commit_file(&tree.repo, "same.txt", "zero\n");
        tree.work(&a, "same.txt", "one\ntwo\nthree\n").await;
        tree.work(&b, "same.txt", "one\nTWO\nthree\n").await;
        tree.worktrees.integrate(&tree.root.id).await.unwrap();
        land(&a);
        sh_git(
            &tree.repo,
            &["checkout", &tree.worktrees.branch_of(&b.id), "--", "."],
        );
        sh_git(&tree.repo, &["commit", "-q", "-m", "b"]);
        commit_file(&tree.repo, "same.txt", "one\nTWO, others\nthree\n");
        commit_file(&tree.repo, "same.txt", "one\nTWO, others\nthree\nfour\n");
        tree.work(&c, "same.txt", "one\nTWO, others\n3\nfour\n")
            .await;
        let all = tree.worktrees.integrate(&tree.root.id).await.unwrap();
        assert!(all.is_empty(), "{all:?}");
        let root = tree.worktrees.ensure(&tree.root.id).await.unwrap();
        let now = std::fs::read_to_string(Path::new(&root.path).join("same.txt")).unwrap();
        assert_eq!(now, "one\nTWO, others\n3\nfour\n");
    }

    #[tokio::test]
    async fn a_real_conflict_after_a_squash_merge_is_still_one() {
        let tree = Tree::new(true);
        let a = tree.task("a", &tree.root, &[]);
        let b = tree.task("b", &tree.root, &[]);
        let c = tree.task("c", &tree.root, &[]);
        tree.work(&a, "a.txt", "a\n").await;
        tree.work(&b, "same.txt", "b\n").await;
        tree.worktrees.integrate(&tree.root.id).await.unwrap();
        sh_git(
            &tree.repo,
            &["merge", "--squash", &tree.worktrees.branch_of(&a.id)],
        );
        sh_git(&tree.repo, &["commit", "-q", "-m", "a (#1)"]);
        tree.work(&c, "same.txt", "c\n").await;
        let all = tree.worktrees.integrate(&tree.root.id).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].conflicts, ["same.txt"]);
    }

    #[tokio::test]
    async fn a_merged_blocker_is_taken_from_the_default_branch() {
        let tree = Tree::new(true);
        let a = tree.task("a", &tree.root, &[]);
        let b = tree.task("b", &tree.root, &[]);
        tree.work(&a, "same.txt", "one\n").await;
        sh_git(
            &tree.repo,
            &["merge", "--squash", &tree.worktrees.branch_of(&a.id)],
        );
        sh_git(&tree.repo, &["commit", "-q", "-m", "a (#1)"]);
        assert_eq!(tree.work(&b, "same.txt", "two\n").await, ["same.txt"]);
        let w = &tree.worktrees;
        let tip = |t: &Task| {
            let sha = sh_git(&tree.repo, &["rev-parse", &tree.worktrees.branch_of(&t.id)]);
            (tree.worktrees.branch_of(&t.id), sha)
        };
        let both = w.joined(&tree.repo, &[tip(&a), tip(&b)]).await.unwrap();
        assert_eq!(
            both,
            Err((tree.worktrees.branch_of(&b.id), vec!["same.txt".to_owned()]))
        );
        // b has all of the default branch: nothing to add to it.
        let open = w.on_default(&tree.repo, vec![tip(&b)]).await.unwrap();
        assert_eq!(open, [tip(&b)]);
        commit_file(&tree.repo, "later.txt", "x\n");
        let open = w.on_default(&tree.repo, vec![tip(&b)]).await.unwrap();
        let cut = w.joined(&tree.repo, &open).await.unwrap().unwrap();
        let has = sh_git(&tree.repo, &["ls-tree", "--name-only", &cut]);
        assert!(has.contains("later.txt") && has.contains("same.txt"));
        let same = sh_git(&tree.repo, &["show", &format!("{cut}:same.txt")]);
        assert_eq!(same, "two");
        // All of them merged: the default branch itself.
        let open = w.on_default(&tree.repo, Vec::new()).await.unwrap();
        let cut = w.joined(&tree.repo, &open).await.unwrap().unwrap();
        assert_eq!(cut, sh_git(&tree.repo, &["rev-parse", "HEAD"]));
    }

    /// Exploratory 12/23: the card about the lower one stayed after the upper one had resolved it.
    #[tokio::test]
    async fn what_the_upper_one_resolved_is_no_problem_of_the_lower_one() {
        let tree = Tree::new(true);
        let a = tree.task("a", &tree.root, &[]);
        let b = tree.task("b", &tree.root, &[&a]);
        tree.work(&a, "a.txt", "a\n").await;
        tree.work(&b, "same.txt", "b\n").await;
        let integrate = || tree.worktrees.integrate(&tree.root.id);
        assert!(integrate().await.unwrap().is_empty());
        let at = tree.worktrees.ensure(&a.id).await.unwrap().path;
        commit_file(Path::new(&at), "same.txt", "a\n");
        let all = integrate().await.unwrap();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].task_id, a.id);

        let at = tree.worktrees.ensure(&b.id).await.unwrap().path;
        let merge = [
            "merge",
            "-q",
            "-X",
            "ours",
            "--no-edit",
            &tree.worktrees.branch_of(&a.id),
        ];
        sh_git(Path::new(&at), &merge);
        assert!(integrate().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn work_inside_a_unit_builds_on_it_and_waits_for_the_other_unit() {
        let tree = Tree::new(true);
        let a = tree.task("a", &tree.root, &[]);
        let inner = tree.task("inner", &a, &[]);
        assert!(!tree.worktrees.is_pr_unit(&inner).unwrap());
        assert!(!tree.worktrees.is_pr_unit(&tree.root).unwrap());
        assert!(tree.work(&inner, "inner.txt", "i\n").await.is_empty());
        tree.worktrees.integrate(&a.id).await.unwrap();
        let b = tree.task("b", &tree.root, &[&inner]);
        assert_eq!(tree.below(&b).await, ["a"]);
        assert_eq!(tree.work(&b, "b.txt", "b\n").await, ["inner.txt"]);
    }

    #[tokio::test]
    async fn units_in_different_parts_stack_on_each_other() {
        let tree = Tree::new(true);
        let part = |title: &str, after: &[&Task]| {
            let t = tree.task(title, &tree.root, after);
            let p = UpdateParams {
                id: t.id.clone(),
                expect_version: t.version,
                patch: TaskPatch {
                    pr_per_subtask: Some(true),
                    ..TaskPatch::default()
                },
            };
            let set = tree
                .store
                .command_as("user", |c, ctx| c.task_update(ctx, &p));
            set.unwrap();
            t
        };
        let build = part("build", &[]);
        let a = tree.task("a", &build, &[]);
        let b = tree.task("b", &build, &[&a]);
        let check = part("check", &[]);
        let c = tree.task("c", &check, &[&a]);
        let last = part("last", &[&build]);
        let d = tree.task("d", &last, &[]);
        assert!(
            !tree
                .worktrees
                .is_pr_unit(&tree.worktrees.task(&build.id).unwrap())
                .unwrap()
        );
        assert!(tree.work(&a, "a.txt", "a\n").await.is_empty());
        assert_eq!(tree.work(&b, "b.txt", "b\n").await, ["a.txt"]);
        // It waits for one task of another part: that one's work and no more, before the part is done.
        assert_eq!(tree.below(&c).await, ["a"]);
        assert_eq!(tree.work(&c, "c.txt", "c\n").await, ["a.txt"]);
        // Its part waits for the whole other part, whose last one has all of it.
        assert_eq!(tree.below(&d).await, ["b"]);
        assert_eq!(tree.work(&d, "d.txt", "d\n").await, ["a.txt", "b.txt"]);
        // It all comes together part by part.
        for p in [&build, &check, &last] {
            let left = tree.worktrees.integrate(&p.id).await.unwrap();
            assert!(left.is_empty(), "{left:?}");
            set_intent(&tree.store, &p.id, TaskIntent::Done);
        }
        let left = tree.worktrees.integrate(&tree.root.id).await.unwrap();
        assert!(left.is_empty(), "{left:?}");
        let root = tree.worktrees.ensure(&tree.root.id).await.unwrap();
        assert_eq!(files(Path::new(&root.path)).len(), 4);
        // Cancelling a part says nothing about a branch that is never pushed.
        assert_eq!(tree.worktrees.still_ships(&build.id).await.unwrap(), None);
    }

    #[tokio::test]
    async fn conflicting_blockers_refuse_the_cut_and_leave_nothing_behind() {
        let tree = Tree::new(true);
        let a = tree.task("a", &tree.root, &[]);
        let b = tree.task("b", &tree.root, &[]);
        let c = tree.task("c", &tree.root, &[&a, &b]);
        tree.work(&a, "same.txt", "a\n").await;
        tree.work(&b, "same.txt", "b\n").await;
        let e = tree.worktrees.ensure(&c.id).await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert!(e.to_string().contains("same.txt"), "{e}");
        assert!(
            !tree
                .worktrees
                .branch_exists(&tree.repo, &tree.worktrees.branch_of(&c.id))
                .await
        );
    }

    #[tokio::test]
    async fn with_no_origin_subtasks_build_on_each_other_as_ever() {
        let tree = Tree::new(false);
        let a = tree.task("a", &tree.root, &[]);
        let b = tree.task("b", &tree.root, &[]);
        tree.work(&a, "a.txt", "a\n").await;
        assert_eq!(tree.work(&b, "b.txt", "b\n").await, ["a.txt"]);
    }
}
