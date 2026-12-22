//! What the diff of a branch that is merged already is compared with.

use std::collections::HashSet;
use std::path::Path;

use captain_core::TaskIntent;
use captain_core::domains::worktrees::WorktreeRecord;
use captain_protocol::CaptainError;

use super::{Code, DiffFile};

/// The desktop app shows this note in the person's language: keep the two alike.
pub const SINCE_MERGE: &str = "merged before: only what changed since then is shown";

impl Code {
    /// What a merged branch changed: from, to, its files, and a note when some are left out. A
    /// subtask is a merge commit in its parent. A whole tree lands on the default branch by
    /// fast-forward (`git/land.rs`), with no commit of its own: `^1` there showed only the last
    /// subtask's files (Mac mini 12/22). What else had landed there since it was cut is in its
    /// branch too, and is not its work.
    pub(super) async fn merged_files(
        &self,
        repo: &str,
        rec: &WorktreeRecord,
        merged: &str,
    ) -> Result<(String, String, Vec<DiffFile>, Option<String>), CaptainError> {
        let task = self.store.query(|c| c.task_get(&rec.task_id))?.task.task;
        if task.parent_id.is_some() {
            let (base, head, note) = self.merged_range(repo, rec, merged).await?;
            let files = self.list_files(repo, &[&base, &head], false).await?;
            return Ok((base, head, files, note));
        }
        let landings = self.worktrees.landings(rec).await?;
        // None on record: merged by hand.
        let base = landings.first().map_or(&rec.base_sha, |(from, _)| from);
        let mut files = self.list_files(repo, &[base, merged], false).await?;
        if landings.len() > 1 {
            let mut own = HashSet::new();
            for (from, to) in &landings {
                let part = self.list_files(repo, &[from, to], false).await?;
                own.extend(part.into_iter().map(|f| f.path));
            }
            files.retain(|f| own.contains(&f.path));
        }
        Ok((base.clone(), merged.to_owned(), files, None))
    }

    /// What a merged subtask changed: from, to, and a note when some of it is left out. Merged
    /// more than once (sent back in between), its last merge commit holds only the last part.
    pub(super) async fn merged_range(
        &self,
        repo: &str,
        rec: &WorktreeRecord,
        merged: &str,
    ) -> Result<(String, String, Option<String>), CaptainError> {
        let base = format!("{merged}^1");
        let last = (base.clone(), merged.to_owned(), None);
        let tip = format!("{merged}^2");
        if self.fork_point(repo, &base, &tip, &rec.base_sha).await == rec.base_sha {
            return Ok(last);
        }
        if self.only_own(repo, rec, &base, &tip).await? {
            let tip = self.g(repo, &["rev-parse", &tip]).await?;
            return Ok((rec.base_sha.clone(), tip, None));
        }
        let own = self.shas(repo, &rec.base_sha, &tip, true).await?;
        let range = format!("{}..{base}", rec.base_sha);
        let args = ["log", "--first-parent", "--merges", "--format=%P", &range];
        let before = self.g(repo, &args).await?;
        let again = before
            .lines()
            .filter_map(|l| l.split(' ').nth(1))
            .any(|p| own.contains(p));
        Ok((last.0, last.1, again.then(|| SINCE_MERGE.to_owned())))
    }

    async fn shas(
        &self,
        cwd: &str,
        from: &str,
        to: &str,
        first_parent: bool,
    ) -> Result<HashSet<String>, CaptainError> {
        let range = format!("{from}..{to}");
        let mut args = vec!["rev-list", range.as_str()];
        if first_parent {
            args.insert(1, "--first-parent");
        }
        Ok(self
            .g(cwd, &args)
            .await?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// Since the task began, its branch took in nothing of its parent's (by a merge or a rebase):
    /// all that differs from its first base is its own work.
    async fn only_own(
        &self,
        cwd: &str,
        rec: &WorktreeRecord,
        parent: &str,
        tip: &str,
    ) -> Result<bool, CaptainError> {
        if !self.contains(cwd, &rec.base_sha, tip).await {
            return Ok(false);
        }
        let line = self.shas(cwd, &rec.base_sha, parent, true).await?;
        let own = self.shas(cwd, &rec.base_sha, tip, false).await?;
        Ok(line.is_disjoint(&own))
    }

    async fn contains(&self, cwd: &str, older: &str, newer: &str) -> bool {
        let args = ["merge-base", "--is-ancestor", older, newer];
        self.raw(cwd, &args, None).await.code == 0
    }

    /// A merged task sent back has commits its merge does not hold.
    pub(super) async fn branch_moved_on(
        &self,
        repo: &str,
        rec: &WorktreeRecord,
        merged: &str,
    ) -> Result<bool, CaptainError> {
        if !self
            .worktrees
            .branch_exists(Path::new(repo), &rec.branch)
            .await
        {
            return Ok(false);
        }
        let tip = format!("refs/heads/{}", rec.branch);
        if self.contains(repo, &tip, merged).await {
            return Ok(false);
        }
        // Only brought up to date with its parent: nothing of its own to show yet.
        let against = self
            .worktrees
            .compared_with(Path::new(repo), &rec.task_id)
            .await?;
        Ok(!self.contains(repo, &tip, &against).await)
    }

    /// The same, edits not committed yet included. Those are looked for only while the task is
    /// open: it costs three more git runs per subtask.
    pub(super) async fn moved_on(
        &self,
        repo: &str,
        rec: &WorktreeRecord,
        merged: &str,
    ) -> Result<bool, CaptainError> {
        if self.branch_moved_on(repo, rec, merged).await? {
            return Ok(true);
        }
        let task = self.store.query(|c| c.task_get(&rec.task_id))?.task.task;
        if matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled)
            || !self.live(Some(rec)).await
        {
            return Ok(false);
        }
        Ok(!self.working_files(&rec.path, "HEAD").await?.0.is_empty())
    }

    /// Where a branch's diff starts, and a note when that leaves out work merged before.
    pub(super) async fn branch_base(
        &self,
        cwd: &str,
        rec: &WorktreeRecord,
        against: &str,
        tip: &str,
        whole: bool,
    ) -> Result<(String, Option<String>), CaptainError> {
        let fork = self.fork_point(cwd, against, tip, &rec.base_sha).await;
        let Some(merged) = rec.merged_sha.as_deref().filter(|_| whole) else {
            return Ok((fork, None));
        };
        let task = self.store.query(|c| c.task_get(&rec.task_id))?.task.task;
        // A tree lands by fast-forward, so its own commits are on the default branch's line.
        if task.parent_id.is_none() {
            if self.contains(cwd, &fork, merged).await {
                let own = self.worktrees.own_work(rec).await?;
                let earlier = !own.landed.is_empty();
                return Ok((own.base, earlier.then(|| SINCE_MERGE.to_owned())));
            }
        } else if self.only_own(cwd, rec, against, tip).await? {
            return Ok((rec.base_sha.clone(), None));
        }
        // Others' work came in since, so the task's own earlier part can't be told apart.
        Ok((fork, Some(SINCE_MERGE.to_owned())))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use captain_core::TaskIntent;
    use captain_core::domains::worktrees::MergedParams;
    use serde_json::json;

    use crate::testkit::{Harness, commit_file, create, set_intent, sh_git};

    #[tokio::test]
    async fn a_tree_that_landed_still_shows_every_file() {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "root"})).id;
        for (title, file) in [("a", "a.txt"), ("b", "b.txt")] {
            let id = create(&h.store, json!({"title": title, "parentId": root})).id;
            let w = h.domains.worktrees.ensure(&id).await.unwrap();
            commit_file(Path::new(&w.path), file, "x\n");
            h.domains.worktrees.scan_commits(&id, None).await.unwrap();
            set_intent(&h.store, &id, TaskIntent::Done);
            h.domains.worktrees.integrate(&root).await.unwrap();
        }
        let own = h
            .store
            .query(|c| c.worktree_for_task(&root))
            .unwrap()
            .unwrap();
        let head = sh_git(Path::new(&own.repo), &["rev-parse", &own.branch]);
        // What `ship.rs` records after the fast-forward.
        let p = MergedParams {
            task_id: root.clone(),
            merged_sha: head,
        };
        h.store
            .command_as("system", |c, ctx| c.worktree_merged(ctx, &p))
            .unwrap();
        let d = h.ok("code.diff", json!({"taskId": root})).await;
        let files: Vec<&str> = d["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["path"].as_str())
            .collect();
        assert_eq!(files, ["a.txt", "b.txt"], "{d}");
    }

    /// (path, added lines) per file of a diff.
    fn files(d: &serde_json::Value) -> Vec<(String, u64)> {
        let f = d["files"].as_array().unwrap().iter();
        f.map(|f| {
            let path = f["path"].as_str().unwrap().to_owned();
            (path, f["additions"].as_u64().unwrap())
        })
        .collect()
    }

    #[tokio::test]
    async fn a_subtask_sent_back_after_its_merge_shows_its_new_work() {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "root"})).id;
        let a = create(&h.store, json!({"title": "a", "parentId": root})).id;
        let b = create(&h.store, json!({"title": "b", "parentId": root})).id;
        let wa = h.domains.worktrees.ensure(&a).await.unwrap();
        let wb = h.domains.worktrees.ensure(&b).await.unwrap();
        for (id, w, file) in [(&b, &wb, "b.txt"), (&a, &wa, "a.txt")] {
            commit_file(Path::new(&w.path), file, "1\n");
            h.domains.worktrees.scan_commits(id, None).await.unwrap();
            set_intent(&h.store, id, TaskIntent::Done);
            h.domains.worktrees.integrate(&root).await.unwrap();
        }
        let diff = async |id: &str| h.ok("code.diff", json!({"taskId": id})).await;
        assert_eq!(diff(&a).await["view"], "merged");

        // Sent back, nothing done yet; then an edit; then a commit.
        set_intent(&h.store, &a, TaskIntent::Todo);
        assert_eq!(diff(&a).await["view"], "merged");
        std::fs::write(Path::new(&wa.path).join("a.txt"), "1\n2\n").unwrap();
        let d = diff(&a).await;
        assert_eq!(d["view"], "worktree", "{d}");
        // All of its own work, and nothing of its sibling's.
        assert_eq!(files(&d), [("a.txt".to_owned(), 2)], "{d}");
        commit_file(Path::new(&wa.path), "a2.txt", "x\n");
        let d = diff(&a).await;
        assert_eq!(
            files(&d),
            [("a.txt".to_owned(), 2), ("a2.txt".to_owned(), 1)]
        );
        assert_eq!(d["note"], json!(null));

        // The parent keeps the merged part as the subtask's and lists the rest as not merged.
        let d = diff(&root).await;
        assert_eq!(d["pending"].as_array().unwrap().len(), 1, "{d}");
        assert_eq!(
            files(&d["pending"][0]),
            [("a.txt".to_owned(), 1), ("a2.txt".to_owned(), 1)]
        );
        assert_eq!(d["files"][0]["tasks"], json!([a]));

        // Merged a second time, still all of it, and the parent marks both files as its work.
        h.domains.worktrees.scan_commits(&a, None).await.unwrap();
        set_intent(&h.store, &a, TaskIntent::Done);
        sh_git(
            Path::new(&wa.path),
            &["commit", "-qam", "two", "--allow-empty"],
        );
        h.domains.worktrees.integrate(&root).await.unwrap();
        let d = diff(&a).await;
        assert_eq!(d["view"], "merged");
        assert_eq!(
            files(&d),
            [("a.txt".to_owned(), 2), ("a2.txt".to_owned(), 1)],
            "{d}"
        );
        let d = diff(&root).await;
        assert_eq!(d["files"][0]["tasks"], json!([a]), "{d}");
        assert_eq!(d["files"][1]["tasks"], json!([a]), "{d}");

        // With the parent's branch merged in, its earlier part can't be told from b's.
        let parent = h
            .store
            .query(|c| c.worktree_for_task(&root))
            .unwrap()
            .unwrap();
        sh_git(
            Path::new(&wa.path),
            &["merge", "-q", "--no-edit", &parent.branch],
        );
        commit_file(Path::new(&wa.path), "a3.txt", "x\n");
        let d = diff(&a).await;
        assert_eq!(files(&d), [("a3.txt".to_owned(), 1)], "{d}");
        assert_eq!(d["note"], super::SINCE_MERGE);
    }

    #[tokio::test]
    async fn a_landed_task_reopened_shows_old_and_new_work() {
        let h = Harness::new(true).await;
        let id = create(&h.store, json!({"title": "solo"})).id;
        let w = h.domains.worktrees.ensure(&id).await.unwrap();
        commit_file(Path::new(&w.path), "a.txt", "1\n");
        let head = sh_git(Path::new(&w.path), &["rev-parse", "HEAD"]);
        sh_git(
            Path::new(&w.path),
            &["update-ref", "refs/heads/main", &head],
        );
        let p = MergedParams {
            task_id: id.clone(),
            merged_sha: head,
        };
        h.store
            .command_as("system", |c, ctx| c.worktree_merged(ctx, &p))
            .unwrap();
        commit_file(Path::new(&w.path), "b.txt", "1\n");
        let d = h.ok("code.diff", json!({"taskId": id})).await;
        assert_eq!(d["view"], "worktree", "{d}");
        assert_eq!(
            files(&d),
            [("a.txt".to_owned(), 1), ("b.txt".to_owned(), 1)]
        );
    }
}
