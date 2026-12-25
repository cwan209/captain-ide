//! The rule that no task stands still in silence: an approved, unfinished task has an agent at work,
//! waits for one to be free, waits for another task, is being checked, or has a card in Needs you.
//! This finds the tasks for which none of that holds: nobody takes the next step (`next_step.rs`),
//! or there is none.
//!
//! What a person decided is not a stall: a paused tree, a draft, a task they never started or
//! stopped themselves, an agent they talk to in its terminal. An agent that set its own subtask
//! blocked paused nothing: its leader was told, and may have done nothing with it (exploratory test
//! 12/23). But when drafts are all that is left
//! under an approved task, the person may have forgotten them: the tree showed "running" for good
//! (exploratory test 12/23).

use captain_core::Core;
use captain_protocol::CaptainError;

use super::next_step::{Look, Next, Outside};

/// Why nothing moves a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Why {
    /// It waits for a check that is not running.
    NotChecked,
    /// Every subtask is finished, and the task itself went to no check.
    NotHandedOver,
    /// Every subtask is finished and the task was checked since, and found wanting. `said`: what the
    /// check found; `leader`: who heard it and is still there.
    NotPassed {
        leader: Option<String>,
        said: String,
    },
    /// A version was picked from its trial, which finishes the task, and it is not finished (D17).
    NotAdopted,
    /// Its eval ended and holds it until someone picks (exploratory P67). `passed`: a result did.
    NotPicked { trial: String, passed: bool },
    /// It may start, there is room, and nobody started it.
    NotStarted,
    /// Its agent, this run, ended and left it unfinished.
    Ended(String),
    /// A draft whose leader, this run, ended before the person was asked about its plan.
    NotPlanned(String),
    /// Its agent sits at its prompt, and so does everyone else in the tree.
    Quiet(String),
    /// Its agent, this run, could not finish it and set it blocked, and everyone in the tree is quiet.
    Blocked(String),
    /// An agent set it blocked, and no worker is on it to ask: neither it nor what is under it starts.
    HeldUp,
    /// Its agent waits for something only a person can give, and no card says so.
    Waiting(String),
    /// All that is left under it are drafts nobody approved, by their titles.
    OnlyDrafts(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Still {
    pub task: String,
    pub root: String,
    pub title: String,
    pub why: Why,
    /// Give it longer: an agent may be waiting on purpose, or the person judging it themselves.
    pub slow: bool,
    /// When anything last happened to it.
    pub moved: String,
}

/// Why a task whose next step is this one stands still, if nobody takes the step; and whether that
/// is slow.
fn due(next: Next) -> Option<(Why, bool)> {
    match next {
        Next::Settled | Next::Wait(_) => None,
        Next::StartWorker => Some((Why::NotStarted, false)),
        Next::HandOver => Some((Why::NotHandedOver, false)),
        Next::Check { by_person } => Some((Why::NotChecked, by_person)),
        Next::Stuck { why, slow } => Some((why, slow)),
    }
}

/// Every task that stands still, in the order a person would read them.
pub(super) fn still(c: &Core, out: &Outside<'_>) -> Result<Vec<Still>, CaptainError> {
    let look = Look::new(c, out)?;
    let mut found = Vec::new();
    for n in look.nodes.values() {
        let next = look.next(n)?;
        let busy = match next {
            Next::Check { by_person: false } => look.in_a_turn(n),
            _ => look.busy(n),
        };
        let Some((why, slow)) = due(next) else {
            continue;
        };
        // A step may be late while somebody works or the person has a card to answer.
        if !busy && !look.has_card(n) {
            found.push(Still {
                task: n.task.id.clone(),
                root: look.root(n).task.id.clone(),
                title: n.task.title.clone(),
                why,
                slow,
                moved: look.moved(n)?,
            });
        }
    }
    let ord = |id: &str| look.nodes.get(id).map_or(0.0, |n| n.task.ord);
    found.sort_by(|a, b| {
        a.root
            .cmp(&b.root)
            .then_with(|| ord(&a.task).total_cmp(&ord(&b.task)))
            .then_with(|| a.task.cmp(&b.task))
    });
    Ok(found)
}

#[cfg(test)]
#[path = "stalled_tests.rs"]
mod tests;
