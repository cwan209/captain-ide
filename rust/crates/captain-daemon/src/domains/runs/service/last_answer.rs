//! An answer a restart cut off (exploratory C13, 12/23). The check of a short task can pass while
//! its agent still writes what the person reads (`scheduler/finished/last_words.rs`), and an agent
//! can be answering a message about a task finished long ago. A finished task's agent does not
//! start again, so both answers were lost without a word: it goes on, as a follow-up.

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::{RunState, Task, TaskIntent};

use super::{InterruptedRun, Runs};
use crate::domains::tasks::decided::last_decision;
use crate::runtime::Phase;

/// It says what a follow-up is: this session may have been a worker until now.
const NOTE: &str = "[capi] Quoll restarted while you were writing your answer, and the person did not get it. The task is finished and stays so; this session is read-only now: do not go on with the work, and do not change files, commit, push or change the task. Write the whole answer again as your last message, in the language you were writing in, and end your turn.";

/// Whether a run `created` then, at work when the daemon stopped, was answering: it began after the task was
/// finished, or a check finished the task under it. When the person did, that was to stop it.
fn answering(created: &str, intent: TaskIntent, decided: Option<(&str, bool)>) -> bool {
    match decided {
        Some((at, _)) if created > at => true,
        Some((_, by_person)) => intent == TaskIntent::Done && !by_person,
        None => false,
    }
}

impl Runs {
    /// Lets `item` finish the answer about its finished `task`, if it was at one.
    pub(super) fn finish_answer(&self, item: &InterruptedRun, task: &Task) {
        let run = item.run.run.clone();
        if item.was != RunState::Working || !matches!(self.answers_for(&run), Ok(Some(_))) {
            return;
        }
        let decided = self
            .store
            .query(|c| last_decision(c, &task.id))
            .unwrap_or_default();
        let decided = decided.as_ref().map(|(at, person)| (at.as_str(), *person));
        if !answering(&run.created_at, task.intent, decided) {
            return;
        }
        let (Some(me), task) = (self.me(), task.clone()) else {
            return;
        };
        tokio::spawn(async move {
            let mut phase = me.rt().watch_phase();
            let _ = phase.wait_for(|p| *p != Phase::Starting).await;
            // As for a message: two must not resume one session.
            let _one = me.reviving.turn(&task.id).await;
            // Reopened or written to meanwhile: someone else goes on with it.
            let same = me
                .store
                .query(|c| c.task_get(&task.id))
                .is_ok_and(|g| g.task.task.intent == task.intent);
            if !same || me.has_agent(&task.id) {
                return;
            }
            if let Err(e) = me
                .revive(&run, &task, NOTE.to_owned(), Origin::System)
                .await
            {
                tracing::warn!(run_id = run.id, error = %e, "an answer cut off by a restart is lost");
            }
        });
    }

    /// Whether an agent of the task is up, or about to be.
    fn has_agent(&self, task_id: &str) -> bool {
        self.list(&RunListParams {
            task_id: Some(task_id.to_owned()),
            limit: Some(50),
            ..RunListParams::default()
        })
        .is_ok_and(|l| {
            l.items
                .iter()
                .any(|r| r.state.is_live() || r.state == RunState::Queued)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_was_answering() {
        let created = "2026-12-23T09:00:00.000Z";
        let (before, after) = ("2026-12-23T08:00:00.000Z", "2026-12-23T09:30:00.000Z");
        let is = |intent, decided| answering(created, intent, decided);
        // A check passed while it wrote; the person finished or cancelled the task under it.
        assert!(is(TaskIntent::Done, Some((after, false))));
        assert!(!is(TaskIntent::Done, Some((after, true))));
        assert!(!is(TaskIntent::Cancelled, Some((after, false))));
        // Started about a task that was finished already.
        assert!(is(TaskIntent::Done, Some((before, true))));
        assert!(is(TaskIntent::Cancelled, Some((before, true))));
        assert!(!is(TaskIntent::Done, None));
    }
}
