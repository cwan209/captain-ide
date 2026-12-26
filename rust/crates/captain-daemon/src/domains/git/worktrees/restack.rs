//! A subtask's PR stacked on another one, after that one is merged (Luke 12/22). GitHub usually
//! squashes: the default branch then has the lower PR's work as one new commit, while the upper
//! branch still has the old commits, so its PR shows them again and often conflicts with itself.
//! The branch is merged with the default branch as seen from where it left the lower one, which
//! keeps exactly its own changes and never rewrites what was already pushed.

use std::path::Path;
use std::time::Duration;

use captain_core::Task;
use captain_protocol::CaptainError;

use super::Worktrees;
use crate::domains::git::cmd::{GitOptions, NOT_THEIRS, git};
use crate::domains::proc::Output;

const FETCH_AGAIN: usize = 5;
const FETCH_PAUSE: Duration = Duration::from_millis(300);

#[derive(Debug, PartialEq, Eq)]
pub enum Restacked {
    /// The branch has the default branch's newest commit now, or had it already.
    Done,
    /// It does not merge: these files need a worker. Nothing changed.
    Conflicts(Vec<String>),
    /// Its worktree could not take the merge (uncommitted files in the way). Nothing changed.
    Busy(String),
}

/// git's reflog text for a remote branch that was pushed from this repository.
pub(super) const BY_PUSH: &str = "update by push";

/// What became of commits that origin's copy of a task's branch has and the task lacks.
#[derive(Debug, PartialEq, Eq)]
pub enum Theirs {
    /// This many are in the task's branch now.
    Merged(String),
    /// They were the task's own, pushed from here and rewritten since (`git commit --amend`). The
    /// branch keeps them in its history, so that it can be pushed, and its files as they are.
    Own,
    /// Nothing changed; these files need an agent.
    Conflicts(Vec<String>),
    /// Nothing changed: the worktree could not take the merge.
    Busy(String),
    /// Commits pushed earlier are gone from origin, which is at this one now. Merging would bring
    /// back what somebody took out.
    Rewritten(String),
    /// Origin did not answer, or nothing says what was there before.
    Unknown,
}

impl Worktrees {
    /// Brings origin's `into` into `unit`'s branch after a PR below it was merged there,
    /// whose last commit was `landed`. Not the lower branch as it is now: worked on since, it can
    /// have `unit`'s own commits in it, and they would count as merged and be dropped without a word
    /// (exploratory LD93, 12/24). Without that commit an ordinary merge, which can only conflict.
    pub async fn restack(
        &self,
        repo: &Path,
        unit: &Task,
        landed: Option<&str>,
        into: &str,
    ) -> Result<Restacked, CaptainError> {
        let onto = self.fetch_branch(repo, into).await?;
        if let Some(landed) = landed {
            let commit = format!("{landed}^{{commit}}");
            if self.raw(repo, &["cat-file", "-e", &commit]).await.code == 0 {
                return self.follow_onto(repo, unit, landed, (into, &onto)).await;
            }
        }
        self.follow_onto(repo, unit, &onto, (into, &onto)).await
    }

    /// The same from `left`, which was merged there: the last commit of a PR below it, or of its own
    /// earlier one.
    pub async fn follow(
        &self,
        repo: &Path,
        unit: &Task,
        left: &str,
    ) -> Result<Restacked, CaptainError> {
        let (default, onto) = self.fetch_default(repo).await?;
        self.follow_onto(repo, unit, left, (&default, &onto)).await
    }

    async fn follow_onto(
        &self,
        repo: &Path,
        unit: &Task,
        left: &str,
        (into, onto): (&str, &str),
    ) -> Result<Restacked, CaptainError> {
        let full = format!("refs/heads/{}", self.branch_of(&unit.id));
        if self.is_ancestor(repo, onto, &full).await {
            return Ok(Restacked::Done);
        }
        let old = self.g(repo, &["rev-parse", &full]).await?;
        let fork = self.g(repo, &["merge-base", &old, left]).await?;
        let shared = self.g(repo, &["merge-base", &old, onto]).await?;
        // Once restacked, what it shares with that branch is newer than where it left the
        // lower one: from then on an ordinary merge is right.
        let base = self
            .is_ancestor(repo, &shared, &fork)
            .await
            .then_some(fork.as_str());
        let new = match self
            .merged_commit(repo, &old, onto, base, &format!("Merge {into}"))
            .await?
        {
            Ok(sha) => sha,
            Err(files) => return Ok(Restacked::Conflicts(files)),
        };
        let done = self.advance(repo, unit, &full, &old, &new).await?;
        self.note_brought_in(repo, (&old, onto, &new), done).await
    }

    /// The same for a branch whose merged work was taken out of the default branch again: compared
    /// from `start`, where the work began, neither the merge nor its revert is a change.
    pub async fn follow_reverted(
        &self,
        repo: &Path,
        unit: &Task,
        start: &str,
    ) -> Result<Restacked, CaptainError> {
        let (default, onto) = self.fetch_default(repo).await?;
        let full = format!("refs/heads/{}", self.branch_of(&unit.id));
        let old = self.g(repo, &["rev-parse", &full]).await?;
        let message = format!("Merge {default}");
        match self
            .merged_commit(repo, &old, &onto, Some(start), &message)
            .await?
        {
            Ok(new) => self.advance(repo, unit, &full, &old, &new).await,
            Err(files) => Ok(Restacked::Conflicts(files)),
        }
    }

    /// The default branch and its ref for origin's copy, as origin has it now.
    pub async fn fetch_default(&self, repo: &Path) -> Result<(String, String), CaptainError> {
        let default = self.default_branch(repo).await;
        let onto = self.fetch_branch(repo, &default).await?;
        Ok((default, onto))
    }

    /// The ref for origin's copy of `branch`, as origin has it now.
    pub async fn fetch_branch(&self, repo: &Path, branch: &str) -> Result<String, CaptainError> {
        let onto = self.remote_ref(repo, branch).await;
        let spec = format!("+refs/heads/{branch}:{onto}");
        let fetched = self.fetch(repo, &spec, None).await;
        if fetched.code != 0 {
            return Err(super::internal(format!(
                "could not fetch {branch} from origin: {}",
                fetched.stderr.trim()
            )));
        }
        Ok(onto)
    }

    /// Origin answered that it has no `branch`.
    pub async fn gone_on_origin(&self, repo: &Path, branch: &str) -> bool {
        let opts = GitOptions {
            network: true,
            ..self.git_options(repo)
        };
        let full = format!("refs/heads/{branch}");
        let remote = self.remote_name(repo).await;
        let args = ["ls-remote", "--exit-code", &remote, &full];
        // 2 = asked, and there is none.
        Box::pin(git(repo, &args, &opts)).await.code == 2
    }

    /// Fetches one branch. After a merge every open PR may be looked after at once, and agents fetch
    /// too: of two that move the same ref, git refuses the second, which only has to look again.
    pub(super) async fn fetch(&self, repo: &Path, spec: &str, timeout: Option<Duration>) -> Output {
        let opts = GitOptions {
            network: true,
            timeout,
            ..self.git_options(repo)
        };
        let remote = self.remote_name(repo).await;
        let args = ["fetch", "--quiet", NOT_THEIRS, &remote, spec];
        let mut out = Box::pin(git(repo, &args, &opts)).await;
        for _ in 0..FETCH_AGAIN {
            if out.code == 0 || !out.stderr.contains("cannot lock ref") {
                break;
            }
            tokio::time::sleep(FETCH_PAUSE).await;
            out = Box::pin(git(repo, &args, &opts)).await;
        }
        out
    }

    /// Brings in the commits somebody pushed to `unit`'s own branch on origin.
    pub async fn take_theirs(&self, repo: &Path, unit: &Task) -> Result<Theirs, CaptainError> {
        let branch = self.branch_of(&unit.id);
        let full = format!("refs/heads/{branch}");
        let theirs = self.remote_ref(repo, &branch).await;
        // Before the fetch: every commit this repository has seen that branch at so far.
        let seen = ["log", "-g", "--format=%H %gs", &theirs, "--"];
        let seen = self.raw(repo, &seen).await;
        let spec = format!("+{full}:{theirs}");
        let fetched = self.fetch(repo, &spec, None).await;
        if fetched.code != 0 || seen.code != 0 || seen.stdout.trim().is_empty() {
            return Ok(Theirs::Unknown);
        }
        let seen = seen.stdout.lines().filter_map(|l| l.split_once(' '));
        for (sha, _) in seen.clone() {
            if !self.is_ancestor(repo, sha, &theirs).await {
                let now = self.g(repo, &["rev-parse", &theirs]).await?;
                return Ok(Theirs::Rewritten(now));
            }
        }
        let mut old = self.g(repo, &["rev-parse", &full]).await?;
        // Merged like somebody's, they would bring back what the agent took out.
        let own = seen.clone().find(|(_, why)| *why == BY_PUSH);
        if let Some((own, _)) = own
            && !self.is_ancestor(repo, own, &old).await
        {
            let tree = format!("{old}^{{tree}}");
            let message = format!("Replace the earlier version of {branch}");
            let mut args = self.ident(repo).await;
            args.extend(
                ["commit-tree", &tree, "-p", &old, "-p", own, "-m", &message].map(str::to_owned),
            );
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let new = self.g(repo, &args).await?;
            if let Restacked::Busy(why) = self.advance(repo, unit, &full, &old, &new).await? {
                return Ok(Theirs::Busy(why));
            }
            old = new;
            if self.is_ancestor(repo, &theirs, own).await {
                return Ok(Theirs::Own);
            }
        }
        self.merge_in(repo, unit, &old, &branch, &theirs).await
    }

    /// Brings what is new on `branch`, as it was fetched last, into `unit`'s own: the branch of the
    /// person's PR that its commits go to.
    pub async fn take_from(
        &self,
        repo: &Path,
        unit: &Task,
        branch: &str,
    ) -> Result<Theirs, CaptainError> {
        let full = format!("refs/heads/{}", self.branch_of(&unit.id));
        let theirs = self.remote_ref(repo, branch).await;
        if self.lost_there(repo, &full, &theirs).await {
            let now = self.g(repo, &["rev-parse", &theirs]).await?;
            return Ok(Theirs::Rewritten(now));
        }
        let old = self.g(repo, &["rev-parse", &full]).await?;
        self.merge_in(repo, unit, &old, branch, &theirs).await
    }

    /// Whether `mine` has commits that `theirs` had once and lacks now: somebody took them out.
    pub async fn lost_there(&self, repo: &Path, mine: &str, theirs: &str) -> bool {
        let seen = self
            .raw(repo, &["log", "-g", "--format=%H", theirs, "--"])
            .await;
        for sha in seen.stdout.lines() {
            if self.is_ancestor(repo, sha, mine).await && !self.is_ancestor(repo, sha, theirs).await
            {
                return true;
            }
        }
        // Nothing says what was there before.
        seen.code != 0 || seen.stdout.trim().is_empty()
    }

    /// Merges `theirs`, which is `branch` on origin, into `unit`'s branch, which is at `old`.
    async fn merge_in(
        &self,
        repo: &Path,
        unit: &Task,
        old: &str,
        branch: &str,
        theirs: &str,
    ) -> Result<Theirs, CaptainError> {
        let full = format!("refs/heads/{}", self.branch_of(&unit.id));
        let range = format!("{old}..{theirs}");
        let count = self.g(repo, &["rev-list", "--count", &range]).await?;
        let message = format!("Merge {}/{branch}", self.remote_name(repo).await);
        // With nothing new here a merge commit would only start the PR's CI again.
        let new = if self.is_ancestor(repo, old, theirs).await {
            self.g(repo, &["rev-parse", theirs]).await?
        } else {
            match self
                .merged_commit(repo, old, theirs, None, &message)
                .await?
            {
                Ok(sha) => sha,
                Err(files) => return Ok(Theirs::Conflicts(files)),
            }
        };
        Ok(match self.advance(repo, unit, &full, old, &new).await? {
            Restacked::Busy(why) => Theirs::Busy(why),
            _ => Theirs::Merged(count),
        })
    }

    /// Moves a branch to `new`, a commit on top of it, with its files where it is checked out.
    pub(in crate::domains::git) async fn advance(
        &self,
        repo: &Path,
        unit: &Task,
        full: &str,
        old: &str,
        new: &str,
    ) -> Result<Restacked, CaptainError> {
        let live = self
            .record_of(&unit.id)?
            .filter(|r| r.removed_at.is_none() && Path::new(&r.path).is_dir());
        let Some(rec) = live else {
            self.g(repo, &["update-ref", full, new, old]).await?;
            return Ok(Restacked::Done);
        };
        let cwd = Path::new(&rec.path);
        let aside = self.copy_aside(&unit.id, cwd, new).await?;
        let ff = ["merge", "--ff-only", "--quiet", new];
        let r = match self.merge_whole(cwd, new, &ff).await {
            Ok(r) => r,
            Err(e) => return Ok(Restacked::Busy(e.body.message.clone())),
        };
        Ok(if r.code == 0 {
            self.keep_aside(&unit.id, "the default branch", aside)?;
            Restacked::Done
        } else {
            Restacked::Busy(r.stderr.trim().to_owned())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::testkit::{commit_file, create, init_repo, runtime_at, sh_git, store};

    struct Stack {
        _dir: tempfile::TempDir,
        repo: PathBuf,
        worktrees: Arc<Worktrees>,
        lower: Task,
        upper: Task,
        upper_dir: PathBuf,
        /// Someone else's clone, where PRs are merged.
        hub: PathBuf,
    }

    /// `lower` changed line 1 of notes.txt; `upper`, cut from it, changed the same line again.
    async fn stack() -> Stack {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("ws");
        init_repo(&repo);
        commit_file(
            &repo,
            "notes.txt",
            "one\ntwo\nthree\nfour\nfive\nsix\nseven\n",
        );
        let origin = dir.path().join("origin.git");
        let url = origin.to_str().unwrap();
        sh_git(dir.path(), &["clone", "-q", "--bare", "ws", url]);
        sh_git(&repo, &["remote", "add", "origin", url]);
        let hub = dir.path().join("hub");
        sh_git(dir.path(), &["clone", "-q", url, "hub"]);
        let rt = runtime_at(&dir.path().join("home"));
        let st = store(&rt);
        let worktrees = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&st),
            workspace: repo.clone(),
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        let root = create(&st, json!({"title": "root", "prPerSubtask": true}));
        let lower = create(&st, json!({"title": "lower", "parentId": root.id}));
        let upper = create(&st, json!({"title": "upper", "parentId": root.id}));
        let low = worktrees.ensure(&lower.id).await.unwrap();
        commit_file(
            Path::new(&low.path),
            "notes.txt",
            "ONE\ntwo\nthree\nfour\nfive\nsix\nseven\n",
        );
        let dep = captain_core::domains::tasks::AddDepParams {
            blocker_id: lower.id.clone(),
            blocked_id: upper.id.clone(),
        };
        st.command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
        let up = worktrees.ensure(&upper.id).await.unwrap();
        let upper_dir = PathBuf::from(&up.path);
        commit_file(
            &upper_dir,
            "notes.txt",
            "ONE!\ntwo\nthree\nfour\nfive\nsix\nseven\n",
        );
        let from = worktrees.branch_of(&lower.id);
        sh_git(&repo, &["push", "-q", "origin", &from]);
        Stack {
            _dir: dir,
            repo,
            worktrees,
            lower,
            upper,
            upper_dir,
            hub,
        }
    }

    impl Stack {
        /// GitHub's "squash and merge" of the lower PR, then `more` as someone else's commit.
        fn squash(&self, more: Option<&str>) {
            let from = format!("origin/{}", self.worktrees.branch_of(&self.lower.id));
            sh_git(&self.hub, &["fetch", "-q"]);
            sh_git(&self.hub, &["merge", "-q", "--squash", &from]);
            sh_git(&self.hub, &["commit", "-q", "-m", "lower (#1)"]);
            if let Some(text) = more {
                commit_file(&self.hub, "notes.txt", text);
            }
            sh_git(&self.hub, &["push", "-q", "origin", "main"]);
        }

        /// After the lower PR was merged as origin has it.
        async fn restack(&self) -> Restacked {
            let lower = self.worktrees.branch_of(&self.lower.id);
            let landed = format!("refs/remotes/origin/{lower}");
            self.worktrees
                .restack(&self.repo, &self.upper, Some(&landed), "main")
                .await
                .unwrap()
        }
    }

    #[tokio::test]
    async fn a_fetch_leaves_the_persons_own_fetch_head_alone() {
        let s = stack().await;
        sh_git(&s.repo, &["fetch", "-q", "origin", "main"]);
        let file = s.repo.join(".git/FETCH_HEAD");
        let before = std::fs::read_to_string(&file).unwrap();
        let lower = s.worktrees.branch_of(&s.lower.id);
        s.worktrees.fetch_branch(&s.repo, &lower).await.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    }

    #[tokio::test]
    async fn a_squashed_lower_pr_leaves_only_the_upper_ones_own_change() {
        let s = stack().await;
        s.squash(Some("ONE\ntwo\nthree\nfour\nfive\nsix\nSEVEN\n"));
        // What a plain merge would do, and why this module exists.
        sh_git(&s.repo, &["fetch", "-q", "origin", "main"]);
        let head = sh_git(&s.upper_dir, &["rev-parse", "HEAD"]);
        let plain = s
            .worktrees
            .merged_commit(&s.repo, &head, "FETCH_HEAD", None, "plain")
            .await
            .unwrap();
        assert_eq!(plain.unwrap_err(), ["notes.txt"]);

        assert_eq!(s.restack().await, Restacked::Done);
        let diff = sh_git(&s.upper_dir, &["diff", "-U0", "origin/main", "HEAD"]);
        assert!(diff.contains("-ONE\n+ONE!"), "{diff}");
        assert_eq!(diff.matches("@@ ").count(), 1, "{diff}");
        assert_eq!(sh_git(&s.upper_dir, &["status", "--porcelain"]), "");
        // Fast-forward from what was pushed, and doing it again changes nothing.
        let now = sh_git(&s.upper_dir, &["rev-parse", "HEAD"]);
        sh_git(&s.upper_dir, &["merge-base", "--is-ancestor", &head, &now]);
        assert_eq!(s.restack().await, Restacked::Done);
        assert_eq!(sh_git(&s.upper_dir, &["rev-parse", "HEAD"]), now);
    }

    /// Real Claude, 12/23: a verifier counted what else was on main as the upper one's change.
    #[tokio::test]
    async fn what_came_from_below_is_not_the_upper_ones_work() {
        let s = stack().await;
        let own = async || {
            let own = s.worktrees.own_work_of(&s.upper.id).await.unwrap().unwrap();
            assert_eq!(own.landed, []);
            sh_git(&s.upper_dir, &["diff", "--name-only", &own.base, "HEAD"])
        };
        assert_eq!(own().await, "notes.txt");
        // The lower one changes, and the upper one takes it in.
        let low = s.worktrees.ensure(&s.lower.id).await.unwrap();
        commit_file(Path::new(&low.path), "below.txt", "x\n");
        let from = s.worktrees.branch_of(&s.lower.id);
        sh_git(&s.upper_dir, &["merge", "-q", "--no-edit", &from]);
        assert_eq!(own().await, "notes.txt");
        // It lands, beside somebody else's work.
        sh_git(&s.repo, &["push", "-q", "origin", &from]);
        s.squash(None);
        commit_file(&s.hub, "other.txt", "x\n");
        sh_git(&s.hub, &["push", "-q", "origin", "main"]);
        assert_eq!(s.restack().await, Restacked::Done);
        assert_eq!(own().await, "notes.txt");
    }

    /// Exploratory LD93, 12/24: the lower task's agent merged the tree's branch, with the upper
    /// one's finished work in it. The upper one's files were gone after this.
    #[tokio::test]
    async fn work_the_lower_branch_took_in_after_its_merge_is_not_dropped() {
        let s = stack().await;
        commit_file(&s.upper_dir, "upper.txt", "mine\n");
        s.squash(None);
        let low = s.worktrees.ensure(&s.lower.id).await.unwrap();
        let from = s.worktrees.branch_of(&s.upper.id);
        sh_git(
            Path::new(&low.path),
            &["merge", "-q", "--no-ff", "--no-edit", &from],
        );
        let head = sh_git(&s.upper_dir, &["rev-parse", "HEAD"]);
        // A commit nobody here has: nothing says what landed.
        let unknown = s
            .worktrees
            .restack(&s.repo, &s.upper, Some(&"1".repeat(40)), "main")
            .await;
        assert_eq!(
            unknown.unwrap(),
            Restacked::Conflicts(vec!["notes.txt".into()])
        );
        assert_eq!(sh_git(&s.upper_dir, &["rev-parse", "HEAD"]), head);

        assert_eq!(s.restack().await, Restacked::Done);
        let changed = sh_git(
            &s.upper_dir,
            &["diff", "--name-only", "origin/main", "HEAD"],
        );
        assert_eq!(changed, "notes.txt\nupper.txt");
    }

    #[tokio::test]
    async fn a_real_conflict_or_files_in_the_way_change_nothing() {
        let s = stack().await;
        let head = sh_git(&s.upper_dir, &["rev-parse", "HEAD"]);
        s.squash(None);
        // Untracked, and about to be tracked: git refuses to write over it.
        commit_file(&s.hub, "new.txt", "theirs\n");
        sh_git(&s.hub, &["push", "-q", "origin", "main"]);
        std::fs::write(s.upper_dir.join("new.txt"), "mine\n").unwrap();
        assert!(matches!(s.restack().await, Restacked::Busy(_)));
        assert_eq!(sh_git(&s.upper_dir, &["rev-parse", "HEAD"]), head);

        commit_file(
            &s.hub,
            "notes.txt",
            "uno\ntwo\nthree\nfour\nfive\nsix\nseven\n",
        );
        sh_git(&s.hub, &["push", "-q", "origin", "main"]);
        assert_eq!(
            s.restack().await,
            Restacked::Conflicts(vec!["notes.txt".into()])
        );
        assert_eq!(sh_git(&s.upper_dir, &["rev-parse", "HEAD"]), head);
    }

    /// Exploratory round 3, 12/23: a card said "cannot lock ref 'refs/remotes/origin/main'".
    #[tokio::test]
    async fn fetching_the_same_branch_many_times_at_once_is_fine() {
        let s = stack().await;
        for n in 0..5 {
            commit_file(&s.hub, "more.txt", &format!("{n}\n"));
            sh_git(&s.hub, &["push", "-q", "origin", "main"]);
            let one = || s.worktrees.fetch_default(&s.repo);
            let all = tokio::join!(one(), one(), one(), one(), one(), one());
            for got in [all.0, all.1, all.2, all.3, all.4, all.5] {
                assert_eq!(got.unwrap().0, "main");
            }
        }
    }
}
