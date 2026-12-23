//! A finished subtask moved under another task (exploratory D20, 12/22): it showed done there while
//! the new parent's branch had none of its commits, and nobody was told.

use std::sync::Arc;

use captain_core::domains::tasks::LogParams;
use captain_core::{AskKind, Core, CreateAskParams, TaskIntent};
use captain_protocol::CaptainError;

use super::integration::Integration;
use crate::domains::heard::since;
use crate::events::{Committed, PublishedEvent};

impl Integration {
    /// Bus listener, under the store lock: only reads the batch.
    pub(super) fn on_moved(self: &Arc<Self>, batch: &Committed) {
        let moved =
            |e: &&PublishedEvent| e.json.get("type").and_then(|v| v.as_str()) == Some("task.moved");
        for e in batch.0.iter().filter(moved) {
            self.brought.begin(e.seq);
            let (me, id, seq) = (Arc::clone(self), e.entity_id.clone(), e.seq);
            tokio::spawn(async move {
                if let Err(e) = me.moved(&id).await {
                    tracing::warn!(task = id, error = %e, "could not bring a moved task's work along");
                }
                // While the daemon stops, git and the store refuse: the next one does it.
                if !me.rt.shutdown.is_cancelled() {
                    me.brought.saved(seq);
                }
            });
        }
    }

    /// What was moved just before the last daemon stopped (exploratory C19, 12/23).
    pub(super) fn catch_up_moved(self: &Arc<Self>) -> Result<(), CaptainError> {
        let head = self.store.query(Core::last_seq)?;
        // None: the first start with this mark, and nobody knows what became of older ones.
        if let Some(mark) = self.brought.before {
            self.on_moved(&since(&self.store, mark, "task")?);
        }
        self.brought.saved(u64::try_from(head).unwrap_or(0));
        Ok(())
    }

    pub(super) async fn moved(&self, id: &str) -> Result<(), CaptainError> {
        let task = self.store.query(|c| c.task_row(id))?;
        let (TaskIntent::Done, Some(parent)) = (task.intent, &task.parent_id) else {
            return Ok(());
        };
        let parent = self.store.query(|c| c.task_row(parent))?;
        let mut left = self.worktrees.left_out(&parent.id).await?;
        left.retain(|l| l.task_id == task.id);
        let Some(lost) = left.first() else {
            return Ok(());
        };
        match parent.intent {
            // Cancelled lands nothing. While verified, merging would change the worktree under its
            // verifier; the check before landing stops the tree and says what it lacks.
            TaskIntent::Cancelled | TaskIntent::Verify => Ok(()),
            // Finished: what it delivered does not change by itself.
            TaskIntent::Done => {
                let ask = CreateAskParams {
                    body: format!(
                        "\"{}\" was moved under \"{}\", which was already finished: it shows done there, but what \"{}\" delivered does not have its work. That work is on branch {}. It goes out with the task it came from, if it was merged there and that task is finished; otherwise merge the branch by hand.",
                        task.title, parent.title, parent.title, lost.branch
                    ),
                    task_id: Some(parent.id.clone()),
                    kind: Some(AskKind::Event),
                    route_to: Some("user".into()),
                    ..CreateAskParams::default()
                };
                self.store
                    .command_as("system", |c, ctx| c.ask_create(ctx, &ask))?;
                Ok(())
            }
            TaskIntent::Todo | TaskIntent::Blocked => {
                self.integrate(&parent.id).await;
                let mut still = self.worktrees.left_out(&parent.id).await?;
                still.retain(|l| l.task_id == task.id);
                // A conflict has been taken up already, as for any finished subtask.
                if !still.is_empty() {
                    return Ok(());
                }
                let log = LogParams {
                    id: parent.id.clone(),
                    kind: "note".into(),
                    text: format!(
                        "\"{}\" was moved here already finished: its work, with what it was built on, is merged into this task's branch. The task it came from keeps its copy.",
                        task.title
                    ),
                };
                self.store
                    .command_as("system", |c, ctx| c.task_log(ctx, &log))?;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use captain_core::domains::tasks::MoveParams;
    use captain_core::{AskListParams, Task, TaskIntent};
    use serde_json::json;

    use super::Integration;
    use crate::domains::asks::Asks;
    use crate::domains::git::worktrees::tests::{Fx, fx};
    use crate::testkit::{commit_file, create, set_intent};

    /// A finished subtask with one commit, moved under a task of `intent`.
    async fn moved_under(f: &Fx, intent: TaskIntent) -> (Task, String) {
        let old = create(&f.store, json!({"title": "old"}));
        let new = create(&f.store, json!({"title": "new"}));
        let kid = create(&f.store, json!({"title": "kid", "parentId": old.id}));
        for t in [&old, &new] {
            f.wt.ensure(&t.id).await.unwrap();
        }
        let w = f.wt.ensure(&kid.id).await.unwrap();
        commit_file(Path::new(&w.path), "kid.txt", "k");
        set_intent(&f.store, &kid.id, TaskIntent::Done);
        set_intent(&f.store, &new.id, intent);
        let version = f
            .store
            .query(|c| c.task_get(&kid.id))
            .unwrap()
            .task
            .task
            .version;
        let p: MoveParams = serde_json::from_value(
            json!({"id": kid.id, "expectVersion": version, "newParentId": new.id}),
        )
        .unwrap();
        f.store
            .command_as("user", |c, ctx| c.task_move(ctx, &p))
            .unwrap();
        (new, kid.id)
    }

    fn integration(f: &Fx) -> Arc<Integration> {
        let asks = Asks::new(Arc::clone(&f.rt), Arc::clone(&f.store));
        Integration::new(Arc::clone(&f.rt), Arc::clone(&f.store), &f.wt, asks)
    }

    #[tokio::test]
    async fn its_work_goes_with_it() {
        let f = fx();
        let (new, kid) = moved_under(&f, TaskIntent::Todo).await;
        integration(&f).moved(&kid).await.unwrap();
        assert!(Path::new(&f.wt.path_for(&new.id)).join("kid.txt").exists());
    }

    #[tokio::test]
    async fn a_finished_parent_gets_a_card_instead() {
        let f = fx();
        let (new, kid) = moved_under(&f, TaskIntent::Done).await;
        integration(&f).moved(&kid).await.unwrap();
        assert!(!Path::new(&f.wt.path_for(&new.id)).join("kid.txt").exists());
        let asks = f
            .store
            .query(|c| c.ask_list(&AskListParams::default()))
            .unwrap();
        assert_eq!(asks.items.len(), 1);
        assert!(
            asks.items[0].body.contains("\"kid\""),
            "{}",
            asks.items[0].body
        );
    }
}
