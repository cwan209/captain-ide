//! A subtask finished while the agent of the task above it solved a merge of its own in the same
//! worktree. The person got a red card about it, which went away by itself 25 seconds later (real
//! Claude, 12/25). The subtask's work goes in when that agent stops; only a merge it then leaves
//! open is told. The whole is not checked before that either (`Runtime::joining`): the person was told
//! that it "would go out without finished work", and it was never checked again (exploratory TQ110,
//! 12/25).

use std::sync::{Arc, PoisonError};

use captain_core::{Run, RunListParams, RunState, TaskIntent};
use captain_protocol::CaptainError;

use super::Integration;
use crate::archiving::Held;
use crate::domains::git::checkout_state::is_half_way;

const fn at_work(state: RunState) -> bool {
    matches!(
        state,
        RunState::Starting | RunState::Working | RunState::WaitingPermission
    )
}

impl Integration {
    /// Whether `failed`, the merge into `parent`'s branch, is tried again by itself (`go_on`).
    pub(super) fn waits_for_agent(&self, parent: &str, failed: &CaptainError) -> bool {
        if !is_half_way(&failed.body.message) {
            return false;
        }
        let nodes = self.store.query(captain_core::Core::task_nodes);
        let nodes = nodes.unwrap_or_default();
        let nodes = nodes.values().map(|n| &n.task);
        let done = nodes
            .filter(|t| t.parent_id.as_deref() == Some(parent) && t.intent == TaskIntent::Done);
        let held = self.rt.joining.hold(done.map(|t| t.id.clone()).collect());
        // Before the look at the runs: one that stops in between finds it.
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(parent.to_owned(), held);
        let live = RunListParams {
            task_id: Some(parent.to_owned()),
            live: Some(true),
            ..RunListParams::default()
        };
        let runs = self.store.query(|c| c.run_list(&live));
        let busy = runs.is_ok_and(|r| r.items.iter().any(|r| at_work(r.state)));
        // Not there any more: that run stopped, and `go_on` tries again.
        busy || self.no_longer_waits(parent).is_none()
    }

    fn no_longer_waits(&self, parent: &str) -> Option<Held> {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(parent)
    }

    /// `run` changed: merges what waited for it to stop.
    pub(super) fn go_on(self: &Arc<Self>, run: &Run) {
        let Some(task) = run.task_id.clone() else {
            return;
        };
        if at_work(run.state) {
            return;
        }
        let Some(held) = self.no_longer_waits(&task) else {
            return;
        };
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.integrate(&task).await;
            drop(held);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use captain_core::domains::runs::TransitionParams;
    use captain_core::{AskListParams, AskState, Confidence, Run, RunRole, RunState, TaskIntent};
    use serde_json::json;

    use crate::run_control::RunChanged;
    use crate::testkit::{Harness, commit_file, create, live_run, set_intent, settle, sh_git};

    fn moves(h: &Harness, run: &Run, to: RunState) -> Run {
        let p = TransitionParams {
            id: run.id.clone(),
            to,
            confidence: Confidence::Certain,
            signal: None,
            exit_code: None,
        };
        let now = h
            .store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap()
            .run
            .run;
        h.rt.bus.emit(&RunChanged(now.clone()));
        now
    }

    /// Whether the agent finishes its merge before it stops.
    async fn subtask_done_in_a_merge(finishes: bool) {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "root"}));
        let wr = h.domains.worktrees.ensure(&root.id).await.unwrap();
        let dir = Path::new(&wr.path);
        let kid = create(&h.store, json!({"title": "kid", "parentId": root.id}));
        let wk = h.domains.worktrees.ensure(&kid.id).await.unwrap();
        commit_file(Path::new(&wk.path), "kid.txt", "kid\n");
        sh_git(&h.ws, &["branch", "other"]);
        commit_file(dir, "a.txt", "mine\n");
        sh_git(&h.ws, &["checkout", "-q", "other"]);
        commit_file(&h.ws, "a.txt", "theirs\n");
        // It stops at the conflict, and the test goes on.
        let begin = "alias.begin=!git merge -q other || true";
        sh_git(dir, &["-c", begin, "begin"]);
        let run = live_run(&h.store, Some(&root.id), RunRole::Worker);
        let run = moves(&h, &run, RunState::Working);

        let open = || {
            let of_root = AskListParams {
                task_id: Some(root.id.clone()),
                state: Some(AskState::Open),
                ..AskListParams::default()
            };
            h.store.query(|c| c.ask_list(&of_root)).unwrap().items
        };
        set_intent(&h.store, &kid.id, TaskIntent::Done);
        h.domains.integration.integrate(&root.id).await;
        settle().await;
        assert!(open().is_empty(), "{:?}", open());
        assert!(!dir.join("kid.txt").exists());
        // Nor is the whole checked without it.
        assert!(h.rt.joining.holds(&kid.id));

        if finishes {
            std::fs::write(dir.join("a.txt"), "both\n").unwrap();
            sh_git(dir, &["add", "a.txt"]);
            sh_git(dir, &["commit", "-q", "--no-edit"]);
        }
        moves(&h, &run, RunState::Idle);
        for _ in 0..100 {
            if dir.join("kid.txt").exists() || !open().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        h.rt.joining.over(&kid.id).await;
        assert_eq!(dir.join("kid.txt").exists(), finishes);
        assert_eq!(open().len(), usize::from(!finishes), "{:?}", open());
    }

    #[tokio::test]
    async fn a_subtask_waits_for_the_merge_of_the_agent_above_it() {
        subtask_done_in_a_merge(true).await;
    }

    #[tokio::test]
    async fn a_merge_that_agent_leaves_open_is_told() {
        subtask_done_in_a_merge(false).await;
    }
}
