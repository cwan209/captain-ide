//! The daily DB backup (§5.7) and `db.backup` / `db.backups` (#143). The schedule looks every hour (and when a test
//! moves the clock) whether the newest daily backup is older than the interval, rather than
//! sleeping a whole day: a timer that long drifts across a laptop's sleep, and a daemon restarted
//! daily would never reach it. The same hourly tick drops idempotency records past their 7 days
//! (§5.1), whether or not backups are on.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::domains::asks::DismissParams;
use captain_core::{
    Ask, AskKind, AskListParams, AskState, BackupInfo, BackupKind, CreateAskParams, list_backups,
    restore_newest,
};
use captain_protocol::{AskReason, CaptainError, ErrorCode};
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

/// How often it looks whether the database file is still there.
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// How the card about a lost file starts; the desktop app reads it.
const FILE_GONE: &str = "Captain's database file was moved or deleted while Captain runs: ";

/// How the card starts; the desktop app reads it.
const NO_BACKUP: &str = "Captain can no longer back up its database: ";
/// In the error of a copy that `SQLite` finds faults in.
const FAILED_CHECK: &str = "integrity_check";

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
    told: AtomicBool,
    /// The database file the daemon opened: device and inode.
    opened: Option<(u64, u64)>,
    /// That file is gone from its place, and the person was told.
    gone: AtomicBool,
}

fn identity(path: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path).map(|m| (m.dev(), m.ino()))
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
        let opened = identity(&rt.config.db_path).ok();
        Arc::new(Self {
            rt,
            store,
            dir,
            opts,
            running: tokio::sync::Mutex::new(()),
            last: Mutex::new((0, None)),
            timers: Mutex::new(Vec::new()),
            told: AtomicBool::new(false),
            opened,
            gone: AtomicBool::new(false),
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

    /// A backup dated in the future was made while the clock was wrong: counting it would stop the
    /// daily ones until that day.
    fn due(&self) -> bool {
        let now = self.rt.clock.now_ms();
        let latest = list_backups(&self.dir)
            .into_iter()
            .filter(|b| b.kind == BackupKind::Daily)
            .filter_map(|b| ms_from_iso(&b.at))
            .find(|at| *at <= now);
        latest.is_none_or(|at| now - at >= self.opts.interval_ms)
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
        let told = match self.run().await {
            Ok(_) => self.close_cards(),
            Err(e) => {
                tracing::error!(error = %e, "db backup failed");
                self.tell(&e)
            }
        };
        if let Err(e) = told {
            tracing::error!(error = %e, "the card about the database backup failed");
        }
    }

    fn cards(&self) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        })?;
        open.retain(|a| a.is_card(AskReason::BackupFailed, NO_BACKUP));
        Ok(open)
    }

    fn close_cards(&self) -> Result<(), CaptainError> {
        for a in self.cards()? {
            let p = DismissParams {
                id: a.id,
                reason: Some("the database is backed up again".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }

    /// One card a daemon's life: a database damaged in part still opens, and then no backup is made
    /// any more. That stood only in the log (exploratory I66, 12/23). Another failure, a full disk
    /// say, may be over by the next try, so it is told once a backup is a day late.
    fn tell(&self, e: &CaptainError) -> Result<(), CaptainError> {
        let newest = list_backups(&self.dir).into_iter().next();
        let damaged = e.body.message.contains(FAILED_CHECK);
        let late = newest
            .as_ref()
            .and_then(|b| ms_from_iso(&b.at))
            .is_some_and(|at| self.rt.clock.now_ms() - at >= 2 * self.opts.interval_ms);
        if !(damaged || late) || self.told.load(Ordering::Relaxed) || !self.cards()?.is_empty() {
            return Ok(());
        }
        let why = if damaged {
            "the database is damaged"
        } else {
            e.body.message.lines().next().unwrap_or_default()
        };
        let then = match &newest {
            None => "There is no backup.".to_owned(),
            Some(b) if damaged => format!(
                "The newest good backup is from {}. To {}",
                b.at,
                restore_newest(&self.rt.config.db_path, b)
            ),
            Some(b) => format!("The newest good backup is from {}.", b.at),
        };
        let p = CreateAskParams {
            reason: Some(AskReason::BackupFailed),
            body: format!("{NO_BACKUP}{why}. {then}"),
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        self.told.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Whether the daemon writes to a file that no longer has a name: it works on as if nothing
    /// was wrong, and all of it is lost when the daemon stops.
    fn file_gone(&self) -> bool {
        let Some(opened) = self.opened else {
            return false;
        };
        match identity(&self.rt.config.db_path) {
            Ok(now) => now != opened,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
    }

    /// Everything is still in the open file, so a backup saves it. The next start names it: it
    /// refuses to run on a missing database beside backups of one.
    async fn look(&self) {
        if !self.opts.enabled || self.gone.load(Ordering::Relaxed) || !self.file_gone() {
            return;
        }
        let db = self.rt.config.db_path.display();
        tracing::error!(%db, "the database file was moved or deleted while the daemon runs");
        let saved = match self.run().await {
            Ok(t) => format!(
                "everything so far is saved in \"{}\"",
                t.backup.path.display()
            ),
            Err(e) => format!("saving a copy failed ({})", e.body.message),
        };
        let p = CreateAskParams {
            body: format!(
                "{FILE_GONE}{saved}, and Captain saves once more when it stops. Stop it and start it again soon: if \"{db}\" is still missing then, it says how to put the newest copy back. A crash before that loses what came after this copy."
            ),
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        match self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        {
            Ok(_) => self.gone.store(true, Ordering::Relaxed),
            Err(e) => tracing::error!(error = %e, "the card about the database file failed"),
        }
    }

    fn start_looking(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let h = tokio::spawn(async move {
            let mut t = tokio::time::interval(LOOK_EVERY);
            loop {
                t.tick().await;
                let Some(b) = me.upgrade() else { break };
                b.look().await;
            }
        });
        self.timers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(h);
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
            self.start_looking();
            Ok(())
        })
    }

    /// Stops the schedule and waits for a backup in flight, so the DB can close under it. With the
    /// file gone, what is not in a backup now is lost.
    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let timers =
                std::mem::take(&mut *self.timers.lock().unwrap_or_else(PoisonError::into_inner));
            for t in timers {
                t.abort();
            }
            drop(self.running.lock().await);
            if self.opts.enabled
                && self.file_gone()
                && let Err(e) = self.run().await
            {
                tracing::error!(error = %e, "the last backup of a deleted database failed");
            }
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

    #[tokio::test]
    async fn a_backup_dated_in_the_future_does_not_stop_the_daily_ones() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime_with(dir.path(), &[]);
        let store = store(&rt);
        let opts = BackupOptions::from_config(&rt.config);
        let b = Backups::new(Arc::clone(&rt), Arc::clone(&store), opts);
        let ahead = iso_from_ms(rt.clock.now_ms() + 30 * opts.interval_ms);
        store.query(|c| c.backup(&b.dir, &ahead, None)).unwrap();
        assert!(b.due());
        b.run().await.unwrap();
        assert!(!b.due(), "once a day, not every hour");
        rt.clock.advance(opts.interval_ms + 60_000);
        assert!(b.due());
    }

    #[tokio::test]
    async fn a_backup_that_fails_is_told_once_and_closed_when_it_works_again() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime_with(dir.path(), &[("CAPTAIN_DB_BACKUP", "1")]);
        let store = store(&rt);
        let opts = BackupOptions::from_config(&rt.config);
        let b = Backups::new(Arc::clone(&rt), store, opts);
        b.check().await;
        assert_eq!(list_backups(&b.dir).len(), 1);
        let damage = CaptainError::new(ErrorCode::Internal, "backup failed integrity_check: x");
        let busy = CaptainError::new(ErrorCode::Internal, "disk full");

        b.tell(&busy).unwrap();
        assert!(b.cards().unwrap().is_empty());
        b.tell(&damage).unwrap();
        b.tell(&damage).unwrap();
        let cards = b.cards().unwrap();
        assert_eq!(cards.len(), 1);
        for said in [
            "the database is damaged. The newest good",
            "To restore",
            "captain.db-wal",
        ] {
            assert!(cards[0].body.contains(said), "{}", cards[0].body);
            assert!(cards[0].is_for(AskReason::BackupFailed));
        }

        rt.clock.advance(opts.interval_ms + 60_000);
        b.check().await;
        assert_eq!(list_backups(&b.dir).len(), 2);
        assert!(b.cards().unwrap().is_empty());
    }
    #[tokio::test]
    async fn a_deleted_database_file_is_told_and_saved_when_the_daemon_stops() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime_with(dir.path(), &[("CAPTAIN_DB_BACKUP", "1")]);
        let (store, _) = Store::open(
            Arc::clone(&rt),
            &rt.config.db_path,
            &captain_core::OpenOptions::default(),
        )
        .unwrap();
        let opts = BackupOptions::from_config(&rt.config);
        let b = Backups::new(Arc::clone(&rt), Arc::clone(&store), opts);
        let cards = || {
            let all = store.query(|c| c.ask_all(&AskListParams::default()));
            all.unwrap()
        };
        b.look().await;
        assert!(cards().is_empty());

        std::fs::remove_file(&rt.config.db_path).unwrap();
        b.look().await;
        b.look().await;
        let told = cards();
        assert_eq!(told.len(), 1);
        assert!(told[0].body.starts_with(FILE_GONE), "{}", told[0].body);
        assert_eq!(list_backups(&b.dir).len(), 1);

        // Made after the first copy: only the one at the stop has it.
        let p: captain_core::TaskCreateParams =
            serde_json::from_value(serde_json::json!({"title": "late", "noRepo": true})).unwrap();
        store
            .command_as("user", |c, ctx| c.task_create(ctx, &p))
            .unwrap();
        rt.clock.advance(5_000);
        let dir = b.dir.clone();
        Domain::stop(b).await;
        let newest = list_backups(&dir).remove(0);
        let text = std::fs::read(&newest.path).unwrap();
        assert!(text.windows(4).any(|w| w == b"late"));
    }
}
