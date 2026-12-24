//! A verifier that gets nowhere: it repeats commands that give the same answer, or does nothing at
//! all. It is stopped and the check starts once more; after that the person hears of it, like of
//! one that ended without a verdict. What it prints is no progress, and a command that runs is no
//! standstill: a suite may take as long as it needs.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use captain_adapters::ToolTalk;
use captain_core::RunState;
use captain_protocol::{CaptainError, ErrorCode};
use tokio::time::Instant;

use super::{Flight, Verify};
use crate::bus::Subscription;
use crate::domains::text::clip;
use crate::run_control::ToolHeard;

/// Without an answer it had not had before. Shorter than the reaper's silence (15 min), which
/// would raise a card first.
const NOTHING_NEW: Duration = Duration::from_secs(12 * 60);
/// One command. Claude ends one after 10 min, unless the person's settings allow more.
const ONE_COMMAND: Duration = Duration::from_secs(60 * 60);
const LOOK: Duration = Duration::from_secs(30);

/// What a verifier has done so far. Its times stand still while the computer sleeps.
#[derive(Debug)]
pub(super) struct Doing {
    began: Instant,
    /// When something last came back that had not come back before.
    news: Instant,
    seen: HashSet<u64>,
    open: HashMap<String, (String, Instant)>,
    last: Option<String>,
    /// Its process had ended when it was last looked at, and nobody had acted on that.
    gone: bool,
}

impl Doing {
    fn new(now: Instant) -> Self {
        Self {
            began: now,
            news: now,
            seen: HashSet::new(),
            open: HashMap::new(),
            last: None,
            gone: false,
        }
    }

    fn hear(&mut self, talk: &ToolTalk, now: Instant) {
        match talk {
            ToolTalk::Starts { id, what } => {
                self.last = Some(what.clone());
                self.open.insert(id.clone(), (what.clone(), now));
            }
            ToolTalk::Ends { id, result } => {
                let what = self.open.remove(id).map(|(what, _)| what);
                let mut h = DefaultHasher::new();
                (what, result).hash(&mut h);
                if self.seen.insert(h.finish()) {
                    self.news = now;
                }
            }
        }
    }

    fn stands_still(&self, now: Instant, nothing_new: Duration) -> bool {
        let longest = self.open.values().map(|(_, since)| *since).min();
        longest.map_or(now - self.news > nothing_new, |since| {
            now - since > ONE_COMMAND
        })
    }

    /// "12 min; `Bash: make test` for 3 min now".
    fn says(&self, now: Instant) -> String {
        let min = |since: Instant| (now - since).as_secs() / 60;
        let current = self.open.values().min_by_key(|(_, since)| *since);
        let what = current.map_or_else(String::new, |(what, since)| {
            format!("; `{}` for {} min now", clip(what, 200), min(*since))
        });
        format!("{} min{what}", min(self.began))
    }
}

impl Verify {
    pub(super) fn watch_progress(self: &Arc<Self>) -> Subscription {
        let me = Arc::clone(self);
        let test = self.rt.config.test_ms("CAPTAIN_TEST_VERIFY_STILL_MS");
        let limit = test.map_or(NOTHING_NEW, Duration::from_millis);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = tokio::time::sleep(LOOK.min(limit)) => me.stop_those_that_stand_still(limit),
                    () = me.rt.shutdown.cancelled() => return,
                }
            }
        });
        let me = Arc::clone(self);
        self.rt.bus.on(move |ToolHeard(run, talk): &ToolHeard| {
            let now = Instant::now();
            let mut st = me.lock();
            let doing = st.doing.entry(run.clone());
            doing.or_insert_with(|| Doing::new(now)).hear(talk, now);
        })
    }

    /// The answer to whoever asks for another check, with what the one under way does.
    pub(super) fn already_checking(&self, task_id: &str) -> CaptainError {
        let err = CaptainError::new(
            ErrorCode::Conflict,
            format!("task {task_id} is already being verified"),
        );
        let st = self.lock();
        let Some(Flight::Panel(p)) = st.in_flight.get(task_id) else {
            return err;
        };
        match p.runs.iter().find_map(|r| st.doing.get(r)) {
            Some(doing) => err.with_hint(format!("it has been for {}", doing.says(Instant::now()))),
            None => err,
        }
    }

    fn stop_those_that_stand_still(self: &Arc<Self>, limit: Duration) {
        let now = Instant::now();
        let waiting: Vec<(String, String)> = {
            let mut st = self.lock();
            let waiting: Vec<(String, String)> = st
                .in_flight
                .iter()
                .filter_map(|(task, f)| match f {
                    Flight::Panel(p) => Some((task, p)),
                    Flight::Commands(_) => None,
                })
                .flat_map(|(task, p)| {
                    let open = |r: &&String| !p.verdicts.contains_key(*r) && !p.silent.contains(*r);
                    p.runs
                        .iter()
                        .filter(open)
                        .map(|r| (task.clone(), r.clone()))
                })
                .collect();
            st.doing.retain(|r, _| waiting.iter().any(|(_, w)| w == r));
            waiting
        };
        // Read before the lock is taken again (`store.rs` says why).
        let waiting: Vec<_> = waiting
            .into_iter()
            .map(|(task, run)| {
                let (ended, works) = (self.has_ended(&run), self.works(&run));
                (task, run, ended, works)
            })
            .collect();
        let found = {
            let mut st = self.lock();
            let st = &mut *st;
            let mut found = Vec::new();
            for (task, run, ended, works) in waiting {
                // Its verdict came meanwhile.
                let open = matches!(st.in_flight.get(&task), Some(Flight::Panel(p))
                    if p.runs.contains(&run) && !p.verdicts.contains_key(&run));
                if !open {
                    continue;
                }
                let doing = st
                    .doing
                    .entry(run.clone())
                    .or_insert_with(|| Doing::new(now));
                // Queued, or held up by a usage limit or an outage: it starts to count afterwards.
                if ended && doing.gone {
                    found.push((task, run, None));
                    continue;
                }
                doing.gone = ended;
                if !works {
                    doing.news = now;
                    continue;
                }
                if doing.stands_still(now, limit) {
                    found.push((task, run, Some(doing.last.clone().unwrap_or_default())));
                }
            }
            let mut stopped = Vec::new();
            for (task, run, last) in found {
                if let Some(Flight::Panel(p)) = st.in_flight.get_mut(&task) {
                    p.silent.insert(run.clone());
                    if last.is_some() {
                        p.stood_still = last;
                    }
                    stopped.push((task, p.id, run));
                }
            }
            stopped
        };
        for (task, panel, run) in found {
            tracing::warn!(
                task,
                run,
                "a verifier gets nowhere or is gone; its check goes on without it"
            );
            self.settle(&task, panel, &run);
        }
    }

    /// Its end went unheard: the task would be "being checked" for good, by nobody.
    fn has_ended(&self, run: &str) -> bool {
        let read = self.store.query(|c| c.run_get(run));
        read.is_ok_and(|r| r.run.state.is_terminal())
    }

    /// A judging leader is not a verifier: it may have other things to do first.
    fn works(&self, run: &str) -> bool {
        self.store.query(|c| c.run_get(run)).is_ok_and(|r| {
            r.run.state == RunState::Working && r.run.role == captain_core::RunRole::Verifier
        })
    }
}

/// For the card, after "stopped without a verdict".
pub(super) fn why(last: &str) -> String {
    if last.is_empty() {
        return " It had done nothing for a long time.".to_owned();
    }
    let last = clip(last, 200);
    format!(" It had got nowhere for a long time; its last command was `{last}`.")
}

/// For the next verifier: the same way leads to the same place.
pub(super) fn told_next(brief: &str, last: &str) -> String {
    let last = if last.is_empty() {
        String::new()
    } else {
        format!(" Its last command was `{}`.", clip(last, 300))
    };
    format!(
        "{brief}\n\nAn earlier verifier got nowhere with this check and was stopped.{last} Do not go the same way: when a command does not give you what you need, judge from what you can read and record your verdict."
    )
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
