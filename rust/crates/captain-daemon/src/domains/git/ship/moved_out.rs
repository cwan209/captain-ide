//! A finished subtask moved out of its tree is a task of its own, or one with its own PR: nothing
//! takes its work along any more. It showed done with the work on its branch only, and nobody was
//! told; when the tree it left was cancelled, the work was gone from sight (exploratory 12/23). The
//! move does not say to deliver it, so the person gets the card that offers to.

use std::path::Path;

use captain_core::Task;
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::borrowed::parents_before;
use crate::domains::git::worktrees::branch_of;
use crate::events::Committed;

/// Tasks that got another parent.
pub(super) fn moved(batch: &Committed) -> Vec<String> {
    batch
        .0
        .iter()
        .filter(|e| e.json.get("type").and_then(|v| v.as_str()) == Some("task.moved"))
        .filter_map(|e| {
            let from = e.json.pointer("/payload/before/parentId")?.as_str()?;
            let to = e.json.pointer("/payload/after/parentId");
            // Put elsewhere in the same list is a move too.
            (to.and_then(|v| v.as_str()) != Some(from)).then(|| e.entity_id.clone())
        })
        .collect()
}

impl ShipTrees {
    pub(super) async fn moved_out(&self, id: &str) -> Result<(), CaptainError> {
        let Some((task, repo, _)) = self.finished_tree(id)? else {
            return self.kept_back(id).await;
        };
        // It has a PR, or landed, or the person was told about it.
        if self.heard_of(&task)? {
            return Ok(());
        }
        if self.went_with_old_tree(&task, Path::new(&repo)).await? {
            return Ok(());
        }
        self.offer(&task, &repo).await
    }

    /// A tree `task` was moved out of was finished with its work inside, and delivers it.
    pub(super) async fn went_with_old_tree(
        &self,
        task: &Task,
        repo: &Path,
    ) -> Result<bool, CaptainError> {
        let tip = format!("refs/heads/{}", branch_of(&task.id));
        for from in self.store.query(|c| parents_before(c, &task.id))? {
            // The one it was under, or one further up that has that one's work.
            let mut at = Some(from);
            while let Some(id) = at {
                // Deleted since, perhaps.
                let Ok(old) = self.store.query(|c| c.task_row(&id)) else {
                    break;
                };
                let into = format!("refs/heads/{}", branch_of(&id));
                if old.pr_per_subtask != Some(true)
                    && self.finished_tree(&id)?.is_some()
                    && self.worktrees.is_ancestor(repo, &tip, &into).await
                {
                    return Ok(true);
                }
                at = old.parent_id;
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use captain_core::domains::tasks::MoveParams;
    use captain_core::{Task, TaskIntent};

    use super::super::landing::tests::Setup;
    use crate::testkit::{commit_file, create, set_intent, sh_git};
    use serde_json::json;
    use std::path::Path;

    fn move_out(s: &Setup, kid: &Task) {
        let version = s.st.query(|c| c.task_row(&kid.id)).unwrap().version;
        let p = MoveParams {
            id: kid.id.clone(),
            new_parent_id: None,
            before: None,
            expect_version: version,
        };
        s.st.command_as("user", |c, ctx| c.task_move(ctx, &p))
            .unwrap();
    }

    /// A checked task moved out of `from`, which has its work when `merged`.
    async fn out_of(s: &Setup, from: TaskIntent, merged: bool) -> (Task, Task) {
        let old = create(&s.st, json!({"title": "old"}));
        let kid = create(&s.st, json!({"title": "kid", "parentId": old.id}));
        let dir = s.wt.ensure(&kid.id).await.unwrap().path;
        commit_file(Path::new(&dir), "kid.txt", "k\n");
        let dir = s.wt.ensure(&old.id).await.unwrap().path;
        if merged {
            let kid = super::branch_of(&kid.id);
            let merge = ["merge", "-q", "--no-ff", "--no-edit", &kid];
            sh_git(Path::new(&dir), &merge);
        }
        s.passed(&kid);
        set_intent(&s.st, &old.id, from);
        move_out(s, &kid);
        s.ship.moved_out(&kid.id).await.unwrap();
        (old, kid)
    }

    #[tokio::test]
    async fn the_person_is_asked_about_work_taken_out_of_an_unfinished_tree() {
        for from in [TaskIntent::Todo, TaskIntent::Cancelled] {
            let s = Setup::new();
            out_of(&s, from, true).await;
            assert_eq!(s.asks().len(), 1);
            assert!(!s.ws.join("kid.txt").exists());
            s.answer("Merge it").await;
            assert_eq!(s.on_main("kid.txt"), "k");
        }
    }

    #[tokio::test]
    async fn a_finished_tree_delivers_what_it_has() {
        let s = Setup::new();
        out_of(&s, TaskIntent::Done, true).await;
        assert!(s.asks().is_empty(), "{:?}", s.asks());
        let s = Setup::new();
        out_of(&s, TaskIntent::Done, false).await;
        assert_eq!(s.asks().len(), 1);
    }

    #[tokio::test]
    async fn the_card_goes_once_the_old_tree_delivers_it_after_all() {
        let s = Setup::new();
        let (old, kid) = out_of(&s, TaskIntent::Todo, true).await;
        s.ship.close_settled_cards().await.unwrap();
        assert_eq!(s.open_cards().len(), 1);
        set_intent(&s.st, &old.id, TaskIntent::Done);
        s.ship.close_settled_cards().await.unwrap();
        assert!(s.open_cards().is_empty(), "{}", kid.id);
    }

    #[tokio::test]
    async fn a_tree_further_up_delivers_it_too() {
        let s = Setup::new();
        let (mid, kid) = out_of(&s, TaskIntent::Done, true).await;
        let top = create(&s.st, json!({"title": "top"}));
        let dir = s.wt.ensure(&top.id).await.unwrap().path;
        let branch = super::branch_of(&mid.id);
        let merge = ["merge", "-q", "--no-ff", "--no-edit", &branch];
        sh_git(Path::new(&dir), &merge);
        let version = s.st.query(|c| c.task_row(&mid.id)).unwrap().version;
        let p = MoveParams {
            id: mid.id,
            new_parent_id: Some(top.id.clone()),
            before: None,
            expect_version: version,
        };
        s.st.command_as("user", |c, ctx| c.task_move(ctx, &p))
            .unwrap();
        let went = s.ship.went_with_old_tree(&kid, &s.ws);
        assert!(!went.await.unwrap(), "the top is not finished");
        set_intent(&s.st, &top.id, TaskIntent::Done);
        assert!(s.ship.went_with_old_tree(&kid, &s.ws).await.unwrap());
    }

    #[test]
    fn a_new_place_in_the_same_list_is_not_a_move_out() {
        let s = Setup::new();
        let top = create(&s.st, json!({"title": "top"}));
        let kid = create(&s.st, json!({"title": "kid", "parentId": top.id}));
        let _other = create(&s.st, json!({"title": "other", "parentId": top.id}));
        let head = s.st.query(captain_core::Core::last_seq).unwrap();
        let go = |to: Option<String>, version| {
            let p = MoveParams {
                id: kid.id.clone(),
                new_parent_id: to,
                before: None,
                expect_version: version,
            };
            s.st.command_as("user", |c, ctx| c.task_move(ctx, &p))
                .unwrap();
        };
        go(Some(top.id), kid.version);
        go(None, kid.version + 1);
        let events = crate::domains::heard::since(&s.st, u64::try_from(head).unwrap(), "task");
        assert_eq!(
            super::moved(&events.unwrap()),
            std::slice::from_ref(&kid.id)
        );
    }
}
