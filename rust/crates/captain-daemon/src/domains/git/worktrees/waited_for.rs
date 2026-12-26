//! A task that waits for another starts once that one is done, but done is not merged: its PR waits
//! for a review, or Captain could not land it. The branch is then cut without that work, while the
//! brief lists it as done, and the agent built on what was not there without a word (exploratory
//! TQ35, 12/23). It is told what is missing and where it is.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::{Remote, Worktrees};
use crate::domains::git::land::has_no_origin;
use crate::domains::git::ship::again::delivered;
use crate::domains::git::ship::is_offline;

/// How many of the person's own commits are named; the rest is a number.
const NAMED: usize = 5;

impl Worktrees {
    /// What the agent of `task_id` is told about commits the person has on their default branch and
    /// did not push: the branch starts without them (`fresh_default_sha`).
    pub async fn persons_commits(&self, repo: &Path, task_id: &str) -> Option<String> {
        if let Some(files) = self.never_committed(repo, &self.branch_of(task_id)).await {
            return Some(files);
        }
        if has_no_origin(self, repo).await.unwrap_or(true)
            || self.local_origin_dir(repo).await.is_some()
        {
            return None;
        }
        let (name, branch) = (self.default_branch(repo).await, self.branch_of(task_id));
        let mine = format!("refs/heads/{branch}");
        if !self.on_origin(repo, &name).await
            || !self.branch_exists(repo, &name).await
            || !self.branch_exists(repo, &branch).await
        {
            return None;
        }
        // The same change under another commit, merged on the host, is there.
        let theirs = self.remote_ref(repo, &name).await;
        let range = format!("{theirs}...refs/heads/{name}");
        let args = [
            "log",
            "--cherry-pick",
            "--right-only",
            "--no-merges",
            "--format=%H %h %s",
            &range,
        ];
        let got = self.raw(repo, &args).await;
        if got.code != 0 || got.stdout.is_empty() {
            return None;
        }
        // The others were taken in before, with the person's word. Asked once for all: one question
        // per commit held up each agent for a minute where main is thousands ahead.
        let not_here = [
            "rev-list",
            &format!("refs/heads/{name}"),
            &format!("^{mine}"),
        ];
        let not_here = self.raw(repo, &not_here).await;
        let not_here: HashSet<&str> = not_here.stdout.lines().collect();
        let all: Vec<&str> = (got.stdout.lines())
            .filter_map(|l| l.split_once(' '))
            .filter(|(sha, _)| not_here.contains(sha))
            .map(|(_, line)| line)
            .collect();
        if all.is_empty() {
            return None;
        }
        let mut text = format!(
            "The person has commits on their own {name} that they did not push. Your branch starts from {name} on origin and does not have them:\n"
        );
        for line in all.iter().take(NAMED) {
            let _ = writeln!(text, "- {line}");
        }
        if all.len() > NAMED {
            let _ = writeln!(text, "- and {} more", all.len() - NAMED);
        }
        text.push_str("Never merge, rebase onto or cherry-pick them on your own: your pull request would publish them. If your task cannot be done without them, say so and ask the person first. Otherwise leave them alone.");
        Some(text)
    }

    /// What the agent of `task_id` is told about finished work it waited for and does not have.
    pub async fn work_not_here(&self, repo: &Path, task_id: &str) -> Option<String> {
        let missing = match self.missing(repo, task_id).await {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(task_id, error = %e, "could not look for the work a task waited for");
                return None;
            }
        };
        if missing.is_empty() {
            return None;
        }
        let mut text = "Your task waited for work that is there but not merged yet, so your branch does not have it:\n".to_owned();
        for t in &missing {
            let _ = writeln!(
                text,
                "- \"{}\", on the branch {}",
                t.title,
                self.branch_of(&t.id)
            );
        }
        text.push_str("If your task builds on it, run `git merge --no-edit <that branch>` before anything else, and say so when you hand over. Do not write that work again. If your task does not need it, leave it out.");
        Some(text)
    }

    async fn missing(&self, repo: &Path, task_id: &str) -> Result<Vec<Task>, CaptainError> {
        let mine = self.branch_of(task_id);
        if !self.branch_exists(repo, &mine).await {
            return Ok(Vec::new());
        }
        // A subtask starts only once what its tree waits for is done too.
        let (mut at, mut ids) = (Some(task_id.to_owned()), Vec::new());
        let mut early = Vec::new();
        while let Some(id) = at {
            let got = self.store().query(|c| c.task_get(&id))?;
            early.extend(self.store().query(|c| c.task_handed_to(&id))?);
            ids.extend(got.blockers);
            at = got.task.task.parent_id;
        }
        let mut out: Vec<Task> = Vec::new();
        for id in ids {
            let t = self.task(&id)?;
            let theirs = self.branch_of(&id);
            if (t.intent == TaskIntent::Done || early.contains(&id))
                && !out.iter().any(|o| o.id == t.id)
                && self.branch_exists(repo, &theirs).await
                && let Some(tip) = self.shared_tip(repo, &t).await
                && self.lacks(repo, &mine, &theirs, &tip).await?
            {
                out.push(t);
            }
        }
        Ok(out)
    }

    /// Whether the task's branch has work that neither its merged PRs, which ended at `heads`, nor
    /// the default branch has. `false` when git does not know any of them.
    pub async fn has_more(&self, repo: &Path, task_id: &str, heads: &[String]) -> bool {
        for head in heads {
            if !self.ahead_of_pr(repo, task_id, head).await {
                return false;
            }
        }
        // Shipping may have found that the default branch has it all, and opened no PR.
        let Ok((_, onto)) = self.fetch_default(repo).await else {
            return true;
        };
        let tip = format!("refs/heads/{}", self.branch_of(task_id));
        let both = ["merge-tree", "--write-tree", &onto, &tip];
        let (both, tree) = (self.raw(repo, &both).await, format!("{onto}^{{tree}}"));
        let now = self.raw(repo, &["rev-parse", &tree]).await;
        both.code != 0 || now.code != 0 || both.stdout.trim() != now.stdout.trim()
    }

    /// Whether the merge that made commit `made` on `branch` came after the PRs of `branch` were
    /// merged, which ended at `heads`: they did not bring it along. `false` when git cannot tell,
    /// also because the branch is gone on origin; an error when the network is away.
    pub async fn merged_after(
        &self,
        repo: &Path,
        branch: &str,
        made: &str,
        heads: &[String],
    ) -> Result<bool, CaptainError> {
        if heads.is_empty() {
            return Ok(false);
        }
        // The merge is on origin only.
        match self.fetch_branch(repo, branch).await {
            Ok(_) => {}
            Err(e) if is_offline(&e.body.message) => return Err(e),
            Err(_) => return Ok(false),
        }
        for head in heads {
            let inside = ["merge-base", "--is-ancestor", made, head];
            // 1 = it is not; anything else is git not knowing one of the two.
            if self.raw(repo, &inside).await.code != 1 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether `mine` is without the work of `theirs`. A squash has it under another commit.
    /// `tip`: how far others may have it.
    async fn lacks(
        &self,
        repo: &Path,
        mine: &str,
        theirs: &str,
        tip: &str,
    ) -> Result<bool, CaptainError> {
        let m = format!("refs/heads/{mine}");
        if self.is_ancestor(repo, tip, &m).await {
            return Ok(false);
        }
        let both = self
            .raw(repo, &["merge-tree", "--write-tree", &m, tip])
            .await;
        if both.code == 0 {
            let now = self
                .g(repo, &["rev-parse", &format!("{m}^{{tree}}")])
                .await?;
            return Ok(both.stdout.trim() != now.trim());
        }
        // They conflict: others changed the same lines since it was merged, or it never was.
        if matches!(self.remote(repo).await?, Remote::Is { .. }) {
            return Ok(!delivered(self, repo, theirs).await?);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use captain_core::domains::tasks::AddDepParams;
    use captain_core::{Task, TaskIntent};
    use serde_json::json;

    use super::super::tests::{Fx, fx};
    use crate::testkit::{commit_file, create, set_intent, sh_git};

    /// "second" waits for "first", which is done and has one commit.
    async fn waiting(f: &Fx) -> (Task, Task) {
        let first = create(&f.store, json!({"title": "first"}));
        let second = create(&f.store, json!({"title": "second"}));
        let dep = AddDepParams {
            blocker_id: first.id.clone(),
            blocked_id: second.id.clone(),
        };
        f.store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
        let w = f.wt.ensure(&first.id).await.unwrap();
        commit_file(Path::new(&w.path), "first.txt", "1");
        set_intent(&f.store, &first.id, TaskIntent::Done);
        (first, second)
    }

    async fn told(f: &Fx, t: &Task) -> Option<String> {
        let w = f.wt.ensure(&t.id).await.unwrap();
        f.wt.work_not_here(Path::new(&w.path), &t.id).await
    }

    #[tokio::test]
    async fn work_that_is_done_but_not_merged_is_named_until_the_branch_has_it() {
        let f = fx();
        let (first, second) = waiting(&f).await;
        let part = create(&f.store, json!({"title": "part", "parentId": second.id}));
        for t in [&second, &part] {
            let text = told(&f, t).await.unwrap();
            let line = format!("- \"first\", on the branch {}\n", f.wt.branch_of(&first.id));
            assert!(text.contains(&line), "{text}");
        }
        let w = f.wt.ensure(&second.id).await.unwrap();
        let branch = f.wt.branch_of(&first.id);
        sh_git(Path::new(&w.path), &["merge", "-q", "--no-edit", &branch]);
        assert_eq!(told(&f, &second).await, None);
    }

    /// The start was refused, and not tried again once that merge was done.
    #[tokio::test]
    async fn a_subtask_starts_while_the_agent_above_it_is_in_a_merge() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"}));
        let kid = |title: &str| create(&f.store, json!({"title": title, "parentId": root.id}));
        let (first, second) = (kid("first"), kid("second"));
        let dep = AddDepParams {
            blocker_id: first.id.clone(),
            blocked_id: second.id.clone(),
        };
        f.store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
        let above = f.wt.ensure(&root.id).await.unwrap().path;
        let above = Path::new(&above);
        let w = f.wt.ensure(&first.id).await.unwrap();
        commit_file(Path::new(&w.path), "first.txt", "1");
        set_intent(&f.store, &first.id, TaskIntent::Done);
        sh_git(above, &["checkout", "-q", "-b", "other"]);
        commit_file(above, "a.txt", "theirs");
        sh_git(above, &["checkout", "-q", "-"]);
        commit_file(above, "a.txt", "mine");
        let begin = "alias.begin=!git merge -q other || true";
        sh_git(above, &["-c", begin, "begin"]);

        let text = told(&f, &second).await.unwrap();
        assert!(text.contains(&f.wt.branch_of(&first.id)), "{text}");
        // One that waited for a task of another part, too (`across_parts.rs`).
        let part = create(&f.store, json!({"title": "part", "parentId": root.id}));
        let third = create(&f.store, json!({"title": "third", "parentId": part.id}));
        let dep = AddDepParams {
            blocker_id: first.id.clone(),
            blocked_id: third.id.clone(),
        };
        f.store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
        let of_part = f.wt.ensure(&part.id).await.unwrap().path;
        let of_part = Path::new(&of_part);
        commit_file(of_part, "a.txt", "of the part");
        sh_git(of_part, &["-c", begin, "begin"]);
        let text = told(&f, &third).await.unwrap();
        assert!(text.contains(&f.wt.branch_of(&first.id)), "{text}");
        let merging = sh_git(above, &["diff", "--name-only", "--diff-filter=U"]);
        assert_eq!(merging.trim(), "a.txt");
    }

    #[tokio::test]
    async fn squashed_work_is_there() {
        let f = fx();
        let (first, second) = waiting(&f).await;
        let branch = f.wt.branch_of(&first.id);
        sh_git(
            &f.tmp.path().join("ws"),
            &["merge", "-q", "--squash", &branch],
        );
        sh_git(
            &f.tmp.path().join("ws"),
            &["commit", "-q", "-m", "first (#1)"],
        );
        assert_eq!(told(&f, &second).await, None);
    }

    #[tokio::test]
    async fn a_branch_that_went_on_after_its_merge_has_more_until_main_has_it_too() {
        let f = fx();
        let ws = f.tmp.path().join("ws");
        let hub = f.tmp.path().join("hub.git");
        let hub = hub.to_str().unwrap();
        sh_git(&ws, &["clone", "-q", "--bare", ".", hub]);
        sh_git(&ws, &["remote", "add", "origin", hub]);
        let (first, _) = waiting(&f).await;
        let tree = f.wt.ensure(&first.id).await.unwrap().path;
        let tree = Path::new(&tree);
        let merged = vec![sh_git(tree, &["rev-parse", "HEAD"]).trim().to_owned()];
        assert!(!f.wt.has_more(&ws, &first.id, &merged).await);
        commit_file(tree, "first.txt", "2");
        assert!(f.wt.has_more(&ws, &first.id, &merged).await);
        assert!(!f.wt.has_more(&ws, &first.id, &["0".repeat(40)]).await);
        sh_git(tree, &["push", "-q", "origin", "HEAD:main"]);
        assert!(!f.wt.has_more(&ws, &first.id, &merged).await);
    }
}
