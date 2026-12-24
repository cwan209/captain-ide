//! A tree whose subtasks are all finished is not checked while the work of one is not in it yet:
//! it is being merged, or it has its own PR and that conflicts with another's
//! (`git/integration.rs`), and a card asks which goes first or how to fix the upper of two stacked
//! ones. Checked without it the tree passed and was done, which stopped the leader the card had
//! just gone to; the person got its question instead (exploratory TQ75, 12/24).

use captain_core::{AskListParams, AskState, TaskNode};
use captain_protocol::CaptainError;

use super::Leaders;
use crate::domains::git::integration::pr_conflicts;

impl Leaders {
    pub(super) fn not_joined(&self, below: &[TaskNode]) -> Result<bool, CaptainError> {
        let joining = |n: &&TaskNode| self.rt.joining.holds(&n.task.id);
        if let Some(n) = below.iter().find(joining) {
            self.lock().joining = Some(n.task.id.clone());
            return Ok(true);
        }
        let open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })?;
        Ok(open
            .iter()
            .filter(|a| pr_conflicts(a))
            .any(|a| below.iter().any(|n| a.task_id.as_ref() == Some(&n.task.id))))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::Leaders;
    use crate::testkit::Harness;

    #[tokio::test]
    async fn a_tree_waits_for_a_merge_under_way_and_for_two_prs_that_conflict() {
        let h = Harness::new(true).await;
        let id = |v: serde_json::Value| v["task"]["id"].as_str().unwrap().to_owned();
        let root = id(h.ok("task.create", json!({"title": "root"})).await);
        let part = id(h
            .ok("task.create", json!({"title": "part", "parentId": root}))
            .await);
        let nodes = h.store.query(captain_core::Core::task_nodes).unwrap();
        let below = [nodes[&part].clone()];
        let l = Leaders::new(Arc::clone(&h.rt), Arc::clone(&h.store), None);
        assert!(!l.not_joined(&below).unwrap());

        let held = h.rt.joining.hold(vec![part.clone()]);
        assert!(l.not_joined(&below).unwrap());
        assert_eq!(l.lock().joining.take(), Some(part.clone()));
        drop(held);
        assert!(!l.not_joined(&below).unwrap());

        for body in [
            "\"part\" (branch captain/part) has its own PR, and it conflicts with another finished subtask of this plan: conflicts in a.txt.",
            "\"part\" (branch captain/part) is stacked on the PR of captain/a, which was changed since, and the two conflict: conflicts in a.txt.",
        ] {
            let p = captain_core::CreateAskParams {
                body: body.into(),
                task_id: Some(part.clone()),
                kind: Some(captain_core::AskKind::Stuck),
                route_to: Some("user".into()),
                ..captain_core::CreateAskParams::default()
            };
            let card = h
                .store
                .command_as("system", |c, ctx| c.ask_create(ctx, &p))
                .unwrap();
            assert!(l.not_joined(&below).unwrap(), "{body}");
            assert!(l.lock().joining.is_none(), "a closed card pokes by itself");
            h.ok("ask.dismiss", json!({"id": card.ask.id})).await;
            assert!(!l.not_joined(&below).unwrap(), "{body}");
        }
    }
}
