//! A branch that has another PR's commits, after that PR was squashed (round 7 with real Claude,
//! 12/23: six of seven conflicts of a day). The default branch then has the same work as one new
//! commit that git cannot connect with the old ones, so the branch conflicts with its own past, and
//! an agent was started to choose its own side.
//!
//! GitHub knows which commit a PR became. Git is told so for the length of one merge: the squash
//! then counts as the merge commit it stands for, and git finds the right base itself, also over
//! several PRs in a row. What the branch never had is still merged, or conflicts, as ever.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use captain_core::Task;
use captain_protocol::CaptainError;

use super::{Restacked, Worktrees, internal};
use crate::domains::git::cmd::{GitOptions, git};

/// A merged PR: its last commit, and what it became where it was merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landed {
    pub head: String,
    pub became: String,
}

impl Worktrees {
    /// The branches here and on origin, `unit`'s own included, that share commits with it which `onto` lacks.
    pub async fn sharing(
        &self,
        repo: &Path,
        unit: &Task,
        onto: &str,
    ) -> Result<Vec<String>, CaptainError> {
        let full = format!("refs/heads/{}", self.branch_of(&unit.id));
        let range = format!("{onto}..{full}");
        let own = self.g(repo, &["rev-list", "--parents", &range]).await?;
        let own: Vec<Vec<&str>> = own.lines().map(|l| l.split(' ').collect()).collect();
        let is_own = |sha: &str| own.iter().any(|c| c.first() == Some(&sha));
        // Whoever has any of them has one of the first.
        let first = own
            .iter()
            .filter(|c| !c.iter().skip(1).any(|p| is_own(p)))
            .filter_map(|c| c.first())
            .map(|sha| format!("--contains={sha}"));
        let mut args = vec!["for-each-ref".to_owned(), "--format=%(refname)".to_owned()];
        args.extend(first);
        if args.len() == 2 {
            return Ok(Vec::new());
        }
        // Origin's too: the local branch of a merged task may be cleaned up.
        let theirs = self.remote_ref(repo, "").await;
        args.extend(["refs/heads/".to_owned(), theirs.clone()]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let refs = self.g(repo, &args).await?;
        let names: BTreeSet<&str> = refs
            .lines()
            .filter_map(|r| {
                r.strip_prefix("refs/heads/")
                    .or_else(|| r.strip_prefix(theirs.as_str()))
            })
            .collect();
        Ok(names.into_iter().map(str::to_owned).collect())
    }

    /// Brings `onto` into `unit`'s branch, with each of `landed` seen as merged, not squashed.
    pub async fn follow_landed(
        &self,
        repo: &Path,
        unit: &Task,
        onto: &str,
        landed: &[Landed],
    ) -> Result<Restacked, CaptainError> {
        let full = format!("refs/heads/{}", self.branch_of(&unit.id));
        let old = self.g(repo, &["rev-parse", &full]).await?;
        let onto = self.g(repo, &["rev-parse", onto]).await?;
        let tree = match self.merged_tree(repo, &old, &onto, landed).await? {
            Ok(tree) => tree,
            Err(files) => return Ok(Restacked::Conflicts(files)),
        };
        let message = format!("Merge {}", self.default_branch(repo).await);
        let mut args = self.ident(repo).await;
        args.extend(
            [
                "commit-tree",
                &tree,
                "-p",
                &old,
                "-p",
                &onto,
                "-m",
                &message,
            ]
            .map(str::to_owned),
        );
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let new = self.g(repo, &args).await?;
        let done = self.advance(repo, unit, &full, &old, &new).await?;
        self.note_brought_in(repo, (&old, &onto, &new), done).await
    }

    /// Whether GitHub, which does not look at `landed`, would refuse a merge of `unit`'s branch into
    /// `onto` that is fine, or make another one: a line that is in both can land twice, and nobody
    /// hears of a conflict (round 7).
    pub async fn lands_wrongly(
        &self,
        repo: &Path,
        unit: &Task,
        onto: &str,
        landed: &[Landed],
    ) -> Result<bool, CaptainError> {
        let full = format!("refs/heads/{}", self.branch_of(&unit.id));
        let Ok(right) = self.merged_tree(repo, &full, onto, landed).await? else {
            return Ok(false);
        };
        let theirs = self.merged_tree(repo, &full, onto, &[]).await?;
        Ok(theirs != Ok(right))
    }

    /// The files of `onto` merged into `old`, or which of them conflict.
    async fn merged_tree(
        &self,
        repo: &Path,
        old: &str,
        onto: &str,
        landed: &[Landed],
    ) -> Result<Result<String, Vec<String>>, CaptainError> {
        let mut history = String::new();
        for l in landed {
            let head = format!("{}^{{commit}}", l.head);
            let known = self.raw(repo, &["cat-file", "-e", &head]).await.code == 0;
            let line = ["rev-list", "--parents", "--max-count=1", &l.became];
            let line = self.raw(repo, &line).await;
            if known && line.code == 0 {
                let _ = writeln!(history, "{} {}", line.stdout.trim(), l.head);
            }
        }
        let tmp = tempfile::tempdir().map_err(|e| internal(format!("temporary directory: {e}")))?;
        let grafts = tmp.path().join("grafts");
        std::fs::write(&grafts, history).map_err(|e| internal(format!("write grafts: {e}")))?;
        let opts = GitOptions {
            grafts: Some(grafts),
            ..self.git_options(repo)
        };
        let merge = [
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            old,
            onto,
        ];
        let r = Box::pin(git(repo, &merge, &opts)).await;
        let mut lines = r.stdout.lines();
        let tree = lines.next().unwrap_or_default();
        match r.code {
            0 => Ok(Ok(tree.to_owned())),
            1 => {
                let files = lines.filter(|l| !l.is_empty()).map(str::to_owned);
                Ok(Err(files.collect()))
            }
            code => {
                let why = r.stderr.trim();
                Err(internal(format!("git merge-tree failed ({code}): {why}")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::store::Store;
    use crate::testkit::{commit_file, create, init_repo, runtime_at, sh_git, store};

    struct Repo {
        _dir: tempfile::TempDir,
        ws: PathBuf,
        /// Someone else's clone, where PRs are merged.
        hub: PathBuf,
        st: Arc<Store>,
        worktrees: Arc<Worktrees>,
        landed: Vec<Landed>,
    }

    struct Work {
        task: Task,
        dir: PathBuf,
        branch: String,
    }

    impl Repo {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("ws");
            init_repo(&repo);
            commit_file(&repo, "app.txt", "import a\n\nprint a\n");
            let origin = dir.path().join("origin.git");
            let url = origin.to_str().unwrap();
            sh_git(dir.path(), &["clone", "-q", "--bare", "ws", url]);
            sh_git(&repo, &["remote", "add", "origin", url]);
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
            Self {
                hub: dir.path().join("hub"),
                _dir: dir,
                ws: repo,
                st,
                worktrees,
                landed: Vec::new(),
            }
        }

        /// A top-level task whose worker took `below` in and committed `app` on top.
        async fn work(&self, below: Option<&Work>, app: &str) -> Work {
            let task = create(&self.st, json!({"title": "t"}));
            let made = self.worktrees.ensure(&task.id).await.unwrap();
            let dir = PathBuf::from(&made.path);
            if let Some(b) = below {
                sh_git(&dir, &["merge", "-q", "--no-edit", &b.branch]);
            }
            commit_file(&dir, "app.txt", app);
            let branch = self.worktrees.branch_of(&task.id);
            Work { task, dir, branch }
        }

        /// GitHub's "Squash and merge" of what `w`'s branch has now.
        fn squash(&mut self, w: &Work) {
            sh_git(&w.dir, &["push", "-q", "-f", "origin", &w.branch]);
            let hub = &self.hub;
            sh_git(hub, &["fetch", "-q", "origin"]);
            let from = format!("origin/{}", w.branch);
            sh_git(hub, &["merge", "-q", "--squash", &from]);
            sh_git(hub, &["commit", "-q", "-m", "Squashed"]);
            sh_git(hub, &["push", "-q", "origin", "HEAD:main"]);
            self.landed.push(Landed {
                head: sh_git(&w.dir, &["rev-parse", "HEAD"]),
                became: sh_git(hub, &["rev-parse", "HEAD"]),
            });
        }

        async fn follow(&self, w: &Work) -> Restacked {
            let (_, onto) = self.worktrees.fetch_default(&self.ws).await.unwrap();
            let plain = self.worktrees.follow(&self.ws, &w.task, &onto).await;
            assert!(
                matches!(plain, Ok(Restacked::Conflicts(_))),
                "git alone does it: {plain:?}"
            );
            self.worktrees
                .follow_landed(&self.ws, &w.task, &onto, &self.landed)
                .await
                .unwrap()
        }
    }

    fn app(w: &Work) -> String {
        std::fs::read_to_string(w.dir.join("app.txt")).unwrap()
    }

    /// Three in a row, merged one by one, the lower ones updated in between.
    #[tokio::test]
    async fn a_row_of_squashed_prs_never_conflicts_with_itself() {
        let mut r = Repo::new();
        let one = r.work(None, "import a\nimport b\n\nprint a b\n").await;
        let two = r
            .work(Some(&one), "import a\nimport b\nimport c\n\nprint a b c\n")
            .await;
        let last = "import a\nimport b\nimport c\nimport d\n\nprint a b c d\n";
        let three = r.work(Some(&two), last).await;

        r.squash(&one);
        commit_file(&r.hub, "other.txt", "beside it\n");
        sh_git(&r.hub, &["push", "-q", "origin", "HEAD:main"]);
        assert_eq!(r.follow(&two).await, Restacked::Done);
        assert_eq!(r.follow(&three).await, Restacked::Done);
        assert_eq!(app(&three), last);
        assert!(three.dir.join("other.txt").exists());

        r.squash(&two);
        assert_eq!(r.follow(&three).await, Restacked::Done);
        assert_eq!(app(&three), last);
        r.squash(&three);
        let main = std::fs::read_to_string(r.hub.join("app.txt")).unwrap();
        assert_eq!(main, last);
    }

    /// The README of round 7: git alone merges it without a conflict, with one line twice.
    #[tokio::test]
    async fn a_merge_that_would_land_a_line_twice_is_noticed() {
        let mut r = Repo::new();
        let one = r.work(None, "import a\n\nprint a\nonce\n").await;
        let two = r
            .work(Some(&one), "import a\n\nprint a\nonce\n\nmore\n")
            .await;
        let beside = r.work(None, "import a\nimport z\n\nprint a\n").await;
        r.squash(&one);
        let (_, onto) = r.worktrees.fetch_default(&r.ws).await.unwrap();
        for (w, wrongly) in [(&two, true), (&beside, false)] {
            let got = r
                .worktrees
                .lands_wrongly(&r.ws, &w.task, &onto, &r.landed)
                .await;
            assert_eq!(got.unwrap(), wrongly, "{}", w.task.title);
        }
    }

    /// A person changed the lower PR after the upper one was cut from it, and more on main.
    #[tokio::test]
    async fn what_a_person_changed_below_comes_along() {
        let mut r = Repo::new();
        let one = r.work(None, "import a\nimport b\n\nprint a b\n").await;
        let two = r
            .work(Some(&one), "import a\nimport b\n\nprint a b c\n")
            .await;
        commit_file(&one.dir, "app.txt", "import a\nimport B\n\nprint a b\n");
        r.squash(&one);
        assert_eq!(r.follow(&two).await, Restacked::Done);
        assert_eq!(app(&two), "import a\nimport B\n\nprint a b c\n");
    }

    /// Both changed the same line: an agent's or a person's call, and nothing moved.
    #[tokio::test]
    async fn a_real_conflict_stays_one() {
        let mut r = Repo::new();
        let one = r.work(None, "import a\n\nprint a b\n").await;
        let two = r.work(Some(&one), "import a\n\nprint a b c\n").await;
        commit_file(&one.dir, "app.txt", "import a\n\nprint a B\n");
        r.squash(&one);
        let before = sh_git(&two.dir, &["rev-parse", "HEAD"]);
        assert_eq!(
            r.follow(&two).await,
            Restacked::Conflicts(vec!["app.txt".into()])
        );
        assert_eq!(sh_git(&two.dir, &["rev-parse", "HEAD"]), before);
    }

    /// A PR beside it, whose work the branch never had, is not taken for its own past: the other
    /// one's change would silently be gone.
    #[tokio::test]
    async fn work_it_never_had_is_not_dropped() {
        let mut r = Repo::new();
        let one = r.work(None, "import a\nimport b\n\nprint a\n").await;
        let beside = r.work(None, "import a\nimport z\n\nprint a\n").await;
        r.squash(&one);
        let (_, onto) = r.worktrees.fetch_default(&r.ws).await.unwrap();
        let shared = r.worktrees.sharing(&r.ws, &beside.task, &onto).await;
        assert_eq!(shared.unwrap(), [beside.branch.as_str()]);
        assert_eq!(
            r.follow(&beside).await,
            Restacked::Conflicts(vec!["app.txt".into()])
        );
    }

    #[tokio::test]
    async fn branches_that_share_its_work_are_found_here_and_on_origin() {
        let r = Repo::new();
        let one = r.work(None, "import a\nimport b\n\nprint a\n").await;
        let two = r.work(Some(&one), "import a\nimport b\n\nprint b\n").await;
        r.work(None, "import q\n").await;
        sh_git(&one.dir, &["push", "-q", "origin", "HEAD:renamed-there"]);
        sh_git(&r.ws, &["fetch", "-q", "origin"]);
        let onto = "refs/remotes/origin/main";
        let got = r.worktrees.sharing(&r.ws, &two.task, onto).await.unwrap();
        let mut want = vec![one.branch, two.branch, "renamed-there".into()];
        want.sort();
        assert_eq!(got, want);
    }
}
