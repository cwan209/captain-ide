//! Writes down how many lines a worker changed, on its run, when it hands its task over: once the
//! work is merged, git no longer tells it from the work beside it.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use captain_core::domains::runs::{RunListParams, UpdateRunParams};
use captain_core::{Run, RunRole};
use captain_protocol::CaptainError;

use super::super::finished::moved_into;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::git::worktrees::Worktrees;
use crate::events::Committed;
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug)]
pub struct Measured {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    sub: Mutex<Option<Subscription>>,
}

impl Measured {
    #[must_use]
    pub fn new(rt: &Arc<Runtime>, store: &Arc<Store>, worktrees: &Arc<Worktrees>) -> Arc<Self> {
        Arc::new(Self {
            rt: Arc::clone(rt),
            store: Arc::clone(store),
            worktrees: Arc::clone(worktrees),
            sub: Mutex::new(None),
        })
    }

    fn last_worker(&self, task: &str) -> Result<Option<Run>, CaptainError> {
        let runs = self.store.query(|c| {
            c.run_list(&RunListParams {
                task_id: Some(task.to_owned()),
                limit: Some(50),
                ..RunListParams::default()
            })
        })?;
        Ok(runs
            .items
            .into_iter()
            .find(|r| r.role == RunRole::Worker && r.trial_id.is_none()))
    }

    pub(super) async fn measure(&self, task: &str) -> Result<(), CaptainError> {
        let Some(run) = self.last_worker(task)? else {
            return Ok(());
        };
        let Some(rec) = self.store.query(|c| c.worktree_for_task(task))? else {
            return Ok(());
        };
        let dir = Path::new(&rec.path);
        if rec.removed_at.is_some() || !dir.exists() {
            return Ok(());
        }
        // Handed on to others early, part of it is merged; with others' work in between, the rest
        // alone would read as a small task.
        let own = self.worktrees.own_work(&rec).await?;
        if !own.landed.is_empty() {
            return Ok(());
        }
        let base = own.base;
        let (files, ins, del) = self.worktrees.diff_size(dir, &base).await;
        // Merged meanwhile, or nothing changed: what was measured before stands.
        if files == 0 {
            return Ok(());
        }
        let noun = if files == 1 { "file" } else { "files" };
        let stat = format!("+{ins} −{del} lines in {files} {noun}");
        if run.diff_stat.as_ref() == Some(&stat) {
            return Ok(());
        }
        let p = UpdateRunParams {
            id: run.id,
            diff_stat: Some(Some(stat)),
            ..UpdateRunParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.run_update(ctx, &p))
            .map(drop)
    }
}

impl Domain for Measured {
    fn name(&self) -> &'static str {
        "measured"
    }

    fn register(self: Arc<Self>, _: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let sub = self.rt.bus.on(move |b: &Committed| {
            for id in moved_into(b, &["verify", "done"], false) {
                let me = Arc::clone(&me);
                tokio::spawn(async move {
                    if let Err(err) = me.measure(&id).await {
                        tracing::warn!(task = id, error = %err, "could not measure a worker's change");
                    }
                });
            }
        });
        *self.sub.lock().unwrap_or_else(PoisonError::into_inner) = Some(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.sub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Box::pin(async {})
    }
}
