//! Somebody deleted a task's branch, and its folder with it, before the work was delivered. The card
//! said that the work was on that branch, and trying again failed for good (exploratory test,
//! 12/25). git keeps the commits for about two weeks, but only by their ids.

use std::path::Path;

use captain_core::Task;
use captain_protocol::CaptainError;

use super::ShipTrees;
use crate::domains::git::cmd::git;
use crate::domains::git::land::git_in;

/// Marks the card for the desktop app.
const GONE: &str = " was deleted before its work was delivered.";

impl ShipTrees {
    /// The card about a delivery that broke off with `why`.
    pub(super) async fn broke_off(
        &self,
        task: &Task,
        repo: &str,
        why: &str,
    ) -> Result<(), CaptainError> {
        let repo = Path::new(repo);
        let branch = self.worktrees.branch_of(&task.id);
        let tip = format!("refs/heads/{branch}");
        let args = ["show-ref", "--verify", "--quiet", &tip];
        let found = Box::pin(git(repo, &args, &self.worktrees.git_options(repo))).await;
        // 1 = no such branch; anything else says nothing about it.
        if found.code != 1 {
            return self.failed(task, why);
        }
        self.ask(
            task,
            &format!(
                "The branch {branch}{GONE} If you know its last commit, put the branch back and try again. Otherwise reopen the task to have the work done again. To put it back: {} branch {branch} <commit>",
                git_in(repo)
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::landing::tests::Setup;
    use crate::testkit::sh_git;

    #[tokio::test]
    async fn a_deleted_branch_is_named_and_the_work_goes_out_once_it_is_back() {
        let s = Setup::new();
        let t = s.work("a", "a.txt", "a\n").await;
        let branch = s.wt.branch_of(&t.id);
        let tip = sh_git(&s.ws, &["rev-parse", &branch]);
        let dir = s.wt.ensure(&t.id).await.unwrap().path;
        sh_git(&s.ws, &["worktree", "remove", "--force", &dir]);
        sh_git(&s.ws, &["branch", "-D", &branch]);
        s.passed(&t);
        s.ship.ship(&t.id).await.unwrap_err();
        let asks = s.asks();
        assert_eq!(asks.len(), 1, "{asks:?}");
        assert!(
            asks[0].contains(&format!("The branch {branch} was deleted")),
            "{asks:?}"
        );
        assert!(!asks[0].contains("Nothing is lost"), "{asks:?}");

        sh_git(&s.ws, &["branch", &branch, &tip]);
        s.ship.ship(&t.id).await.unwrap();
        assert_eq!(s.on_main("a.txt"), "a");
    }
}
