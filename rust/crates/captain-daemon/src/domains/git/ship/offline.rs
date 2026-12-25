//! Work that could not go out because the network was away (a VPN that is off, a laptop that just
//! woke up) is not the person's to solve: Captain tries again by itself, and says so on a card when
//! that has not helped for about half an hour. It goes on trying behind the card, which closes once
//! the work is out: a network that came back needed the person's click (Luke, 12/24). Anything else,
//! such as a refused push or a missing login, raises its card at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskState, Task};
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::sent_by_hand::is_card;
use super::unfinished::BROKE_OFF;
use crate::own_lock::{self, OwnGuard};

/// How long to wait before each new try. After the last one comes the card.
pub(super) const PAUSES: [Duration; 7] = [
    Duration::from_secs(10),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(10 * 60),
];
/// Between two tries once the card is there.
pub(super) const BEHIND_THE_CARD: Duration = Duration::from_secs(5 * 60);

/// How git, ssh and gh say that they did not get through to the other side, or that it is down or
/// wants to be left alone for a while, in lower case.
const OFFLINE: [&str; 24] = [
    "could not resolve host",
    "could not resolve proxy",
    "temporary failure in name resolution",
    "no such host",
    "failed to connect to",
    "couldn't connect to server",
    "error connecting to",
    "connection refused",
    "connection reset",
    "connection timed out",
    "operation timed out",
    "i/o timeout",
    "tls handshake timeout",
    "network is unreachable",
    "network is down",
    "no route to host",
    "timed out after",
    "http 500",
    "http 502",
    "http 503",
    "http 504",
    "returned error: 50",
    "rate limit exceeded",
    "secondary rate limit",
];

/// Words of an answer from the other side: it was reached, so trying again changes nothing.
const ANSWERED: [&str; 5] = [
    "[rejected]",
    "[remote rejected]",
    "permission denied",
    "authentication failed",
    "returned error: 40",
];

pub(crate) fn is_offline(why: &str) -> bool {
    let why = why.to_lowercase();
    OFFLINE.iter().any(|w| why.contains(w)) && !ANSWERED.iter().any(|w| why.contains(w))
}

/// Starts the note on a finished task that could not be delivered for now.
const AWAY_NOTE: &str = "GitHub did not answer, or the network was away: ";

/// Whether a history entry says that the delivery of a task waits for the network.
pub(crate) fn waits_for_network(note: &str) -> bool {
    (note.strip_prefix("note: ")).is_some_and(|n| n.starts_with(AWAY_NOTE))
}

/// The last line of such a card. The desktop app reads it (`views/asks/quiet.rs`).
const KEEPS_TRYING: &str =
    "Quoll keeps trying by itself, and this card closes once the work is out.";

/// The card says that the network was away, and nothing else is in the way.
fn is_offline_card(ask: &Ask) -> bool {
    let body = ask.text();
    is_card(ask)
        && [
            "Could not push ",
            ", but gh could not open a PR: ",
            BROKE_OFF,
        ]
        .iter()
        .filter_map(|w| body.split_once(w))
        .any(|(_, why)| is_offline(why))
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// The number of the try to come; nobody is bothered yet.
    Quiet(usize),
    /// Time for the card, with more tries behind it.
    Card,
}

#[derive(Debug, Default)]
struct Wait {
    tries: usize,
    /// When to try again; `None` while a try runs.
    at: Option<Instant>,
}

/// Tasks whose delivery waits for the network. Only in memory: a new daemon tries at once, since
/// such a task stays in `landing-in-flight.json`.
#[derive(Debug, Default)]
pub(super) struct Waits(Mutex<HashMap<String, Wait>>);

impl Waits {
    fn lock(&self) -> OwnGuard<'_, HashMap<String, Wait>> {
        own_lock::lock(&self.0)
    }

    pub(super) fn begin(&self, task: &str) {
        if let Some(w) = self.lock().get_mut(task) {
            w.at = None;
        }
    }

    /// The person asked for this try, so they hear how it went.
    pub(super) fn begin_last(&self, task: &str) {
        let last = Wait {
            tries: PAUSES.len(),
            at: None,
        };
        self.lock().insert(task.to_owned(), last);
    }

    fn plan(&self, task: &str, now: Instant) -> Next {
        let mut all = self.lock();
        let w = all.entry(task.to_owned()).or_default();
        let Some(pause) = PAUSES.get(w.tries) else {
            w.at = Some(now + BEHIND_THE_CARD);
            return Next::Card;
        };
        w.at = Some(now + *pause);
        w.tries += 1;
        Next::Quiet(w.tries)
    }

    fn stop(&self, task: &str) {
        self.lock().remove(task);
    }

    /// Whether another try is planned; if not, the task's count is over.
    pub(super) fn is_waiting(&self, task: &str) -> bool {
        let mut all = self.lock();
        let waiting = all.get(task).is_some_and(|w| w.at.is_some());
        if !waiting {
            all.remove(task);
        }
        waiting
    }

    fn take_due(&self, now: Instant) -> Vec<String> {
        let mut all = self.lock();
        let due = all
            .iter_mut()
            .filter(|(_, w)| w.at.is_some_and(|t| t <= now));
        due.map(|(id, w)| {
            w.at = None;
            id.clone()
        })
        .collect()
    }
}

impl ShipTrees {
    /// A push or a PR that failed: later again when only the network was away, else a card.
    pub(super) fn not_sent(&self, task: &Task, why: &str) -> Result<(), CaptainError> {
        if !is_offline(why) {
            return self.ask(task, why);
        }
        match self.waits.plan(&task.id, Instant::now()) {
            Next::Quiet(n) => {
                tracing::info!(
                    task = task.id,
                    tries = n,
                    why,
                    "no network to deliver a task"
                );
                if n == 1 {
                    self.note(
                        &task.id,
                        format!("{AWAY_NOTE}Quoll tries again by itself. {why}"),
                    )?;
                }
                Ok(())
            }
            // Put away with its card; out of the archive it is delivered again (`restored.rs`).
            Next::Card if task.archived_at.is_some() => {
                self.waits.stop(&task.id);
                Ok(())
            }
            // One card for one outage, also when git words the next failure differently.
            Next::Card if self.knows_of_outage(task)? => Ok(()),
            Next::Card => self.ask(task, &format!("{why}\n{KEEPS_TRYING}")),
        }
    }

    /// The person has the card, or closed it since the task was done. After "Try again" they do not
    /// know how that went.
    fn knows_of_outage(&self, task: &Task) -> Result<bool, CaptainError> {
        let since = self.done_since(task)?;
        let knows = |a: &Ask| match a.state {
            AskState::Open => true,
            AskState::Dismissed => a.closed_by.as_deref() == Some("user") && a.created_at >= since,
            AskState::Answered => false,
        };
        let asks = self.asks_of(task)?;
        Ok(asks.iter().any(|a| is_offline_card(a) && knows(a)))
    }

    /// Nothing waits for the network any more: the work is out, or another card says what is in the
    /// way now.
    pub(super) fn close_offline_cards(&self, task: &Task) -> Result<(), CaptainError> {
        for ask in self.asks_of(task)? {
            if ask.state != AskState::Open || !is_offline_card(&ask) {
                continue;
            }
            let p = DismissParams {
                id: ask.id,
                reason: Some("the network is back".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }

    /// Tries again whatever has waited long enough at `now`.
    pub(super) fn send_waiting(self: &Arc<Self>, now: Instant) {
        for id in self.waits.take_due(now) {
            let me = Arc::clone(self);
            tokio::spawn(async move {
                if let Err(e) = me.ship(&id).await {
                    tracing::error!(task = id, error = %e, "shipping a finished tree again failed");
                }
                if !me.waits.is_waiting(&id) {
                    me.look_how_it_lands(&id).await;
                }
                // Reopened meanwhile: nothing to deliver any more.
                if !me.waits.is_waiting(&id) && matches!(me.due(&id), Ok(None)) {
                    me.saved.forget(&id);
                }
            });
        }
    }
}

#[cfg(test)]
#[path = "offline_tests.rs"]
mod tests;
