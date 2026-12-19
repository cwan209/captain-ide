//! The daily DB backup (§5.7) and `db.backup` / `db.backups`, ported from TS
//! `packages/daemon/src/lifecycle/backup.ts` (#143). The schedule looks every hour (and when a test
//! moves the clock) whether the newest daily backup is older than the interval, rather than
//! sleeping a whole day: a timer that long drifts across a laptop's sleep, and a daemon restarted
//! daily would never reach it. The same hourly tick drops idempotency records past their 7 days
//! (§5.1), whether or not backups are on.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::{BackupInfo, BackupKind, list_backups};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use crate::clock::{iso_from_ms, ms_from_iso};
use crate::config::DaemonConfig;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::runtime::Runtime;
use crate::store::Store;

/// How often the schedule looks whether a backup is due.
const CHECK_EVERY: Duration = Duration::from_secs(3600);

/// How long a retried request still gets its first answer (§5.1).
const IDEMPOTENCY_KEEP_MS: i64 = 7 * 24 * 3600 * 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackupOptions {
    pub enabled: bool,
    pub keep: usize,
    pub interval_ms: i64,
    /// Out of the way of startup work (reconcile, resumes); tests want it at once.
    pub start_delay: Duration,
}

impl BackupOptions {
    /// `CAPTAIN_DB_BACKUP` (the usual flag), `CAPTAIN_DB_BACKUP_KEEP` (7),
    /// `CAPTAIN_DB_BACKUP_EVERY_MIN` (1440), as in TS.
    #[must_use]
    pub fn from_config(cfg: &DaemonConfig) -> Self {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let keep = cfg.seconds("CAPTAIN_DB_BACKUP_KEEP", 7.0).floor().max(1.0) as usize;
        #[allow(clippy::cast_possible_truncation)]
        let interval_ms = (cfg.seconds("CAPTAIN_DB_BACKUP_EVERY_MIN", 1440.0) * 60_000.0) as i64;
        Self {
            enabled: cfg.flag("CAPTAIN_DB_BACKUP"),
            keep,
            interval_ms,
            start_delay: if cfg.test {
                Duration::ZERO
            } else {
                Duration::from_secs(60)
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Taken {
    pub backup: BackupInfo,
    pub pruned: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Auto {
    enabled: bool,
    keep: usize,
    interval_minutes: f64,
}

#[derive(Debug, Serialize)]
struct Overview {
    dir: String,
    items: Vec<BackupInfo>,
    auto: Auto,
}

#[derive(Debug, Deserialize)]
struct Empty {}

pub struct Backups {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    dir: PathBuf,
    opts: BackupOptions,
    /// Held while a backup runs: one at a time, and stop waits for the one in flight.
    running: tokio::sync::Mutex<()>,
    /// Bumped by every finished backup, with its result: a request that waited for a running
    /// backup gets that one instead of taking a second copy in the same second.
    last: Mutex<(u64, Option<Taken>)>,
    timers: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for Backups {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backups")
            .field("dir", &self.dir)
            .field("opts", &self.opts)
            .finish_non_exhaustive()
    }
}

impl Backups {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, opts: BackupOptions) -> Arc<Self> {
        let dir = rt.config.backups_dir.clone();
        Arc::new(Self {
            rt,
            store,
            dir,
            opts,
            running: tokio::sync::Mutex::new(()),
            last: Mutex::new((0, None)),
            timers: Mutex::new(Vec::new()),
        })
    }

    fn overview(&self) -> Overview {
        #[allow(clippy::cast_precision_loss)]
        let interval_minutes = self.opts.interval_ms as f64 / 60_000.0;
        Overview {
            dir: self.dir.display().to_string(),
            items: list_backups(&self.dir),
            auto: Auto {
                enabled: self.opts.enabled,
                keep: self.opts.keep,
                interval_minutes,
            },
        }
    }

    fn due(&self) -> bool {
        let latest = list_backups(&self.dir)
            .into_iter()
            .find(|b| b.kind == BackupKind::Daily);
        latest
            .and_then(|b| ms_from_iso(&b.at))
            .is_none_or(|at| self.rt.clock.now_ms() - at >= self.opts.interval_ms)
    }

    /// Takes a backup, or answers with the one that finished while this call waited for it.
    pub async fn run(&self) -> Result<Taken, CaptainError> {
        let seen = self.last.lock().unwrap_or_else(PoisonError::into_inner).0;
        let _guard = self.running.lock().await;
        {
            let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            if last.0 != seen
                && let Some(t) = &last.1
            {
                return Ok(t.clone());
            }
        }
        let store = Arc::clone(&self.store);
        let dir = self.dir.clone();
        let now = self.rt.clock.now_iso();
        let keep = self.opts.keep;
        let (backup, pruned) =
            tokio::task::spawn_blocking(move || store.query(|c| c.backup(&dir, &now, Some(keep))))
                .await
                .map_err(|e| {
                    CaptainError::new(ErrorCode::Internal, format!("db backup task: {e}"))
                })??;
        let taken = Taken {
            backup,
            pruned: pruned.iter().map(|p| p.display().to_string()).collect(),
        };
        tracing::info!(
            path = %taken.backup.path.display(),
            bytes = taken.backup.bytes,
            pruned = taken.pruned.len(),
            "db backup written"
        );
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        *last = (last.0 + 1, Some(taken.clone()));
        Ok(taken)
    }

    /// Drops idempotency records older than 7 days; answers how many went.
    fn prune_idempotency(&self) -> Result<i64, CaptainError> {
        let cutoff = iso_from_ms(self.rt.clock.now_ms() - IDEMPOTENCY_KEEP_MS);
        let out = self
            .store
            .command_as("system", |c, ctx| c.prune_idempotency(ctx, &cutoff))?;
        Ok(out.removed)
    }

    async fn check(&self) {
        if let Err(e) = self.prune_idempotency() {
            tracing::error!(error = %e, "idempotency prune failed");
        }
        if !self.opts.enabled || self.running.try_lock().is_err() || !self.due() {
            return;
        }
        if let Err(e) = self.run().await {
            tracing::error!(error = %e, "db backup failed");
        }
    }

    fn start_schedule(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let shutdown = self.rt.shutdown.clone();
        let mut advanced = self.rt.clock.advanced();
        let delay = self.opts.start_delay;
        let every = if self.opts.enabled {
            CHECK_EVERY.min(Duration::from_millis(
                u64::try_from(self.opts.interval_ms.max(1)).unwrap_or(u64::MAX),
            ))
        } else {
            CHECK_EVERY
        };
        let h = tokio::spawn(async move {
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = tokio::time::sleep(delay) => {}
            }
            let mut t = tokio::time::interval(every);
            loop {
                let Some(b) = me.upgrade() else { break };
                b.check().await;
                drop(b);
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = t.tick() => {}
                    r = advanced.changed() => if r.is_err() { break },
                }
            }
        });
        self.timers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(h);
    }
}

impl Domain for Backups {
    fn name(&self) -> &'static str {
        "backup"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("db.backup", move |_: Empty, _: Call| {
            let me = Arc::clone(&me);
            async move { me.run().await }
        })?;
        reg.sync("db.backups", move |_: Empty, _: &Call| {
            Ok::<_, CaptainError>(self.overview())
        })
    }

    /// Never delays readiness: the first check waits for the start delay on its own task.
    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async move {
            self.start_schedule();
            Ok(())
        })
    }

    /// Stops the schedule and waits for a backup in flight, so the DB can close under it.
    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let timers =
                std::mem::take(&mut *self.timers.lock().unwrap_or_else(PoisonError::into_inner));
            for t in timers {
                t.abort();
            }
            let _ = self.running.lock().await;
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::testkit::{runtime_with, store};

    #[test]
    fn idempotency_records_are_kept_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime_with(dir.path(), &[]);
        let store = store(&rt);
        let p: captain_core::TaskCreateParams =
            serde_json::from_value(serde_json::json!({"title": "t", "noRepo": true})).unwrap();
        store
            .command_as("user", |c, ctx| {
                let mut keyed = ctx.clone();
                keyed.idempotency_key = Some("k1".into());
                c.task_create(&keyed, &p)
            })
            .unwrap();
        let b = Backups::new(
            Arc::clone(&rt),
            store,
            BackupOptions::from_config(&rt.config),
        );
        rt.clock.advance(IDEMPOTENCY_KEEP_MS - 60_000);
        assert_eq!(b.prune_idempotency().unwrap(), 0);
        rt.clock.advance(120_000);
        assert_eq!(b.prune_idempotency().unwrap(), 1);
    }
}
