//! The daemon's door to captain-core (§4.3): one [`Core`] behind a lock. Commands publish the
//! events they committed on the bus, so subscribers and domains see them in commit order.
//!
//! The lock is held only for the core call itself (synchronous `SQLite`, no await inside), which
//! keeps commands serial as in the single-threaded TS daemon.
//!
//! Bus listeners for [`Committed`] run while the lock is held: a listener must never call back into
//! the store; it collects what it needs from the events and hands the work to a task.
//!
//! Listeners, and reads such as the watchdog's, take a domain's own lock while they hold this one.
//! So nobody may call the store while holding a domain's lock: the two then wait for each other, and
//! the daemon answers nothing until it is killed (`own_lock.rs`).

mod move_task;

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use captain_core::{BackupInfo, CommandOutput, Core, Ctx, Event, OpenOptions, ReadEventsParams};
use captain_protocol::{CaptainError, ErrorCode};

use crate::domain::Call;
use crate::events::{Committed, EventLog, PAGE, PublishedEvent};
use crate::own_lock;
use crate::permissions::{CAPTAIN, ScopeLookup, TaskRef};
use crate::run_control::stopping;
use crate::runtime::Runtime;

pub struct Store {
    /// `None` once closed.
    core: Mutex<Option<Core>>,
    rt: Arc<Runtime>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// Open (and migrate) the database at `path`; the backup taken before a migration, if any.
    pub fn open(
        rt: Arc<Runtime>,
        path: &Path,
        opts: &OpenOptions,
    ) -> Result<(Arc<Self>, Option<BackupInfo>), CaptainError> {
        let (core, backup) = Core::open(path, opts)?;
        Ok((Self::new(core, rt), backup))
    }

    #[must_use]
    pub fn new(core: Core, rt: Arc<Runtime>) -> Arc<Self> {
        Arc::new(Self {
            core: Mutex::new(Some(core)),
            rt,
        })
    }

    /// Write everything into the database file and close it: the daemon's last step. Calls from
    /// tasks that outlive the domains fail from here on instead of starting a new -wal.
    pub fn close(&self) -> Result<(), CaptainError> {
        let core = self.lock().take();
        core.map_or(Ok(()), Core::close)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Core>> {
        own_lock::check_not_held();
        // A panic inside a core call left no half-written transaction (SQLite rolled it back).
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A read.
    pub fn query<R>(
        &self,
        f: impl FnOnce(&Core) -> Result<R, CaptainError>,
    ) -> Result<R, CaptainError> {
        f(self.lock().as_ref().ok_or_else(stopping)?).inspect_err(|e| self.rt.disk.note_error(e))
    }

    /// A command on behalf of a caller: its actor, the request's dry run and idempotency key.
    pub fn command<R>(
        &self,
        call: &Call,
        f: impl FnOnce(&mut Core, &Ctx) -> Result<CommandOutput<R>, CaptainError>,
    ) -> Result<R, CaptainError> {
        let mut ctx = Ctx::new(call.caller.actor.clone(), self.rt.clock.now_iso());
        ctx.dry_run = call.opts.dry_run;
        ctx.idempotency_key.clone_from(&call.opts.idempotency_key);
        self.run(&ctx, f)
    }

    /// A command the daemon makes itself (`system`, `captain`, `run:<id>` …).
    pub fn command_as<R>(
        &self,
        actor: &str,
        f: impl FnOnce(&mut Core, &Ctx) -> Result<CommandOutput<R>, CaptainError>,
    ) -> Result<R, CaptainError> {
        self.run(&Ctx::new(actor, self.rt.clock.now_iso()), f)
    }

    fn run<R>(
        &self,
        ctx: &Ctx,
        f: impl FnOnce(&mut Core, &Ctx) -> Result<CommandOutput<R>, CaptainError>,
    ) -> Result<R, CaptainError> {
        let mut core = self.lock();
        let out = f(core.as_mut().ok_or_else(stopping)?, ctx)
            .inspect_err(|e| self.rt.disk.note_error(e))?;
        // Still under the lock: the bus then carries batches in seq order, which subscribers that
        // resume with sinceSeq rely on.
        if !ctx.dry_run {
            self.publish_locked(&out.events);
        }
        drop(core);
        Ok(out.result)
    }

    fn publish_locked(&self, events: &[Event]) {
        if events.is_empty() {
            return;
        }
        let batch: Vec<PublishedEvent> = events.iter().filter_map(published).collect();
        self.rt.bus.emit(&Committed(batch.into()));
    }
}

fn published(e: &Event) -> Option<PublishedEvent> {
    PublishedEvent::from_json(serde_json::to_value(e).ok()?)
}

impl EventLog for Store {
    fn read(&self, since: u64) -> Result<Vec<PublishedEvent>, CaptainError> {
        let since = i64::try_from(since)
            .map_err(|_| CaptainError::new(ErrorCode::Validation, "sinceSeq too large"))?;
        let events = self.query(|c| {
            c.read_events(&ReadEventsParams {
                since,
                limit: Some(i64::try_from(PAGE).unwrap_or(1000)),
                ..ReadEventsParams::default()
            })
        })?;
        Ok(events.iter().filter_map(published).collect())
    }
}

impl ScopeLookup for Store {
    fn task(&self, task_ref: &str) -> Result<TaskRef, CaptainError> {
        let t = self.query(|c| c.scope_task(task_ref))?;
        Ok(TaskRef {
            id: t.id,
            parent_id: t.parent_id,
        })
    }
    fn task_of_run(&self, run_ref: &str) -> Result<Option<String>, CaptainError> {
        self.query(|c| c.scope_task_of_run(run_ref))
    }
    fn route_of_ask(&self, ask_ref: &str) -> Result<String, CaptainError> {
        self.query(|c| c.scope_route_of_ask(ask_ref))
    }
    fn run_that_asked(&self, ask_ref: &str) -> Result<Option<String>, CaptainError> {
        let ask = self.query(|c| c.ask_get(ask_ref))?.ask;
        if ask.kind != captain_core::AskKind::Question {
            return Ok(None);
        }
        // Quoll asks under one name, whichever of its sessions it is.
        if ask.author == CAPTAIN {
            return Ok(Some(ask.author));
        }
        let Some(run) = ask.author.strip_prefix("run:") else {
            return Ok(None);
        };
        // Asked before a daemon restart, it belongs to the run that goes on for that one.
        let now = self.query(|c| c.run_carrying_on(run))?;
        Ok(Some(now.map_or_else(|| run.to_owned(), |r| r.id)))
    }
    fn task_of_watch(&self, watch_ref: &str) -> Result<Option<String>, CaptainError> {
        self.query(|c| c.scope_task_of_watch(watch_ref))
    }
    fn task_of_thread(&self, thread_ref: &str) -> Result<Option<String>, CaptainError> {
        self.query(|c| c.scope_task_of_thread(thread_ref))
    }
    fn task_of_trial(&self, trial_ref: &str) -> Result<String, CaptainError> {
        Ok(self.query(|c| c.trial_get(trial_ref))?.trial.task_id)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;

    use captain_core::TaskCreateParams;

    use super::*;
    use crate::caller::Caller;
    use crate::domain::CallOptions;

    #[test]
    fn a_closed_store_refuses_calls() {
        let store = Store::new(Core::open_in_memory().unwrap(), crate::testkit::runtime());
        store.close().unwrap();
        let e = store.query(Core::schema_version).unwrap_err();
        assert_eq!(e.code(), ErrorCode::DaemonUnavailable);
        // Closing twice is harmless.
        store.close().unwrap();
    }

    #[test]
    fn commands_publish_in_order_and_dry_runs_do_not() {
        let rt = crate::testkit::runtime();
        let store = Store::new(Core::open_in_memory().unwrap(), Arc::clone(&rt));
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let s2 = Arc::clone(&seen);
        let _sub = rt.bus.on(move |c: &Committed| {
            s2.lock().unwrap().extend(c.0.iter().map(|e| e.seq));
        });
        let mut call = Call {
            caller: Caller::user(),
            opts: CallOptions::default(),
            cancel: tokio_util::sync::CancellationToken::new(),
            rt: Arc::clone(&rt),
        };
        let p: TaskCreateParams =
            serde_json::from_value(serde_json::json!({"title": "a", "noRepo": true})).unwrap();
        store
            .command(&call, |c, ctx| c.task_create(ctx, &p))
            .unwrap();
        let n = seen.lock().unwrap().len();
        assert!(n > 0);
        call.opts.dry_run = true;
        store
            .command(&call, |c, ctx| c.task_create(ctx, &p))
            .unwrap();
        assert_eq!(seen.lock().unwrap().len(), n);
        let replay = store.read(0).unwrap();
        assert_eq!(replay.len(), n);
        let seqs = seen.lock().unwrap().clone();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    }
}
