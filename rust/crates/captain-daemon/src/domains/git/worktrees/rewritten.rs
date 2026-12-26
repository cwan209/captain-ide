//! A subtask whose worker rewrote commits that are in the parent's branch already (`git commit
//! --amend`, a rebase, a reset): handed on early, or merged before a check sent it back. Git
//! compares both with a time before either, so an amended file conflicted with its own older self,
//! and a file that was given up went out with the whole (exploratory test, 12/26).

use std::path::Path;

use captain_protocol::CaptainError;

use super::Worktrees;

/// The first line of `log` (parents, tab, subject) that is a merge of `branch`: its two parents.
fn merge_of(log: &str, branch: &str) -> Option<(String, String)> {
    let subject = format!("Merge {branch}");
    log.lines()
        .filter_map(|l| l.split_once('\t'))
        .find(|(_, s)| *s == subject)
        .and_then(|(parents, _)| parents.split_once(' '))
        .map(|(before, had)| (before.to_owned(), had.to_owned()))
}

impl Worktrees {
    /// The last merge of `branch` on the first-parent line of `range`: what was there before, and
    /// the commit it brought.
    async fn last_merge(&self, cwd: &Path, branch: &str, range: &str) -> Option<(String, String)> {
        let log = [
            "log",
            "--first-parent",
            "--merges",
            "--format=%P%x09%s",
            range,
        ];
        merge_of(&self.raw(cwd, &log).await.stdout, branch)
    }

    /// The commit of `branch` that `above` has, when the branch itself no longer has it.
    pub(super) async fn handed_and_rewritten(
        &self,
        repo: &Path,
        branch: &str,
        above: &str,
    ) -> Option<String> {
        let tip = format!("refs/heads/{branch}");
        let range = format!("{tip}..refs/heads/{above}");
        let (_, had) = self.last_merge(repo, branch, &range).await?;
        (!self.is_ancestor(repo, &had, &tip).await).then_some(had)
    }

    /// The commit of `branch` that was handed on in the part its task was in before it was moved to
    /// the one of `above`, which has none of it.
    pub(super) async fn handed_before_a_move(
        &self,
        repo: &Path,
        branch: &str,
        above: &str,
        base: &str,
    ) -> Option<String> {
        let here = format!("{base}..refs/heads/{above}");
        if self.last_merge(repo, branch, &here).await.is_some() {
            return None;
        }
        let log = ["log", "--merges", "--format=%P%x09%s", "--branches"];
        let log = self.raw(repo, &[&log[..], &["--not", base]].concat()).await;
        merge_of(&log.stdout, branch).map(|(_, had)| had)
    }

    /// What to merge for `branch` into the branch checked out in `cwd`: its tip, or, when that left
    /// out commits it had there, a commit that says the tip takes their place.
    pub(super) async fn over_rewritten(
        &self,
        cwd: &Path,
        branch: &str,
    ) -> Result<String, CaptainError> {
        let tip = format!("refs/heads/{branch}");
        let range = format!("{tip}..HEAD");
        let Some((before, had)) = self.last_merge(cwd, branch, &range).await else {
            return Ok(tip);
        };
        let (before, had) = (before.as_str(), had.as_str());
        if self.is_ancestor(cwd, had, &tip).await {
            return Ok(tip);
        }
        // Such a commit has the older ones as its second parent; what it stands for is its first.
        let instead = format!("{branch}: in place of its earlier commits");
        let said = self.g(cwd, &["log", "-1", "--format=%s", had]).await?;
        let first = format!("{had}^1");
        let theirs = if said.trim() == instead { &first } else { had };
        if self.is_ancestor(cwd, theirs, &tip).await {
            return Ok(tip);
        }
        // Work of others that the rewriting lost stays: only its own is the worker's to give up.
        let left_out = ["rev-list", "--count", theirs, "--not", &tip];
        let all = self.g(cwd, &left_out).await?;
        let own = self.g(cwd, &[&left_out[..], &[before]].concat()).await?;
        if all != own {
            return Ok(tip);
        }
        let mut args = self.ident(cwd).await;
        args.extend(
            ["commit-tree", "-p", &tip, "-p", had, "-m"]
                .map(str::to_owned)
                .into_iter()
                .chain([instead, format!("{tip}^{{tree}}")]),
        );
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        Ok(self.g(cwd, &args).await?.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use captain_core::TaskIntent;
    use captain_core::domains::tasks::AddDepParams;
    use serde_json::json;

    use super::super::tests::{Fx, fx};
    use crate::testkit::{commit_file, create, set_intent, sh_git};

    struct Early {
        f: Fx,
        root: String,
        engine: String,
        at: PathBuf,
        whole: PathBuf,
    }

    /// `engine.txt` is handed on, and a task beside it has built on it.
    async fn handed_on() -> Early {
        let f = fx();
        let root = create(&f.store, json!({"title": "site"})).id;
        let sub = |title: &str| create(&f.store, json!({"title": title, "parentId": root})).id;
        let (engine, page) = (sub("engine"), sub("page"));
        let dep = AddDepParams {
            blocker_id: engine.clone(),
            blocked_id: page.clone(),
        };
        f.store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
        let at = PathBuf::from(f.wt.ensure(&engine).await.unwrap().path);
        commit_file(&at, "engine.txt", "first\n");
        f.wt.hand_on(&engine, None).await.unwrap();
        let its = PathBuf::from(f.wt.ensure(&page).await.unwrap().path);
        commit_file(&its, "page.txt", "page\n");
        set_intent(&f.store, &page, TaskIntent::Done);
        assert!(f.wt.integrate(&root).await.unwrap().is_empty());
        let whole = PathBuf::from(f.wt.ensure(&root).await.unwrap().path);
        Early {
            f,
            root,
            engine,
            at,
            whole,
        }
    }

    impl Early {
        async fn done(&self) {
            set_intent(&self.f.store, &self.engine, TaskIntent::Done);
            let left = self.f.wt.integrate(&self.root).await.unwrap();
            assert!(left.is_empty(), "{left:?}");
            assert!(self.whole.join("page.txt").exists());
            assert!(self.f.wt.integrate(&self.root).await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn an_amended_commit_takes_the_place_of_the_one_handed_on() {
        let e = handed_on().await;
        std::fs::write(e.at.join("engine.txt"), "second\n").unwrap();
        sh_git(&e.at, &["commit", "-q", "-a", "--amend", "-m", "engine"]);
        e.f.wt.hand_on(&e.engine, None).await.unwrap();
        // And once more, on top of a merge that already replaced one.
        std::fs::write(e.at.join("engine.txt"), "third\n").unwrap();
        sh_git(&e.at, &["commit", "-q", "-a", "--amend", "-m", "engine"]);
        e.done().await;
        let text = std::fs::read_to_string(e.whole.join("engine.txt")).unwrap();
        assert_eq!(text, "third\n");
    }

    #[tokio::test]
    async fn a_file_given_up_after_it_was_handed_on_does_not_go_out() {
        let e = handed_on().await;
        sh_git(&e.at, &["reset", "-q", "--hard", "HEAD~1"]);
        commit_file(&e.at, "motor.txt", "motor\n");
        e.done().await;
        assert!(e.whole.join("motor.txt").exists());
        assert!(!e.whole.join("engine.txt").exists());
    }

    #[tokio::test]
    async fn work_of_others_that_a_reset_lost_stays() {
        let e = handed_on().await;
        let into = e.f.wt.branch_of(&e.root);
        sh_git(&e.at, &["merge", "-q", "--no-edit", &into]);
        commit_file(&e.at, "tests.txt", "tests\n");
        e.f.wt.hand_on(&e.engine, None).await.unwrap();
        sh_git(&e.at, &["reset", "-q", "--hard", "main"]);
        commit_file(&e.at, "motor.txt", "motor\n");
        e.done().await;
        assert!(e.whole.join("motor.txt").exists());
    }
}
