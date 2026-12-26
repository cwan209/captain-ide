//! Raises a card for a task that stands still with nothing shown (stalled.rs has the rule). It only
//! tells: whoever is responsible for the task's next step has the bug, and starting the task from
//! here as well would hide it and could do the work twice. A lost check is the exception: it is
//! started once more, with a line in the log, because the person would only do the same.
//!
//! A false alarm costs the person's attention, so a task must stand still through several passes in
//! a row without anything happening to it, a tree has one such card at a time, and one the person
//! dismissed does not come back until something in it moves. One the person answered comes back when
//! that moved nothing, after as many passes as the first took: Captain, or an agent that starts
//! again, needs a while to act on it. Passes are counted, not hours: a laptop that slept has not
//! been watching.
//!
//! On unless `CAPTAIN_STALL_WATCH=0`; off in test mode unless `=1`. Off without the scheduler: in
//! manual mode every start is the person's.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captain_core::domains::asks::{DismissParams, RouteParams};
use captain_core::{Ask, AskKind, AskListParams, AskState, Core, CreateAskParams, TaskIntent};
use captain_protocol::{AskReason, CaptainError};

use super::Scheduler;
use super::go_on::{self, GO_ON};
use super::handover_told::open_questions;
use super::next_step::Outside;
use super::stalled::{Still, Why, still};
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::text::clip;
use crate::domains::verify::{Verify, has_no_verdict};
use crate::events::Committed;
use crate::own_lock::{self, OwnGuard};
use crate::run_control::short_id;
use crate::runtime::Runtime;
use crate::store::Store;

/// How the card starts: what the desktop app reads, and how a card from before 1.50.0 is known.
const LEAD: &str = "Nothing is moving \"";
/// Passes a task must stand still through.
const PASSES: u32 = 4;
/// The same when someone may be waiting on purpose.
const SLOW_PASSES: u32 = 5 * PASSES;
/// Tasks named in one list on the card.
const MAX_NAMED: usize = 5;

/// `"A", "B" and 3 more`.
fn named(titles: &[String]) -> String {
    let list: Vec<String> = titles
        .iter()
        .take(MAX_NAMED)
        .map(|t| format!("\"{t}\""))
        .collect();
    let list = list.join(", ");
    match titles.len().saturating_sub(MAX_NAMED) {
        0 => list,
        more => format!("{list} and {more} more"),
    }
}

pub(super) fn is_ours(a: &Ask) -> bool {
    a.is_card(AskReason::Stalled, LEAD)
}

impl Why {
    /// What the card says happened: also how a pass sees that an open card still holds.
    const fn says(&self) -> &'static str {
        match self {
            Self::NotChecked => "it waits for its check, but no check is running.",
            Self::NotHandedOver => {
                "every subtask is finished, but the task itself was not checked."
            }
            Self::NotPassed { .. } => "its check did not pass, and nobody took it up.",
            Self::NotAdopted => {
                "a version was picked from its trial, but the task was not finished."
            }
            Self::NotPicked { passed: true, .. } => {
                "its eval has ended, and nobody picked a result."
            }
            Self::NotPicked { passed: false, .. } => {
                "its eval has ended, and no result passed its check."
            }
            Self::NotStarted => "it is ready to start, but no agent has started on it.",
            Self::Ended(_) => "its agent ended without handing it over.",
            Self::NotPlanned(_) => "its leader ended before its plan was ready.",
            Self::Quiet(_) => "its agent stopped without handing it over, and nobody took it up.",
            Self::Blocked(_) => {
                "its agent could not finish it and set it blocked, and nobody took it up."
            }
            Self::HeldUp => "an agent set it blocked, so it does not go on.",
            Self::Waiting(_) => "its agent waits for something in its terminal.",
            Self::OnlyDrafts(_) => "all that is left under it are drafts nobody approved.",
        }
    }

    fn next(&self, task: &str) -> String {
        match self {
            Self::NotChecked | Self::NotHandedOver | Self::NotAdopted => format!(
                "Verify it (`capi task verify {task}`), or set it to done if you checked it yourself."
            ),
            Self::NotPassed { said, .. } => format!(
                "The check said: {}\nHave what is missing done, then verify it again (`capi task verify {task}`).",
                clip(said, 400)
            ),
            Self::NotPicked { trial, .. } => format!(
                "Pick one (`capi eval pick {} --variant <n> --reason \"…\"`), or start an ordinary worker (`capi run start {task}`).",
                short_id(trial)
            ),
            Self::NotStarted => format!(
                "Start it (`capi run start {task}`), or cancel it if it is no longer needed."
            ),
            // A new agent knows nothing of the half-done work and pays for reading everything again.
            Self::Ended(run) => format!(
                "Let it go on where it stopped (`capi run send {} --text \"…\"`), or verify it if the work is there (`capi task verify {task}`).",
                short_id(run)
            ),
            Self::NotPlanned(run) => format!(
                "Let it go on where it stopped (`capi run send {} --text \"…\"`), or submit the plan as it is (`capi plan submit {task}`).",
                short_id(run)
            ),
            Self::Quiet(run) | Self::Blocked(run) => format!(
                "Tell the agent how to go on (`capi run send {} --text \"…\"`), or verify the task if the work is there (`capi task verify {task}`).",
                short_id(run)
            ),
            Self::HeldUp => format!(
                "If what it waited for is settled, let it go on (`capi task set {task} --intent todo`)."
            ),
            Self::Waiting(run) => format!(
                "Look at its terminal (`capi run attach {}`).",
                short_id(run)
            ),
            Self::OnlyDrafts(titles) => format!(
                "Approve them on the plan page (or `capi plan approve <draft>`), or delete those no longer needed. Drafts: {}.",
                named(titles)
            ),
        }
    }

    /// Whether the card `body` still says what is so.
    fn told_in(&self, body: &str) -> bool {
        body.contains(self.says())
            && match self {
                Self::OnlyDrafts(titles) => body.contains(&format!("Drafts: {}.", named(titles))),
                _ => true,
            }
    }

    /// What the daemon does itself when the card is answered with it (`go_on.rs`).
    fn options(&self) -> Vec<String> {
        match self {
            Self::Ended(_) | Self::NotPlanned(_) | Self::HeldUp => vec![GO_ON.into()],
            _ => Vec::new(),
        }
    }

    fn run(&self) -> Option<String> {
        match self {
            Self::Quiet(run) | Self::Blocked(run) | Self::Waiting(run) => Some(run.clone()),
            Self::NotPassed { leader, .. } => leader.clone(),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct State {
    /// Per task: when it last moved, and through how many passes it has stood still since.
    seen: HashMap<String, (String, u32)>,
    /// Per answered card: through how many passes its task has stood still since.
    answered: HashMap<String, u32>,
    /// Handed-over tasks whose lost check was started once more. A second loss is the person's.
    checked_again: HashSet<String>,
    /// Why an ended agent, by its run, could not go on when the person asked for it.
    pub(super) not_resumed: HashMap<String, String>,
    timer: Option<tokio::task::JoinHandle<()>>,
    subs: Vec<Subscription>,
}

#[derive(Debug)]
pub struct Watchdog {
    pub(super) rt: Arc<Runtime>,
    pub(super) store: Arc<Store>,
    scheduler: Arc<Scheduler>,
    verify: Arc<Verify>,
    state: Mutex<State>,
}

impl Watchdog {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        scheduler: Arc<Scheduler>,
        verify: Arc<Verify>,
    ) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            scheduler,
            verify,
            state: Mutex::new(State::default()),
        })
    }

    pub(super) fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
    }

    fn look(&self) -> Result<Vec<Still>, CaptainError> {
        let waits = self.rt.run_control().start_waits(None) || self.scheduler.is_starting();
        self.outside(waits, still)
    }

    /// Reads with what the rule needs besides the database. `waits`: no agent may start now.
    pub(super) fn outside<T>(
        &self,
        waits: bool,
        read: impl FnOnce(&Core, &Outside<'_>) -> Result<T, CaptainError>,
    ) -> Result<T, CaptainError> {
        let rc = self.rt.run_control();
        self.store.query(|c| {
            let active = c.runs_active()?;
            let startable = self.scheduler.startable(c, &active)?;
            let outside = Outside {
                startable: startable.into_iter().map(|n| n.task.id).collect(),
                room: !waits && self.scheduler.free_slots(&active) > 0,
                preparing: &|id| {
                    rc.is_preparing(id)
                        || rc.start_waits(Some(id))
                        || self.scheduler.waits_for_network(id)
                },
                checking: &|id| self.verify.is_checking(id),
                background: &|id| rc.has_background_work(id),
                auto_verify: self.verify.auto(),
            };
            read(c, &outside)
        })
    }

    /// One look at every task: files a card for a tree that stands still, closes those that moved.
    pub fn pass(&self) -> Result<(), CaptainError> {
        let found = self.look()?;
        let told = self.cards(AskState::Dismissed)?;
        self.check_again(&found, &told)?;
        let due = self.count(&found);
        let mut open = self.cards(AskState::Open)?;
        open.retain(is_ours);
        open.retain(|a| {
            let holds = found
                .iter()
                .any(|s| a.task_id.as_deref() == Some(&s.task) && s.why.told_in(&a.body));
            if !holds {
                self.dismiss(a);
            }
            holds
        });
        if due.is_empty() {
            return Ok(());
        }
        let answered = self.answered(&due)?;
        let mut roots: Vec<&str> = Vec::new();
        for s in &due {
            if roots.contains(&s.root.as_str()) {
                continue;
            }
            roots.push(&s.root);
            let tree: Vec<&Still> = due.iter().filter(|o| o.root == s.root).collect();
            let about = |a: &&Ask| {
                tree.iter()
                    .any(|o| a.task_id.as_deref() == Some(o.task.as_str()))
            };
            // Heard, and left as it is: quiet until something in the tree moves. A card of the
            // agent's own that says why it waits counts too.
            let heard = |a: &&Ask| {
                // A question of its leader is about something else.
                let own = !matches!(s.why, Why::NotPassed { .. });
                (is_ours(a)
                    || has_no_verdict(a)
                    || (own && a.run_id.is_some() && a.run_id == s.why.run()))
                    && a.closed_by.as_deref() == Some("user")
                    && tree
                        .iter()
                        .all(|o| a.answered_at.as_ref() >= Some(&o.moved))
            };
            if open.iter().any(|a| about(&a))
                || told.iter().any(|a| about(&a) && heard(&a))
                || answered.iter().any(|a| about(&a) && heard(&a))
            {
                continue;
            }
            if !self.hand_on_questions(s)? {
                self.file(s, &tree[1..])?;
            }
        }
        Ok(())
    }

    /// The person's answers that somebody may still be acting on: the same card came back while
    /// Captain read what it was told (exploratory test 12/23).
    fn answered(&self, due: &[Still]) -> Result<Vec<Ask>, CaptainError> {
        let mut cards = self.cards(AskState::Answered)?;
        let mut st = self.lock();
        let failed = |s: &Still| matches!(&s.why, Why::Ended(run) | Why::NotPlanned(run) if st.not_resumed.contains_key(run));
        cards.retain(|a| {
            due.iter().any(|s| {
                a.task_id.as_ref() == Some(&s.task)
                    && a.answered_at.as_ref() >= Some(&s.moved)
                    && !failed(s)
            }) && (is_ours(a) || has_no_verdict(a))
        });
        let before = std::mem::take(&mut st.answered);
        cards.retain(|a| {
            let n = before.get(&a.id).copied().unwrap_or(0).saturating_add(1);
            st.answered.insert(a.id.clone(), n);
            n < PASSES
        });
        Ok(cards)
    }

    /// Counts this pass; the tasks that have stood still long enough.
    fn count(&self, found: &[Still]) -> Vec<Still> {
        let mut st = self.lock();
        let before = std::mem::take(&mut st.seen);
        let mut due = Vec::new();
        for s in found {
            let n = match before.get(&s.task) {
                Some((moved, n)) if *moved == s.moved => n.saturating_add(1),
                _ => 1,
            };
            st.seen.insert(s.task.clone(), (s.moved.clone(), n));
            if n == 2 {
                self.not_taken(s);
            }
            if n >= if s.slow { SLOW_PASSES } else { PASSES } {
                due.push(s.clone());
            }
        }
        due
    }

    /// A task that was handed over and whose check is gone gets it once more, a pass after it was
    /// first seen that way: there is nothing for the person to decide.
    ///
    /// Not when they closed the card of that check: a minute after "Dismiss" it ran again, could
    /// again not open a browser, and the same card was back (real Claude, 12/26).
    fn check_again(&self, found: &[Still], dismissed: &[Ask]) -> Result<(), CaptainError> {
        let mut heard = self.cards(AskState::Answered)?;
        heard.extend(dismissed.iter().cloned());
        heard.retain(|a| has_no_verdict(a) && a.closed_by.as_deref() == Some("user"));
        let mut again = std::mem::take(&mut self.lock().checked_again);
        // Not under the lock (`store.rs` says why).
        again.retain(|id| {
            let task = self.store.query(|c| c.task_get(id));
            task.is_ok_and(|t| t.task.task.intent == TaskIntent::Verify)
        });
        let mut st = self.lock();
        st.checked_again = again;
        for s in found {
            let seen = st.seen.get(&s.task).is_some_and(|(at, _)| *at == s.moved);
            if s.why != Why::NotChecked || s.slow || !seen {
                continue;
            }
            let theirs = heard.iter().any(|a| {
                a.task_id.as_ref() == Some(&s.task) && a.answered_at.as_ref() >= Some(&s.moved)
            });
            if theirs || !st.checked_again.insert(s.task.clone()) {
                continue;
            }
            tracing::warn!(
                task = s.task,
                "a task waits for a check that is gone; starting it"
            );
            let (verify, task) = (Arc::clone(&self.verify), s.task.clone());
            tokio::spawn(async move { verify.verify_or_tell(&task, "watchdog").await });
        }
        Ok(())
    }

    /// The person's cards, newest first.
    fn cards(&self, state: AskState) -> Result<Vec<Ask>, CaptainError> {
        self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(state),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        })
    }

    fn dismiss(&self, a: &Ask) {
        let p = DismissParams {
            id: a.id.clone(),
            reason: Some("it moves again".into()),
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))
        {
            tracing::warn!(ask = a.id, error = %e, "could not close the card of a task that moves again");
        }
    }

    /// An agent that is quiet because it asked its leader, which did nothing with it: the person gets
    /// the question itself. A card that only said "its agent stopped" came back after every answer,
    /// for good, because no word to the agent closes what it asked (exploratory test 12/24).
    fn hand_on_questions(&self, s: &Still) -> Result<bool, CaptainError> {
        let Why::Quiet(run) = &s.why else {
            return Ok(false);
        };
        let mut asked = self
            .store
            .query(|c| open_questions(c, &c.run_get(run)?.run, &s.task))?;
        // It does not wait for the answer to one it goes on without.
        asked.retain(|a| a.goes_on_with.is_none());
        for a in &asked {
            tracing::warn!(
                task = s.task,
                ask = a.id,
                "nobody answers an agent's question; telling the person"
            );
            let p = RouteParams {
                id: a.id.clone(),
                route_to: "user".into(),
                reason: Some("nobody answered it".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_route(ctx, &p))?;
        }
        Ok(!asked.is_empty())
    }

    fn file(&self, s: &Still, others: &[&Still]) -> Result<(), CaptainError> {
        let id = short_id(&s.task);
        let mut body = format!(
            "{LEAD}{}\" ({id}): {}{} {}",
            s.title,
            s.why.says(),
            self.not_resumed(&s.why),
            s.why.next(&id)
        );
        if !others.is_empty() {
            let titles: Vec<String> = others.iter().map(|o| o.title.clone()).collect();
            let also = format!("\nAlso standing still in this tree: {}.", named(&titles));
            body.push_str(&also);
        }
        tracing::warn!(task = s.task, why = ?s.why, "a task stands still; telling the person");
        let p = CreateAskParams {
            body,
            task_id: Some(s.task.clone()),
            run_id: s.why.run(),
            kind: Some(AskKind::Stuck),
            options: s.why.options(),
            reason: Some(AskReason::Stalled),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }
}

impl Domain for Watchdog {
    fn name(&self) -> &'static str {
        "watchdog"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let compared = self.listen();
        self.lock().subs.extend(compared);
        let cfg = &self.rt.config;
        if cfg.flag("CAPTAIN_STALL_WATCH") && self.scheduler.enabled() {
            let every = Duration::from_secs_f64(
                cfg.seconds("CAPTAIN_STALL_SECONDS", 120.0) / f64::from(PASSES),
            );
            let me = Arc::clone(&self);
            let timer = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(every).await;
                    if let Err(e) = me.pass() {
                        tracing::warn!(error = %e, "could not look for tasks that stand still");
                    }
                }
            });
            let me = Arc::clone(&self);
            let sub = self.rt.bus.on(move |batch: &Committed| {
                for ask in go_on::answered(batch) {
                    let me = Arc::clone(&me);
                    tokio::spawn(async move {
                        // The task still stands still then: the next pass raises a new card.
                        if let Err(e) = me.go_on(&ask).await {
                            tracing::warn!(ask, error = %e, "an agent that ended could not go on");
                        }
                    });
                }
            });
            let mut st = self.lock();
            st.timer = Some(timer);
            st.subs.push(sub);
        }
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        let mut st = self.lock();
        st.subs.clear();
        if let Some(t) = st.timer.take() {
            t.abort();
        }
        drop(st);
        Box::pin(async {})
    }
}

#[cfg(test)]
#[path = "watchdog_tests.rs"]
mod tests;
