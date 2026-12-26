//! Polls each enabled source every interval ±10 % (§14.3), backs off exponentially on failure, and
//! skips sources nobody subscribes to. Sooner while something waits for a PR (`pace.rs`). Timers are re-planned whenever sources or subscriptions
//! change.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captain_core::{Core, Source, SourceKindName, SourceState};
use captain_protocol::CaptainError;
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinHandle};

use super::broken::Failures;
use super::pace::{PrMoved, QUICK_MS, is_awaited};
use super::service::{Sources, waits_for_a_look};
use crate::bus::Subscription;
use crate::events::Committed;
use crate::own_lock::{self, OwnGuard};

const MAX_BACKOFF_MS: f64 = 60.0 * 60_000.0;

/// Called once when a source goes into `error`, so the person hears about it once.
pub type OnBroken = Box<dyn Fn(&Source, &str) + Send + Sync>;
pub type Random = Box<dyn Fn() -> f64 + Send + Sync>;

pub struct SourceScheduler {
    service: Arc<Sources>,
    on_broken: OnBroken,
    random: Random,
    st: Mutex<State>,
}

#[derive(Default)]
struct State {
    stopped: bool,
    /// Source id → its pending timer, with a generation so a fired timer only clears its own entry.
    timers: HashMap<String, (u64, AbortHandle)>,
    generation: u64,
    failures: HashMap<String, Failures>,
    subs: Vec<Subscription>,
    worker: Option<JoinHandle<()>>,
}

/// Why the worker looks at its timers.
enum Poke {
    Replan,
    /// A task got a PR: its page should not wait a whole interval to say how the PR stands.
    NewPr,
    /// See [`PrMoved`].
    Moved,
}

impl std::fmt::Debug for SourceScheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceScheduler").finish_non_exhaustive()
    }
}

fn replans(e: &crate::events::PublishedEvent) -> bool {
    matches!(
        e.json.get("type").and_then(serde_json::Value::as_str),
        Some(
            "source.added"
                | "source.updated"
                | "source.removed"
                | "subscription.added"
                | "subscription.removed"
        )
    )
}

fn names_a_pr(e: &crate::events::PublishedEvent) -> bool {
    e.json.get("type").and_then(serde_json::Value::as_str) == Some("artifact.added")
}

/// Gives a poll that is running time to end: a second one meanwhile would only share its answer.
const LOOK_AFTER_MS: u64 = 1000;

impl SourceScheduler {
    #[must_use]
    pub fn new(service: Arc<Sources>, on_broken: OnBroken, random: Random) -> Arc<Self> {
        Arc::new(Self {
            service,
            on_broken,
            random,
            st: Mutex::new(State {
                stopped: true,
                ..State::default()
            }),
        })
    }

    fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.st)
    }

    /// Needs a tokio runtime: timers are tasks.
    pub fn start(self: &Arc<Self>, bus: &crate::bus::Bus) {
        // The listener runs under the store lock: it only pokes a worker that re-reads later.
        let (tx, mut rx) = mpsc::unbounded_channel::<Poke>();
        let moved = tx.clone();
        let subs = vec![
            bus.on(move |b: &Committed| {
                if b.0.iter().any(names_a_pr) {
                    let _ = tx.send(Poke::NewPr);
                } else if b.0.iter().any(replans) {
                    let _ = tx.send(Poke::Replan);
                }
            }),
            bus.on(move |_: &PrMoved| {
                let _ = moved.send(Poke::Moved);
            }),
        ];
        let me = Arc::clone(self);
        let worker = tokio::spawn(async move {
            while let Some(poke) = rx.recv().await {
                match poke {
                    Poke::Replan => me.replan(),
                    Poke::NewPr => {
                        me.replan();
                        me.look_soon(waits_for_a_look);
                    }
                    // Not at one that cannot be read: a refusal asks for longer pauses.
                    Poke::Moved => {
                        // Never both locks at once.
                        let failing: HashSet<String> = me.lock().failures.keys().cloned().collect();
                        me.look_soon(|_, s| {
                            Ok(!failing.contains(&s.id) && s.kind == SourceKindName::GithubPr)
                        });
                    }
                }
            }
        });
        let mut st = self.lock();
        st.stopped = false;
        st.subs = subs;
        st.worker = Some(worker);
        drop(st);
        self.replan();
    }

    pub fn stop(&self) {
        let mut st = self.lock();
        st.stopped = true;
        st.subs.clear();
        if let Some(w) = st.worker.take() {
            w.abort();
        }
        for (_, (_, t)) in st.timers.drain() {
            t.abort();
        }
    }

    /// Sources somebody listens to: a subscription names them, or listens to any source.
    fn used(&self) -> Result<HashSet<String>, CaptainError> {
        self.service.store().query(|c| {
            let subs: Vec<_> = c
                .watch_list(None)?
                .into_iter()
                .filter(|s| !s.paused)
                .collect();
            let all = subs.iter().any(|s| s.source_id.is_none());
            Ok(c.source_list()?
                .into_iter()
                .filter(|src| {
                    all || subs
                        .iter()
                        .any(|s| s.source_id.as_deref() == Some(src.id.as_str()))
                })
                .map(|s| s.id)
                .collect())
        })
    }

    fn replan(self: &Arc<Self>) {
        if self.lock().stopped {
            return;
        }
        let (used, sources) = match self.used().and_then(|u| Ok((u, self.service.list()?))) {
            Ok(x) => x,
            Err(err) => {
                tracing::warn!(error = %err, "source scheduler could not read sources");
                return;
            }
        };
        let wanted: HashMap<String, Source> = sources
            .into_iter()
            .filter(|s| s.enabled && used.contains(&s.id))
            .map(|s| (s.id.clone(), s))
            .collect();
        let mut st = self.lock();
        st.timers.retain(|id, (_, t)| {
            let keep = wanted.contains_key(id);
            if !keep {
                t.abort();
            }
            keep
        });
        let fresh: Vec<Source> = wanted
            .into_values()
            .filter(|s| !st.timers.contains_key(&s.id))
            .collect();
        drop(st);
        for s in fresh {
            let ms = if s.last_polled_at.is_none() {
                0
            } else {
                self.delay(&s)
            };
            self.plan(&s.id, ms);
        }
    }

    /// Brings the next poll forward for every used source that is `due`. One that is polling right
    /// now has no timer and gets one: that poll did not ask for the news yet.
    fn look_soon(self: &Arc<Self>, is_due: impl Fn(&Core, &Source) -> Result<bool, CaptainError>) {
        let due = self.used().and_then(|used| {
            self.service.store().query(|c| {
                let mut due = Vec::new();
                for s in c.source_list()? {
                    if s.enabled && used.contains(&s.id) && is_due(c, &s)? {
                        due.push(s.id);
                    }
                }
                Ok(due)
            })
        });
        match due {
            Ok(due) => {
                for id in due {
                    if let Some((_, t)) = self.lock().timers.remove(&id) {
                        t.abort();
                    }
                    self.plan(&id, LOOK_AFTER_MS);
                }
            }
            Err(err) => tracing::warn!(error = %err, "could not look for news of PRs"),
        }
    }

    fn is_awaited(&self, s: &Source) -> bool {
        let now = self.service.now_ms();
        let home = self.service.home();
        let awaited = (self.service.store()).query(|c| is_awaited(c, s, home, now));
        awaited.unwrap_or_else(|err| {
            tracing::warn!(source = s.name, error = %err, "could not tell whether a PR is awaited");
            false
        })
    }

    fn delay(&self, s: &Source) -> u64 {
        #[allow(clippy::cast_precision_loss)]
        let mut base = s.interval_sec as f64 * 1000.0;
        let failures = self.lock().failures.get(&s.id).copied();
        let fails = failures.map_or(0, |f| f.slower);
        // Not while it cannot be read: a refusal asks for longer pauses, and the tries without
        // network are counted before the person hears of it.
        if failures.is_none() && base > QUICK_MS && self.is_awaited(s) {
            base = QUICK_MS;
        }
        let backoff = if fails == 0 {
            base
        } else {
            MAX_BACKOFF_MS.min(base * 2f64.powi(i32::try_from(fails).unwrap_or(i32::MAX)))
        };
        let jitter = (self.random)() * 0.2 - 0.1;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let ms = (backoff * (1.0 + jitter)).round().max(1000.0) as u64;
        ms
    }

    fn plan(self: &Arc<Self>, id: &str, ms: u64) {
        let mut st = self.lock();
        if st.stopped {
            return;
        }
        st.generation += 1;
        let generation = st.generation;
        let me = Arc::clone(self);
        let owned = id.to_owned();
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            {
                let mut st = me.lock();
                if st.timers.get(&owned).is_some_and(|(g, _)| *g == generation) {
                    st.timers.remove(&owned);
                }
            }
            me.tick(&owned).await;
        });
        st.timers
            .insert(id.to_owned(), (generation, task.abort_handle()));
    }

    async fn tick(self: &Arc<Self>, id: &str) {
        if self.lock().stopped {
            return;
        }
        let Ok(source) = self.service.store().query(|c| c.source_get(id)) else {
            return; // removed meanwhile
        };
        if !source.enabled {
            return;
        }
        match self.service.poll(&source.id, false).await {
            Ok(_) => {
                self.lock().failures.remove(&source.id);
            }
            Err(err) => {
                let state = {
                    let mut st = self.lock();
                    let f = st.failures.entry(source.id.clone()).or_default();
                    f.count(&err.body.message);
                    // Broken until it answers, also after a restart: else there is a second card.
                    if source.state == SourceState::Error {
                        SourceState::Error
                    } else {
                        f.state()
                    }
                };
                let broken = state == SourceState::Error;
                match self.service.failed(&source.id, &err.body.message, state) {
                    Ok(after) if broken && source.state != SourceState::Error => {
                        let why = after
                            .last_error
                            .clone()
                            .unwrap_or_else(|| "unknown error".into());
                        (self.on_broken)(&after, &why);
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "could not record a failed poll"),
                }
            }
        }
        {
            let st = self.lock();
            if st.stopped || st.timers.contains_key(id) {
                return;
            }
        }
        let Ok(now) = self.service.store().query(|c| c.source_get(id)) else {
            return;
        };
        if now.enabled && self.used().is_ok_and(|u| u.contains(id)) {
            let ms = self.delay(&now);
            self.plan(id, ms);
        }
    }
}
