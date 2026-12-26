//! `task.handOn`, and the same by itself when a task goes to its check: a check passes nearly
//! always (689 of 737 on real work, 12/26), and those that wait for the task stood still meanwhile.

use std::sync::Arc;

use captain_protocol::CaptainError;
use serde::Deserialize;

use super::{Integration, became};
use crate::domains::git::worktrees::Handed;
use crate::events::Committed;

/// Off, tasks start only once what they wait for is done, or was handed on by its agent.
pub(super) const BY_ITSELF: &str = "CAPTAIN_HAND_ON";

#[derive(Debug, Deserialize)]
pub struct Params {
    pub id: String,
    pub to: Option<Vec<String>>,
}

impl Integration {
    pub(super) async fn hand_on(&self, p: &Params) -> Result<Handed, CaptainError> {
        self.worktrees.hand_on(&p.id, p.to.as_deref()).await
    }

    pub(super) fn on_checked(self: &Arc<Self>, batch: &Committed) {
        for id in became(batch, "verify") {
            let me = Arc::clone(self);
            // The store is not to be asked in here: it tells of this while it is held.
            tokio::spawn(async move {
                let waits = me.store.query(|c| c.task_waiting_for(&id));
                if !waits.is_ok_and(|w| !w.is_empty()) {
                    return;
                }
                match me.worktrees.hand_on(&id, None).await {
                    Ok(h) if h.to.is_empty() => {}
                    Ok(h) => tracing::info!(task = id, to = ?h.to, "handed on before its check"),
                    // They start once it is done, and what is wrong is told then.
                    Err(e) => tracing::info!(task = id, why = %e, "not handed on before its check"),
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use captain_core::TaskIntent;
    use captain_core::domains::tasks::AddDepParams;
    use serde_json::json;

    use super::*;
    use crate::domain::Domain as _;
    use crate::domains::asks::Asks;
    use crate::domains::git::worktrees::tests::fx_with;
    use crate::testkit::{commit_file, create, set_intent};

    #[tokio::test]
    async fn those_that_wait_do_not_wait_for_the_check() {
        let f = fx_with(&[(BY_ITSELF, "1")]);
        let asks = Asks::new(Arc::clone(&f.rt), Arc::clone(&f.store));
        let integ = Integration::new(Arc::clone(&f.rt), Arc::clone(&f.store), &f.wt, asks);
        Arc::clone(&integ).start().await.unwrap();
        let root = create(&f.store, json!({"title": "site"})).id;
        let sub = |title: &str| create(&f.store, json!({"title": title, "parentId": root})).id;
        let (first, then) = (sub("first"), sub("then"));
        let dep = AddDepParams {
            blocker_id: first.clone(),
            blocked_id: then.clone(),
        };
        f.store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
        let at = f.wt.ensure(&first).await.unwrap().path;
        commit_file(Path::new(&at), "first.txt", "1");
        set_intent(&f.store, &first, TaskIntent::Verify);
        let ready = || f.store.query(|c| c.task_get(&then)).unwrap().task.ready;
        for _ in 0..500 {
            if ready() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(ready());
        let its = f.wt.ensure(&then).await.unwrap().path;
        assert!(Path::new(&its).join("first.txt").exists());
    }
}
