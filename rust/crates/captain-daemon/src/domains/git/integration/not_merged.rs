//! Merging finished subtasks into their parent's branch can fail before git gets to a conflict: the
//! repository was moved, the parent's branch was deleted. It was a line in daemon.log, while the
//! next subtask started without that work. The person gets one card, closed by the next merge that
//! goes through.

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, CreateAskParams, TaskIntent};
use captain_protocol::{AskReason, CaptainError};

use super::{DOES_NOT_MERGE, Integration, OWN_PR};
use crate::domains::git::worktrees::MergeProblem;
use crate::run_control::short_id;

/// How the card starts and goes on: what the desktop app reads, and how a card from before cards
/// had a reason is known.
const LEAD: &str = "Quoll could not merge the finished subtasks of \"";
const AGAIN: &str = " It tries again when another subtask finishes";

impl Integration {
    /// Merges `parent`'s finished subtasks; what stops that is told on a card.
    pub(in crate::domains::git) async fn integrate(&self, parent: &str) {
        let res = self.worktrees.integrate(parent).await;
        if let Err(e) = &res {
            tracing::error!(task = parent, error = %e, "merging into a parent branch failed");
        }
        if let Ok(left) = &res
            && let Err(e) = self.close_merged(parent, left)
        {
            tracing::error!(task = parent, error = %e, "could not close the cards of merged subtasks");
        }
        if let Err(e) = &res
            && self.waits_for_agent(parent, e)
        {
            return;
        }
        if let Err(e) = self.tell(parent, res.err().as_ref()) {
            tracing::error!(task = parent, error = %e, "could not tell that a merge failed");
        }
    }

    /// A finished subtask that is not among the problems has merged: its conflict is over.
    fn close_merged(&self, parent: &str, left: &[MergeProblem]) -> Result<(), CaptainError> {
        for a in self.conflict_cards(None)? {
            let Some(id) = a.task_id.as_deref() else {
                continue;
            };
            let t = self.store.query(|c| c.task_get(id))?.task.task;
            if t.parent_id.as_deref() == Some(parent)
                && t.intent == TaskIntent::Done
                && !left.iter().any(|p| p.task_id == id)
            {
                self.close(vec![a], "merged")?;
            }
        }
        Ok(())
    }

    /// A conflict the person resolved in git is merged when the task above it is verified, which
    /// asks nobody here: the card stayed after everything was delivered (exploratory TQ51, 12/23).
    pub(super) async fn close_solved_by_hand(&self, done: &str) -> Result<(), CaptainError> {
        let parent = self.store.query(|c| c.task_row(done))?;
        // There the card is about two PRs, which conflict all the same.
        if parent.intent != TaskIntent::Done || parent.pr_per_subtask == Some(true) {
            return Ok(());
        }
        let mut cards = Vec::new();
        for a in self.conflict_cards(None)? {
            let Some(id) = a.task_id.as_deref() else {
                continue;
            };
            let kid = self.store.query(|c| c.task_row(id))?;
            if kid.intent == TaskIntent::Done && kid.parent_id.as_deref() == Some(done) {
                cards.push(a);
            }
        }
        if cards.is_empty() {
            return Ok(());
        }
        let left = self.worktrees.left_out(done).await?;
        cards.retain(|a| !left.iter().any(|l| a.task_id.as_ref() == Some(&l.task_id)));
        self.close(cards, "merged")
    }

    fn tell(&self, parent: &str, failed: Option<&CaptainError>) -> Result<(), CaptainError> {
        let open = self.cards(parent)?;
        let Some(err) = failed else {
            return self.close(open, "merged");
        };
        let task = self.store.query(|c| c.task_get(parent))?.task.task;
        if task.archived_at.is_some()
            || matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled)
        {
            return Ok(());
        }
        let body = format!(
            "{LEAD}{}\" into its branch: {}.{AGAIN} and before the task is verified. Until then subtasks that start now lack that work. Once the cause is fixed, `capi task verify {}` does both.",
            task.title,
            err.body.message.trim().trim_end_matches('.'),
            short_id(&task.id)
        );
        if open.iter().any(|a| a.text() == body) {
            return Ok(());
        }
        self.close(open, "failed again")?;
        let p = CreateAskParams {
            body,
            task_id: Some(task.id),
            kind: Some(AskKind::Stuck),
            reason: Some(AskReason::MergeFailed),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }

    /// The open cards about a finished subtask that conflicts with its parent's branch: `task`'s,
    /// or everyone's.
    pub(super) fn conflict_cards(&self, task: Option<&str>) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self.stuck_cards(task)?;
        open.retain(|a| {
            a.is_for(AskReason::MergeConflict)
                || (a.reason.is_none()
                    && (a.body.contains(DOES_NOT_MERGE) || a.body.contains(OWN_PR)))
        });
        Ok(open)
    }

    fn cards(&self, parent: &str) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self.stuck_cards(Some(parent))?;
        open.retain(|a| {
            a.is_for(AskReason::MergeFailed) || (a.reason.is_none() && a.text().starts_with(LEAD))
        });
        Ok(open)
    }

    fn stuck_cards(&self, task: Option<&str>) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                task_id: task.map(str::to_owned),
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })?;
        open.retain(|a| a.kind == AskKind::Stuck && a.author == "system");
        Ok(open)
    }

    pub(super) fn close(&self, asks: Vec<Ask>, why: &str) -> Result<(), CaptainError> {
        for a in asks {
            let p = DismissParams {
                id: a.id,
                reason: Some(why.to_owned()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use captain_core::{AskListParams, AskState};
    use serde_json::json;

    use crate::testkit::{Harness, commit_file, create, set_intent};
    use captain_core::TaskIntent;

    #[tokio::test]
    async fn a_merge_that_cannot_run_is_one_card_until_it_does() {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "root"}));
        h.domains.worktrees.ensure(&root.id).await.unwrap();
        let kid = create(&h.store, json!({"title": "kid", "parentId": root.id}));
        let wk = h.domains.worktrees.ensure(&kid.id).await.unwrap();
        commit_file(std::path::Path::new(&wk.path), "a.txt", "a\n");
        // The listener is not what this tests: finish the subtask where it can't merge.
        let away = h.dir.path().join("moved");
        std::fs::rename(&h.ws, &away).unwrap();
        set_intent(&h.store, &kid.id, TaskIntent::Done);
        let open = || {
            h.store
                .query(|c| {
                    c.ask_list(&AskListParams {
                        task_id: Some(root.id.clone()),
                        state: Some(AskState::Open),
                        ..AskListParams::default()
                    })
                })
                .unwrap()
                .items
        };
        let integ = &h.domains.integration;
        for _ in 0..2 {
            integ.integrate(&root.id).await;
            let cards = open();
            assert_eq!(cards.len(), 1, "{cards:?}");
            assert_eq!(cards[0].route_to, "user");
            assert!(
                cards[0].is_for(captain_protocol::AskReason::MergeFailed),
                "{cards:?}"
            );
            assert!(cards[0].body.starts_with(super::LEAD), "{}", cards[0].body);
        }
        std::fs::rename(&away, &h.ws).unwrap();
        integ.integrate(&root.id).await;
        assert!(open().is_empty(), "{:?}", open());
    }
}
