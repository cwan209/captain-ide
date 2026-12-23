//! The disk that holds Captain's data (exploratory D8, 12/22). It was full for seconds, and from
//! then on nothing moved: what the daemon could not record in that time (a run that ended, a task
//! handed over, a verdict) was lost to it, with no card.
//!
//! Almost full: one card, and no new agent starts until there is room. Ran full: once there is
//! room again the daemon restarts itself, since a restart is what looks at everything anew
//! (runs, checks, landing), and leaves one card that says so.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, CreateAskParams};
use captain_protocol::{AskReason, CaptainError};

use crate::domain::{BoxFuture, Domain, Registry};
use crate::runtime::Runtime;
use crate::store::Store;

/// How the cards start: what the desktop app reads, and how a card from before 1.50.0 is known.
const LOW: &str = "The disk with Captain's data is almost full ";
const WAS_FULL: &str = "The disk with Captain's data ran full";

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

/// What the rest of the daemon needs to know about the disk.
#[derive(Debug, Default)]
pub struct DiskState {
    low: AtomicBool,
    /// Something could not be written: the daemon may have lost track.
    ran_full: AtomicBool,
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

    /// Takes note of `SQLite`'s own word for it (`SQLITE_FULL`).
    pub fn note_error(&self, e: &CaptainError) {
        if e.body.message.contains("database or disk is full")
            && !self.ran_full.swap(true, Ordering::Relaxed)
        {
            tracing::error!("the disk with Captain's data is full");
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
        if s.ran_full.load(Ordering::Relaxed) {
            return if uptime < MIN_UPTIME {
                Next::Nothing
            } else {
                Next::Restart
            };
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

impl Disk {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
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

    /// See `MIN_UPTIME`.
    fn uptime(&self, started: Instant) -> Duration {
        if self.rt.config.test {
            MIN_UPTIME
        } else {
            started.elapsed()
        }
    }

    fn cards(&self) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self
            .store
            .query(|c| {
                c.ask_list(&AskListParams {
                    state: Some(AskState::Open),
                    route_to: Some("user".into()),
                    limit: Some(1000),
                    ..AskListParams::default()
                })
            })?
            .items;
        open.retain(is_ours);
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
        let open = self.cards()?;
        match next {
            Next::Nothing => {}
            Next::TellLow => {
                if open.is_empty() {
                    self.file(AskReason::DiskLow, format!(
                        "{LOW}({} MB free). Captain starts no new agent until {} MB are free; then it goes on by itself.\nFree some space.",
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
                self.file(AskReason::DiskWasFull, format!(
                    "{WAS_FULL}, and Captain could not record what happened in that time. There is room again ({} MB free): Captain restarted itself, looked at every task anew and goes on by itself.\nNothing to do now, but it happens again if the disk fills up. Close this card when you have read it.",
                    free / MB
                ))?;
                for a in &open {
                    self.dismiss(a, "there is room again")?;
                }
                tracing::warn!("the disk ran full and has room again: restarting");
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
            let mb = cfg.seconds("CAPTAIN_DISK_LOW_MB", LOW_MB);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let low = (mb as u64).saturating_mul(MB);
            let every = cfg
                .test_ms("CAPTAIN_TEST_DISK_EVERY_MS")
                .map_or(EVERY, Duration::from_millis);
            let me = Arc::clone(&self);
            let timer = tokio::spawn(async move {
                let (mut looks, started) = (Looks::default(), Instant::now());
                loop {
                    if let Some(free) = me.free() {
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
        let e = |m: &str| CaptainError::new(captain_protocol::ErrorCode::Internal, m);
        s.note_error(&e("no such table"));
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Recovered);
        s.note_error(&e("database or disk is full"));
        assert_eq!(l.look(200 * MB, 100 * MB, &s, LONG), Next::Restart);
    }

    #[test]
    fn free_space_is_read() {
        assert!(free_bytes(Path::new("/")).is_some());
    }
}
