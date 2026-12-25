//! The disk that holds Captain's data (exploratory D8, 12/22). It was full for seconds, and from
//! then on nothing moved: what the daemon could not record in that time (a run that ended, a task
//! handed over, a verdict) was lost to it, with no card.
//!
//! Almost full: one card, and no new agent starts until there is room. Ran full: once there is
//! room again the daemon restarts itself, since a restart is what looks at everything anew
//! (runs, checks, landing), and leaves one card that says so.
//!
//! Long before that, at a hundred times the space that counts as low, the build output of finished
//! tasks goes and their dependencies share their files (`git/worktrees/build_output.rs`). Those of a
//! merged subtask do so however much room there is, once it was left alone for half an hour.
//!
//! A disk that fails for a moment without being full (`SQLITE_IOERR`) loses the same things, so it
//! is handled the same way, only not more often than every ten minutes: such a disk may be dying.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, CreateAskParams, TaskIntent};
use captain_protocol::{AskReason, CaptainError, ErrorCode};

use crate::clock::iso_from_ms;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::git::{Tidy, Worktrees};
use crate::files::settle;
use crate::runtime::Runtime;
use crate::store::Store;

/// How the cards start: what the desktop app reads, and how a card from before 1.50.0 is known.
const LOW: &str = "The disk with Quoll's data is almost full ";
const WAS_FULL: &str = "The disk with Quoll's data ran full";

const FAILED: &str = "The disk with Quoll's data failed for a moment";
/// How the system and `SQLite` say that a disk is full or broken. Cards about a start or a check
/// that failed for it are out of date once the disk works again.
const TROUBLE: [&str; 4] = [
    "database or disk is full",
    "No space left on device",
    "disk I/O error",
    "Input/output error",
];

/// Why those cards close, which says that nobody answered them.
pub(crate) const WORKS_AGAIN: &str = "the disk works again";

const MB: u64 = 1024 * 1024;
/// Below this, git and the agents' own files are about to fail.
const LOW_MB: f64 = 500.0;
/// Below this some write failed already, whoever made it.
const FULL: u64 = 4 * MB;
const EVERY: Duration = Duration::from_secs(5);
/// Room has to last this many looks: whatever filled the disk may still be writing.
const LASTING: u32 = 2;
/// At most one restart in this time.
const MIN_UPTIME: Duration = Duration::from_secs(30);
/// The same for a disk that fails without being full.
const MIN_UPTIME_FAILED: Duration = Duration::from_secs(600);

/// Times the low mark, so about 50 GB: below it, build output of finished tasks is deleted. One
/// subtask of this repository builds 14 to 16 GB (12/25) and several build at once, so at 5 GB, as
/// it was, the disk was full before the next look.
const TIDY: u64 = 100;
/// Between two such rounds: each looks through every finished worktree.
const TIDY_AGAIN: Duration = Duration::from_secs(600);
/// A merged subtask keeps its build output this long: a correction mostly comes soon.
const MERGED_IDLE: Duration = Duration::from_secs(1800);

/// What the rest of the daemon needs to know about the disk.
#[derive(Debug, Default)]
pub struct DiskState {
    low: AtomicBool,
    /// Something could not be written: the daemon may have lost track.
    ran_full: AtomicBool,
    /// The same, but the disk is not full.
    failed: AtomicBool,
    restart: AtomicBool,
}

impl DiskState {
    #[must_use]
    pub fn is_low(&self) -> bool {
        self.low.load(Ordering::Relaxed)
    }

    /// Whether the daemon stops only to start again.
    #[must_use]
    pub fn restarts(&self) -> bool {
        self.restart.load(Ordering::Relaxed)
    }

    /// Takes note of `SQLite`'s own word for it (`SQLITE_FULL`, `SQLITE_IOERR`).
    pub fn note_error(&self, e: &CaptainError) {
        if e.body.code != ErrorCode::Internal {
            return;
        }
        let says = |w: &str| e.body.message.contains(w);
        if says("database or disk is full") {
            if !self.ran_full.swap(true, Ordering::Relaxed) {
                tracing::error!("the disk with Quoll's data is full");
            }
        } else if says("disk I/O error") && !self.failed.swap(true, Ordering::Relaxed) {
            tracing::error!("the disk with Quoll's data fails");
        }
    }
}

/// What a look at the disk calls for.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    Nothing,
    TellLow,
    /// Room again, and nothing was lost.
    Recovered,
    Restart,
}

#[derive(Debug, Default)]
struct Looks {
    roomy: u32,
}

impl Looks {
    fn look(&mut self, free: u64, low: u64, s: &DiskState, uptime: Duration) -> Next {
        if free < FULL {
            s.ran_full.store(true, Ordering::Relaxed);
        }
        if free < low {
            self.roomy = 0;
            s.low.store(true, Ordering::Relaxed);
            return Next::TellLow;
        }
        self.roomy = self.roomy.saturating_add(1);
        if self.roomy < LASTING {
            return Next::Nothing;
        }
        let wait = if s.ran_full.load(Ordering::Relaxed) {
            Some(MIN_UPTIME)
        } else {
            s.failed
                .load(Ordering::Relaxed)
                .then_some(MIN_UPTIME_FAILED)
        };
        if wait.is_some_and(|w| uptime >= w) {
            return Next::Restart;
        }
        if s.ran_full.load(Ordering::Relaxed) {
            return Next::Nothing;
        }
        if s.low.swap(false, Ordering::Relaxed) || self.roomy == LASTING {
            Next::Recovered
        } else {
            Next::Nothing
        }
    }
}

#[derive(Debug)]
pub struct Disk {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    timer: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

fn free_bytes(path: &Path) -> Option<u64> {
    let s = nix::sys::statvfs::statvfs(path)
        .inspect_err(|e| tracing::warn!(error = %e, "could not read the free disk space"))
        .ok()?;
    // Their widths differ between macOS and Linux.
    #[allow(clippy::useless_conversion)]
    let (blocks, size) = (
        u64::from(s.blocks_available()),
        u64::from(s.fragment_size()),
    );
    Some(blocks.saturating_mul(size))
}

fn is_low(a: &Ask) -> bool {
    a.is_card(AskReason::DiskLow, LOW)
}

fn is_ours(a: &Ask) -> bool {
    is_low(a) || a.is_card(AskReason::DiskWasFull, WAS_FULL)
}

/// A start or a check that failed only because of the disk. The next daemon tries it again, but
/// not while its card is open: that waits for the person.
fn is_owed_to_disk(a: &Ask) -> bool {
    (a.is_for(AskReason::StartFailed) || a.is_for(AskReason::NotChecked))
        && TROUBLE.iter().any(|w| a.body.contains(w))
}

impl Disk {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, worktrees: Arc<Worktrees>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            worktrees,
            timer: Mutex::new(None),
        })
    }

    fn free(&self) -> Option<u64> {
        let cfg = &self.rt.config;
        // Test mode: a file that says how many MB are free.
        if let Some(f) = cfg.var("CAPTAIN_TEST_DISK_FREE_FILE").filter(|_| cfg.test) {
            let mb: u64 = std::fs::read_to_string(f).ok()?.trim().parse().ok()?;
            return Some(mb * MB);
        }
        free_bytes(&cfg.home)
    }

    /// See `MIN_UPTIME`; tests do not wait for it.
    fn uptime(&self, started: Instant) -> Duration {
        if self.rt.config.test {
            Duration::MAX
        } else {
            started.elapsed()
        }
    }

    fn cards(&self, which: fn(&Ask) -> bool) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        })?;
        open.retain(which);
        Ok(open)
    }

    fn dismiss(&self, a: &Ask, why: &str) -> Result<(), CaptainError> {
        let p = DismissParams {
            id: a.id.clone(),
            reason: Some(why.to_owned()),
        };
        self.store
            .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        Ok(())
    }

    /// What they are about is tried again by a new daemon.
    pub(crate) fn close_owed_cards(&self) -> Result<(), CaptainError> {
        for a in self.cards(is_owed_to_disk)? {
            // A check is taken up again only for a task that waits for one.
            let waits = |t: &str| {
                let got = self.store.query(|c| c.task_get(t))?;
                Ok::<_, CaptainError>(got.task.task.intent == TaskIntent::Verify)
            };
            let again = a.is_for(AskReason::StartFailed)
                || a.task_id.as_deref().map_or(Ok(false), waits)?;
            if again {
                self.dismiss(&a, WORKS_AGAIN)?;
            }
        }
        Ok(())
    }

    fn file(&self, reason: AskReason, body: String) -> Result<(), CaptainError> {
        let p = CreateAskParams {
            body,
            kind: Some(AskKind::Stuck),
            reason: Some(reason),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }

    fn act(&self, next: &Next, free: u64, low: u64) -> Result<(), CaptainError> {
        let open = self.cards(is_ours)?;
        match next {
            Next::Nothing => {}
            Next::TellLow => {
                if open.is_empty() {
                    self.file(AskReason::DiskLow, format!(
                        "{LOW}({} MB free). Quoll starts no new agent until {} MB are free; then it goes on by itself.\nFree some space.",
                        free / MB,
                        low.div_ceil(MB)
                    ))?;
                }
            }
            Next::Recovered => {
                for a in open.iter().filter(|a| is_low(a)) {
                    self.dismiss(a, "there is room again")?;
                }
            }
            Next::Restart => {
                let body = if self.rt.disk.ran_full.load(Ordering::Relaxed) {
                    format!(
                        "{WAS_FULL}, and Quoll could not record what happened in that time. There is room again ({} MB free): Quoll restarted itself, looked at every task anew and goes on by itself.\nNothing to do now, but it happens again if the disk fills up. Close this card when you have read it.",
                        free / MB
                    )
                } else {
                    format!(
                        "{FAILED} (it is not full), and Quoll could not record what happened in that time. Quoll restarted itself, looked at every task anew and goes on by itself.\nNothing to do now. If this card comes again, check the disk. Close this card when you have read it."
                    )
                };
                self.file(AskReason::DiskWasFull, body)?;
                for a in &open {
                    self.dismiss(a, "there is room again")?;
                }
                tracing::warn!("the disk works again: restarting");
                self.rt.disk.restart.store(true, Ordering::Relaxed);
                self.rt.shutdown.cancel();
            }
        }
        Ok(())
    }
}

impl Domain for Disk {
    fn name(&self) -> &'static str {
        "disk"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let cfg = &self.rt.config;
        if cfg.flag("CAPTAIN_DISK_WATCH") {
            // Here, before scheduler and checks start, and not when the last daemon stopped: what it
            // was starting then may have filed one more.
            if let Err(e) = self.close_owed_cards() {
                tracing::warn!(error = %e, "could not close cards about the disk");
            }
            let mb = cfg.seconds("CAPTAIN_DISK_LOW_MB", LOW_MB);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let low = (mb as u64).saturating_mul(MB);
            let every = cfg
                .test_ms("CAPTAIN_TEST_DISK_EVERY_MS")
                .map_or(EVERY, Duration::from_millis);
            let test_idle = cfg.test_ms("CAPTAIN_TEST_MERGED_IDLE_MS");
            let idle = test_idle.map_or(MERGED_IDLE, Duration::from_millis);
            let me = Arc::clone(&self);
            let timer = tokio::spawn(async move {
                let (mut looks, started) = (Looks::default(), Instant::now());
                let mut tidied: Option<(Instant, bool, tokio::task::JoinHandle<()>)> = None;
                loop {
                    let tight = me.free().is_some_and(|f| f < low.saturating_mul(TIDY));
                    let due = tidied.as_ref().is_none_or(|(at, was_tight, work)| {
                        // Just full: not only ten minutes after a round for merged subtasks.
                        let soon = tight && !was_tight;
                        (soon || at.elapsed() >= idle.min(TIDY_AGAIN)) && work.is_finished()
                    });
                    if due {
                        let whose = if tight {
                            Tidy::Finished
                        } else {
                            let idle = i64::try_from(idle.as_millis()).unwrap_or(i64::MAX);
                            let then = me.rt.clock.now_ms().saturating_sub(idle);
                            Tidy::MergedBefore(iso_from_ms(then))
                        };
                        // On its own: it may take minutes, and the disk may run full meanwhile.
                        let worktrees = Arc::clone(&me.worktrees);
                        let work = tokio::spawn(async move {
                            if let Err(e) = worktrees.drop_build_output(&whose).await {
                                tracing::warn!(error = %e, "could not look for build output");
                            }
                        });
                        tidied = Some((Instant::now(), tight, work));
                    }
                    if let Some(free) = me.free() {
                        // Before a restart, which reads these files.
                        if free >= low {
                            settle(&me.rt.config.home);
                        }
                        let next = looks.look(free, low, &me.rt.disk, me.uptime(started));
                        if next != Next::Nothing
                            && let Err(e) = me.act(&next, free, low)
                        {
                            tracing::warn!(error = %e, "could not tell about the disk");
                        }
                    }
                    tokio::time::sleep(every).await;
                }
            });
            *self.timer.lock().unwrap_or_else(PoisonError::into_inner) = Some(timer);
        }
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        if let Some(t) = self
            .timer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            t.abort();
        }
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(600);

    #[test]
    fn low_and_back_is_no_restart() {
        let (mut l, s) = (Looks::default(), DiskState::default());
        assert_eq!(l.look(90 * MB, 100 * MB, &s, LONG), Next::TellLow);
        assert!(s.is_low());
        // Room for a moment does not count.
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Nothing);
        assert_eq!(l.look(90 * MB, 100 * MB, &s, LONG), Next::TellLow);
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Nothing);
        assert!(s.is_low());
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Recovered);
        assert!(!s.is_low());
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Nothing);
    }

    #[test]
    fn full_restarts_once_room_lasts() {
        let (mut l, s) = (Looks::default(), DiskState::default());
        assert_eq!(l.look(0, 100 * MB, &s, LONG), Next::TellLow);
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Nothing);
        assert_eq!(
            l.look(200 * MB, 100 * MB, &s, Duration::from_secs(5)),
            Next::Nothing
        );
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Restart);
    }

    #[test]
    fn a_failed_write_between_two_looks_counts() {
        let (mut l, s) = (Looks::default(), DiskState::default());
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Nothing);
        let e = |m: &str| CaptainError::new(ErrorCode::Internal, m);
        s.note_error(&e("no such table"));
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Recovered);
        s.note_error(&e("database or disk is full"));
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Restart);
    }

    #[test]
    fn a_disk_that_fails_restarts_seldom() {
        let (mut l, s) = (Looks::default(), DiskState::default());
        s.note_error(&CaptainError::new(ErrorCode::Internal, "disk I/O error"));
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Nothing);
        let soon = Duration::from_secs(60);
        assert_ne!(l.look(200 * MB, 100 * MB, &s, soon), Next::Restart);
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Restart);
    }

    #[test]
    fn words_of_a_person_are_no_disk_trouble() {
        let s = DiskState::default();
        s.note_error(&CaptainError::new(
            ErrorCode::Validation,
            "no task \"disk I/O error\"",
        ));
        assert!(!s.failed.load(Ordering::Relaxed));
    }

    #[test]
    fn free_space_is_read() {
        assert!(free_bytes(Path::new("/")).is_some());
    }
}
