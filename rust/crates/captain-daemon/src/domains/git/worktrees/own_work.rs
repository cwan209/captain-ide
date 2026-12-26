//! Which changes on a task's branch are its own. The commit it was cut from tells only until
//! something else is merged in: a tree that is reopened gets what landed since (`catch_up`), a
//! worker that resolves a conflict merges the other side. Compared with that first commit, the
//! other tasks' files counted as this one's, and a verifier failed it for a file another task had
//! changed (real Claude, 12/22).

use std::path::Path;

use captain_core::WorktreeRecord;
use captain_protocol::CaptainError;

use super::Worktrees;
use crate::domains::git::land::landing_of;
use crate::domains::git::send_back::logged;

/// A task's own work: `git diff base` for what has not landed, and a range for each earlier landing.
#[derive(Debug, PartialEq, Eq)]
pub struct OwnWork {
    pub base: String,
    pub landed: Vec<(String, String)>,
}

impl Worktrees {
    /// The ref a task's branch is compared with: its parent's branch, else the default branch.
    pub async fn compared_with(&self, repo: &Path, task_id: &str) -> Result<String, CaptainError> {
        if let Some(parent) = &self.task(task_id)?.parent_id
            && let Some(rec) = self.record_of(parent)?
            && self.branch_exists(repo, &rec.branch).await
        {
            return Ok(format!("refs/heads/{}", rec.branch));
        }
        Ok(self.default_ref(repo).await)
    }

    /// Where the branch's own commits start: the last commit it shares with the branch it goes to.
    pub async fn own_base(&self, rec: &WorktreeRecord) -> Result<String, CaptainError> {
        if let Some(base) = self.unit_base(rec).await? {
            return Ok(base);
        }
        let repo = Path::new(&rec.repo);
        let into = self.compared_with(repo, &rec.task_id).await?;
        let mut others = vec![into.clone()];
        // A worker that mends its PR merges origin's branch, which may be ahead of the local one.
        if let Some(name) = into.strip_prefix("refs/heads/")
            && self.task(&rec.task_id)?.parent_id.is_none()
        {
            others.push(self.remote_ref(repo, name).await);
        }
        let tip = format!("refs/heads/{}", rec.branch);
        let mut base = rec.base_sha.clone();
        for other in others {
            let fork = self.shared_with(repo, &other, &tip).await;
            // Never an older one: the other branch was rewritten, or is behind.
            if !fork.is_empty() && fork != base && self.within(repo, &base, &fork).await {
                base = fork;
            }
        }
        // Its own commits got there without a landing on record: there is nothing to start from.
        let tip = self.raw(repo, &["rev-parse", &tip]).await;
        if rec.merged_sha.is_none() && base == tip.stdout.trim() {
            base.clone_from(&rec.base_sha);
        }
        self.after_brought_in(rec, base).await
    }

    /// Where what the branch `tip` shares with `other` ends. An agent told to merge the finished work
    /// of another task, which `other` has too, leaves two such commits: where it began, and the other
    /// task's. From either one alone the other task's changes count as its own, so it is a commit
    /// that has both (random test, 12/26).
    pub async fn shared_with(&self, repo: &Path, other: &str, tip: &str) -> String {
        let forks = self.raw(repo, &["merge-base", "--all", other, tip]).await;
        let mut forks = forks.stdout.lines();
        let mut all = forks.next().unwrap_or_default().to_owned();
        for fork in forks {
            // Two that conflict, or a git too old to say: as before, the one git names.
            let both = self.merged_commit(repo, &all, fork, None, "base").await;
            if let Ok(Ok(both)) = both {
                all = both;
            }
        }
        all
    }

    /// The same for a subtask with its own PR once something was merged in. Its parent's branch says
    /// nothing about that: it is what it stacks on that changed, or the default branch after the PR
    /// below landed there. A verifier counted the default branch's work as the subtask's, and the
    /// person got two cards (real Claude, 12/23).
    async fn unit_base(&self, rec: &WorktreeRecord) -> Result<Option<String>, CaptainError> {
        let unit = self.task(&rec.task_id)?;
        if !self.is_pr_unit(&unit)? {
            return Ok(None);
        }
        let repo = Path::new(&rec.repo);
        let tip = format!("refs/heads/{}", rec.branch);
        let mut base = rec.base_sha.clone();
        for below in self.stacked_on(repo, &unit).await? {
            let below = format!("refs/heads/{}", self.branch_of(&below.id));
            let fork = self.raw(repo, &["merge-base", &below, &tip]).await;
            let fork = fork.stdout.trim();
            if !fork.is_empty() && self.within(repo, &base, fork).await {
                fork.clone_into(&mut base);
            }
        }
        // The branch takes the default branch in by itself only when nothing unmerged is below it.
        let default = self.default_branch(repo).await;
        let default = self.remote_ref(repo, &default).await;
        let fork = self.raw(repo, &["merge-base", &default, &tip]).await;
        let fork = fork.stdout.trim();
        if !fork.is_empty() && !self.within(repo, fork, &base).await {
            fork.clone_into(&mut base);
        }
        let head = self.raw(repo, &["rev-parse", &tip]).await;
        Ok((base != rec.base_sha && base != head.stdout.trim()).then_some(base))
    }

    pub async fn own_work_of(&self, task_id: &str) -> Result<Option<OwnWork>, CaptainError> {
        Ok(match self.record_of(task_id)? {
            Some(rec) => Some(self.own_work(&rec).await?),
            None => None,
        })
    }

    /// Whether the directory `at` holds nothing but `base`: no commit that changes a file, and
    /// nothing uncommitted. False when git could not say.
    pub async fn same_as(&self, at: &Path, base: &str) -> bool {
        self.raw(at, &["diff", "--quiet", base, "HEAD"]).await.code == 0
            && self.dirty_files(at).await.is_ok_and(|f| f.is_empty())
    }

    pub async fn own_work(&self, rec: &WorktreeRecord) -> Result<OwnWork, CaptainError> {
        if let Some(base) = self.unit_base(rec).await? {
            let landed = Vec::new();
            return Ok(OwnWork { base, landed });
        }
        let base = self.own_base(rec).await?;
        let mut landed = self.landings(rec).await?;
        if landed.is_empty() && rec.merged_sha.is_some() {
            // Merged by hand: which part of it was this task's is not known.
            return Ok(OwnWork {
                base: rec.base_sha.clone(),
                landed,
            });
        }
        if self.only_its_own(rec, &landed).await? {
            return Ok(OwnWork {
                base: rec.base_sha.clone(),
                landed: Vec::new(),
            });
        }
        // Nothing else landed since its last landing: one diff shows both.
        if let Some((from, _)) = landed.pop_if(|(_, to)| *to == base) {
            return Ok(OwnWork { base: from, landed });
        }
        Ok(OwnWork { base, landed })
    }

    /// Every landing of the task that is still there, oldest first: from the commit before it to
    /// the one after. Landings in a row are one.
    pub async fn landings(
        &self,
        rec: &WorktreeRecord,
    ) -> Result<Vec<(String, String)>, CaptainError> {
        let repo = Path::new(&rec.repo);
        let into = self.compared_with(repo, &rec.task_id).await?;
        let found = if self.task(&rec.task_id)?.parent_id.is_some() {
            self.merges_of(rec, &into).await
        } else {
            let notes = logged(self.store(), &rec.task_id)?;
            let landings = notes.iter().filter_map(|n| landing_of(n));
            landings
                .map(|(from, to)| (from.to_owned(), to.to_owned()))
                .collect()
        };
        let mut out: Vec<(String, String)> = Vec::new();
        for (from, to) in found {
            let to = self
                .raw(repo, &["rev-parse", "--verify", "--quiet", &to])
                .await;
            let to = to.stdout.trim();
            // One the person undid is not there any more.
            if to.is_empty() || !self.within(repo, to, &into).await {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.1 == from => to.clone_into(&mut last.1),
                _ => out.push((from, to.to_owned())),
            }
        }
        Ok(out)
    }

    /// The merges of a subtask into its parent's branch (`merge_one` names them).
    pub(super) async fn merges_of(
        &self,
        rec: &WorktreeRecord,
        into: &str,
    ) -> Vec<(String, String)> {
        let range = format!("{}..{into}", rec.base_sha);
        let log = [
            "log",
            "--reverse",
            "--first-parent",
            "--merges",
            "--format=%P %H %s",
            &range,
        ];
        let log = self.raw(Path::new(&rec.repo), &log).await;
        let subject = format!("Merge {}", rec.branch);
        log.stdout
            .lines()
            .filter_map(|l| {
                let mut words = l.splitn(4, ' ');
                let (before, _, merge) = (words.next()?, words.next()?, words.next()?);
                (words.next()? == subject).then(|| (before.to_owned(), merge.to_owned()))
            })
            .collect()
    }

    /// A merged subtask whose branch never got anything from its parent's or another task's: one diff
    /// shows it all.
    async fn only_its_own(
        &self,
        rec: &WorktreeRecord,
        landed: &[(String, String)],
    ) -> Result<bool, CaptainError> {
        let Some((from, _)) = landed.first() else {
            return Ok(false);
        };
        if self.task(&rec.task_id)?.parent_id.is_none() {
            return Ok(false);
        }
        let repo = Path::new(&rec.repo);
        for (_, to) in landed {
            if self.within(repo, to, &rec.branch).await {
                return Ok(false);
            }
        }
        let range = format!("{}..{}", rec.base_sha, rec.branch);
        let took = ["rev-list", "--first-parent", "--merges", "-n1", &range];
        if !self.raw(repo, &took).await.stdout.trim().is_empty() {
            return Ok(false);
        }
        let fork = self.raw(repo, &["merge-base", from, &rec.branch]).await;
        Ok(fork.stdout.trim() == rec.base_sha)
    }

    /// `old` is `new` or behind it.
    async fn within(&self, repo: &Path, old: &str, new: &str) -> bool {
        let inside = ["merge-base", "--is-ancestor", old, new];
        self.raw(repo, &inside).await.code == 0
    }
}
