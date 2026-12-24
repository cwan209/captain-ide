//! A question an agent put to the person as its task ended. Nobody works on the task any more, so
//! the card closes; what it said went with it. A leader found that a merge had broken the tests and
//! asked what to do, 16 seconds after its tree was done: the card was gone 7 seconds later, and
//! Captain had just told the person that everything was checked (round 8, 12/24). Captain hears the
//! question instead, and judges whether the person should.

use captain_core::{Ask, AskKind, RunRole, TaskIntent};

use super::Captain;
use crate::domains::tasks::decided::by_person;
use crate::domains::text::clip;
use crate::run_control::short_id;

const MOST: usize = 1200;

impl Captain {
    /// The daemon closed `ask_id`: what Captain hears when it was such a question.
    pub(super) fn last_question(&self, ask_id: &str) -> Option<String> {
        let (ask, role, title) = self
            .store
            .query(|c| {
                let ask = c.ask_get(ask_id)?.ask;
                let (Some(run_id), Some(task_id)) =
                    (ask.author.strip_prefix("run:"), ask.task_id.as_deref())
                else {
                    return Ok(None);
                };
                let role = c.run_get(run_id)?.run.role;
                let task = c.task_get(task_id)?.task.task;
                // Whoever finished it by hand has seen what was open.
                let over = task.intent == TaskIntent::Done && !by_person(c, task_id)?;
                let theirs = ask.kind == AskKind::Question && ask.route_to == "user";
                let agent = matches!(role, RunRole::Leader | RunRole::Worker);
                Ok((over && theirs && agent).then(|| (ask.clone(), role, task.title)))
            })
            .ok()
            .flatten()?;
        Some(text(&ask, role, &title))
    }
}

fn text(ask: &Ask, role: RunRole, title: &str) -> String {
    let quoted = clip(ask.body.trim(), MOST).replace('\n', "\n> ");
    format!(
        "The {role} of task {} \"{title}\" had a question for the person as the task ended. Its card is closed without an answer, because the task is done and nobody waits for one:\n> {quoted}\nIf something in it is still broken or still the person's choice, tell them now with `capi captain say`: what it is, in a sentence or two, and what you suggest. Do so also if you told them that all is well; then say that this is not so. If it is settled or no longer matters, no reply is needed.",
        ask.task_id.as_deref().map_or_else(String::new, short_id),
    )
}
