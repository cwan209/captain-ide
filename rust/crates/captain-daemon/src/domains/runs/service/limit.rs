//! The account's usage limit (exploratory D11, 12/22). Every agent ran into it for itself, each
//! with a card, again after every restart, and nothing went on once it was over.
//!
//! The adapter says that a turn ended at the limit (`ErrorKind::RateLimit`), and when it resets if
//! the agent knows. From then on there is one card and no new agent starts. At the reset, or after
//! growing pauses when it is not known, one of the agents that stopped is told to go on; when that
//! works, so are the others. Kept on disk: a daemon that starts meanwhile resumes the agents
//! without a word and waits on.

use captain_protocol::AskReason;
use std::path::PathBuf;
use std::time::Duration;

use captain_adapters::Origin;
use captain_core::domains::asks::DismissParams;
use captain_core::{
    Ask, AskKind, AskListParams, AskState, CreateAskParams, Run, RunRole, RunState,
};
use serde::{Deserialize, Serialize};

use super::{Runs, lock};
use crate::files::write_private_json;
use crate::run_control::StoppedBy;

/// How the card starts: how the daemon finds it again, and what the desktop app reads.
const LEAD: &str = "The usage limit is reached";
const GO_ON: &str = "Your last turn ended because the usage limit was reached. It is over now: continue with your task from where you stopped.";
const FIRST_MS: i64 = 5 * 60_000;
const LONGEST_MS: i64 = 60 * 60_000;
/// After the reset time: clocks differ.
const MARGIN_MS: i64 = 30_000;
const MAX_SAID: usize = 300;
const STARTING_POLL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limit {
    /// When to try next (ms).
    until: i64,
    /// Tries that ran into it, the first included.
    times: u32,
    /// Runs to tell to go on, the next one to try first.
    waiting: Vec<String>,
    /// The run being tried.
    #[serde(default)]
    tried: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct LimitState {
    limit: Option<Limit>,
    /// When the agent says that the limit it has used up resets (ms).
    resets_at: Option<i64>,
}

/// Whom to try now.
#[derive(Debug, PartialEq, Eq)]
enum Due {
    NotYet,
    Nobody,
    Try(String),
}

impl LimitState {
    fn next_try(&self, times: u32, first: i64, now: i64) -> i64 {
        let grown = first.saturating_mul(1_i64 << times.saturating_sub(1).min(10));
        self.resets_at
            .filter(|t| *t > now)
            .map_or(now + grown.min(LONGEST_MS), |t| t + MARGIN_MS)
    }

    /// A run ended its turn at the limit. True when that is news.
    fn hit(&mut self, run: Option<&str>, first: i64, now: i64) -> bool {
        let known = self.limit.is_some();
        let mut l = self.limit.take().unwrap_or_default();
        if !known || (run.is_some() && l.tried.as_deref() == run) {
            l.times += 1;
            l.tried = None;
            l.until = self.next_try(l.times, first, now);
        }
        if let Some(r) = run.filter(|r| !l.waiting.iter().any(|w| w == r)) {
            l.waiting.push(r.to_owned());
        }
        self.limit = Some(l);
        !known
    }

    /// The run to try now, if it is time; the others get their turn at the next try.
    fn due(&mut self, first: i64, now: i64) -> Due {
        let Some(times) = self
            .limit
            .as_ref()
            .filter(|l| l.until <= now)
            .map(|l| l.times)
        else {
            return Due::NotYet;
        };
        let until = self.next_try(times, first, now);
        let Some(l) = self.limit.as_mut().filter(|l| !l.waiting.is_empty()) else {
            return Due::Nobody;
        };
        l.waiting.rotate_left(1);
        l.tried = l.waiting.last().cloned();
        l.until = until;
        l.tried.clone().map_or(Due::Nobody, Due::Try)
    }
}

fn is_ours(a: &Ask) -> bool {
    a.is_card(AskReason::UsageLimit, LEAD)
}

impl Runs {
    /// Whether the limit is reached: no new agent starts.
    #[must_use]
    pub fn is_limited(&self) -> bool {
        lock(&self.limit).limit.is_some()
    }

    fn first_pause(&self) -> i64 {
        self.rt
            .config
            .test_ms("CAPTAIN_TEST_LIMIT_MS")
            .and_then(|ms| i64::try_from(ms).ok())
            .unwrap_or(FIRST_MS)
    }

    fn limit_file(&self) -> PathBuf {
        self.opts.home.join("usage-limit.json")
    }

    fn save_limit(&self) {
        let limit = lock(&self.limit).limit.clone();
        let path = self.limit_file();
        let done = match limit {
            Some(l) => write_private_json(&path, &l),
            None => std::fs::remove_file(&path),
        };
        if let Err(e) = done.or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        }) {
            tracing::warn!(error = %e, "could not save the usage limit");
        }
    }

    pub(super) fn on_limit(&self, run: &Run, said: &str) {
        let goes_on =
            run.role == RunRole::Captain || (run.task_id.is_some() && !self.is_follow_up(&run.id));
        let news = lock(&self.limit).hit(
            goes_on.then_some(run.id.as_str()),
            self.first_pause(),
            self.rt.clock.now_ms(),
        );
        self.save_limit();
        if news {
            tracing::warn!(
                run_id = run.id,
                said,
                "usage limit reached: no new agent starts"
            );
            self.wait_for_limit();
        }
        if self.limit_cards().is_empty() {
            let said: String = said.trim().chars().take(MAX_SAID).collect();
            let p = CreateAskParams {
                body: format!(
                    "{LEAD}. Captain starts no new agent. It tries again by itself, and once that works every agent goes on from where it stopped. Close this card to try right now.\nThe agent says: {said}"
                ),
                kind: Some(AskKind::Stuck),
                reason: Some(AskReason::UsageLimit),
                route_to: Some("user".into()),
                ..CreateAskParams::default()
            };
            if let Err(e) = self
                .store
                .command_as("system", |c, ctx| c.ask_create(ctx, &p))
            {
                tracing::error!(error = %e, "could not tell about the usage limit");
            }
        }
    }

    pub(super) fn on_limit_reset_known(&self, at: i64) {
        let mut st = lock(&self.limit);
        if st.resets_at == Some(at) {
            return;
        }
        st.resets_at = Some(at);
        let now = self.rt.clock.now_ms();
        if let Some(l) = st.limit.as_mut().filter(|l| l.tried.is_none() && at > now) {
            l.until = at + MARGIN_MS;
        }
        drop(st);
        self.save_limit();
    }

    /// A run got something done: over, if it was one the limit had stopped. Captain's own turn
    /// only says that it is worth a try now, unless it had stopped there itself: there are limits of
    /// a single model, and each word to a Captain on another one woke every agent into the same
    /// limit, with a new card (12/23).
    pub(super) fn limit_is_over_for(&self, run: &Run, turn_ended: bool) {
        let mut st = lock(&self.limit);
        let Some(l) = st.limit.as_mut() else { return };
        if l.waiting.contains(&run.id) {
            drop(st);
            self.lift_limit(Some(&run.id));
        } else if run.role == RunRole::Captain && turn_ended && l.tried.is_none() {
            l.until = 0;
        }
    }

    fn lift_limit(&self, went_on: Option<&str>) {
        let Some(l) = lock(&self.limit).limit.take() else {
            return;
        };
        self.save_limit();
        tracing::info!(waiting = l.waiting.len(), "the usage limit is over");
        for a in self.limit_cards() {
            let p = DismissParams {
                id: a.id.clone(),
                reason: Some("the limit is over".into()),
            };
            if let Err(e) = self
                .store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))
            {
                tracing::warn!(ask = a.id, error = %e, "could not close the usage limit's card");
            }
        }
        let Some(me) = self.me() else { return };
        let went_on = went_on.map(str::to_owned);
        tokio::spawn(async move {
            for id in l.waiting {
                if went_on.as_ref() != Some(&id) {
                    while me.is_starting(&id) && !me.rt.shutdown.is_cancelled() {
                        tokio::time::sleep(STARTING_POLL).await;
                    }
                    me.tell_to_go_on(&id, StoppedBy::Limit).await;
                }
            }
        });
    }

    /// Resumed after a restart, and its session is not up yet: it cannot be told anything.
    fn is_starting(&self, id: &str) -> bool {
        self.get(id)
            .is_ok_and(|r| matches!(r.state, RunState::Queued | RunState::Starting))
    }

    /// False when the run is over, or carried on already.
    pub(super) async fn tell_to_go_on(&self, id: &str, by: StoppedBy) -> bool {
        let Some(run) = self
            .get(id)
            .ok()
            .filter(|r| matches!(r.state, RunState::Errored | RunState::Idle))
        else {
            return false;
        };
        if run.role == RunRole::Captain {
            return match self.captain.get() {
                Some(c) => c.go_on(id, by).await,
                None => false,
            };
        }
        let text = match by {
            StoppedBy::Limit => GO_ON,
            StoppedBy::Outage => super::outage::GO_ON,
        };
        match self.send_to_run(id, text, Origin::System).await {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!(run_id = id, error = %e, "could not tell a run to go on");
                false
            }
        }
    }

    fn limit_cards(&self) -> Vec<Ask> {
        let open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        });
        let mut open = open.unwrap_or_default();
        open.retain(is_ours);
        open
    }

    pub(super) fn wait_for_limit(&self) {
        let Some(me) = self.me() else { return };
        // The clock, not one long sleep: that stands still while the computer sleeps.
        let every = Duration::from_millis(
            u64::try_from(self.first_pause() / 10)
                .unwrap_or(5000)
                .clamp(50, 5000),
        );
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                if me.rt.shutdown.is_cancelled() || !me.is_limited() {
                    return;
                }
                if me.limit_cards().is_empty()
                    && let Some(l) = lock(&me.limit).limit.as_mut().filter(|l| l.tried.is_none())
                {
                    l.until = 0;
                }
                me.try_next().await;
            }
        });
    }

    /// Has one of those who wait go on, if it is time. The next one at once where one is gone.
    async fn try_next(&self) {
        loop {
            let due = lock(&self.limit).due(self.first_pause(), self.rt.clock.now_ms());
            match due {
                Due::NotYet => return,
                // Nobody to try it with: the next agent that starts will tell.
                Due::Nobody => return self.lift_limit(None),
                // Forgotten, it sat at its prompt for good, without a card (exploratory I102, 12/24).
                Due::Try(id) if self.is_starting(&id) => return self.try_soon(),
                Due::Try(id) => {
                    self.save_limit();
                    if self.tell_to_go_on(&id, StoppedBy::Limit).await {
                        return;
                    }
                    self.forget_waiting(&id);
                }
            }
        }
    }

    pub fn waits_for_limit(&self, run_id: &str) -> bool {
        let st = lock(&self.limit);
        st.limit
            .as_ref()
            .is_some_and(|l| l.waiting.iter().any(|w| w == run_id))
    }

    /// At the next look, starting with the next of those who wait.
    fn try_soon(&self) {
        if let Some(l) = lock(&self.limit).limit.as_mut() {
            l.tried = None;
            l.until = 0;
        }
    }

    fn forget_waiting(&self, id: &str) {
        if let Some(l) = lock(&self.limit).limit.as_mut() {
            l.waiting.retain(|w| w != id);
            l.tried = None;
            l.until = 0;
        }
    }

    /// What the last daemon knew of it, if anything. Before its runs are resumed; after that,
    /// [`Runs::wait_for_limit`]: until then those who wait are the last daemon's runs, all over.
    pub(super) fn load_limit(&self) -> bool {
        let Some(l) = std::fs::read(self.limit_file())
            .ok()
            .and_then(|b| serde_json::from_slice::<Limit>(&b).ok())
        else {
            return false;
        };
        lock(&self.limit).limit = Some(Limit { tried: None, ..l });
        true
    }

    /// `next` carries on for `run`, which waits for the limit or, unless it was `idle`, would run
    /// into it now.
    pub(super) fn limit_resumed(&self, run: &str, next: &str, idle: bool) {
        if let Some(l) = lock(&self.limit).limit.as_mut() {
            // In its place: those the limit stopped are tried before those the restart cut off.
            if let Some(w) = l.waiting.iter_mut().find(|w| *w == run) {
                next.clone_into(w);
            } else if !idle {
                l.waiting.push(next.to_owned());
            }
        }
        self.save_limit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_is_tried_at_a_time_after_growing_pauses() {
        let mut s = LimitState::default();
        assert!(s.hit(Some("a"), 100, 1000));
        assert!(!s.hit(Some("b"), 100, 1010), "the same limit");
        assert_eq!(s.due(100, 1099), Due::NotYet);
        assert_eq!(s.due(100, 1100), Due::Try("a".into()));
        assert_eq!(s.due(100, 1101), Due::NotYet, "it is being tried");
        assert!(!s.hit(Some("a"), 100, 1110));
        assert_eq!(s.due(100, 1309), Due::NotYet);
        assert_eq!(s.due(100, 1310), Due::Try("b".into()));
    }

    #[test]
    fn the_reset_time_wins_when_it_is_known() {
        let mut s = LimitState {
            resets_at: Some(900_000),
            ..LimitState::default()
        };
        s.hit(Some("a"), 100, 1000);
        assert_eq!(s.due(100, 900_000), Due::NotYet);
        assert_eq!(s.due(100, 900_000 + MARGIN_MS), Due::Try("a".into()));
    }

    #[test]
    fn nobody_waits_nothing_to_try() {
        let mut s = LimitState::default();
        s.hit(None, 100, 0);
        assert_eq!(s.due(100, 100), Due::Nobody);
    }
}
