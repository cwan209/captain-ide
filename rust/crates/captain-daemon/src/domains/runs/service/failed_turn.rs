//! An agent whose turn an API error ended sits at its prompt and the task shows as failed. The
//! reason was only in its terminal (exploratory test 12/22: a mistyped model failed the task with
//! no card and nothing in its history), so it goes on a Needs-you card in Claude's own words.
//!
//! A model Claude cannot use is the one error Captain can mend: the card takes a model's name,
//! which is set where the bad one came from, and the run starts again on it.

use captain_adapters::{ErrorKind, pick};
use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::{Ask, AskKind, Run, RunRole, RunState, TaskIntent, TaskPhase};
use captain_protocol::{AskReason, CaptainError};

use super::{Request, Runs, conflict, lock, validation};
use crate::domains::lessons::giving;
use crate::domains::scheduler::leader_guide::leader_brief;
use crate::run_control::StartRunRequest;
use crate::supervisor::StopOptions;

/// How the two cards start: what the desktop app reads, and how cards from before 1.50.0 are known.
const BAD_MODEL: &str = "Claude cannot use the model \"";
const FAILED_TURN: &str = "Claude stopped with an error on \"";

/// The same after the name of the agent, which need not be Claude.
const CANNOT_USE: &str = "cannot use the model \"";
const STOPPED: &str = "stopped with an error on \"";

/// Offered on the card after the default model.
const MODELS: [&str; 3] = ["opus", "sonnet", "haiku"];

/// Longer than any message Claude shows for an API error.
const MAX_SAID: usize = 500;

/// The card of a run whose model Claude refused: its answer is a model's name.
#[must_use]
pub fn asks_for_model(ask: &Ask) -> bool {
    ask.run_id.is_some() && ask.is_card(AskReason::BadModel, BAD_MODEL) && !ask.options.is_empty()
}

/// The model was changed on the card, and the new run did not start.
#[must_use]
pub fn not_started_on(model: &str, why: &str) -> String {
    format!("The task could not start again on the model \"{model}\": {why}. Start it by hand.")
}

fn is_ours(ask: &Ask) -> bool {
    ask.is_card(AskReason::BadModel, BAD_MODEL) || ask.is_card(AskReason::FailedTurn, FAILED_TURN)
}

/// Models to offer instead of `bad`, the default first.
fn offers(default: &str, bad: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in std::iter::once(default).chain(MODELS) {
        if m != bad && !m.is_empty() && !out.iter().any(|o| o == m) {
            out.push(m.to_owned());
        }
    }
    out
}

/// `message` without the name an adapter puts before it: the card says "Gemini says: …" itself.
fn own_words<'a>(agent: &str, message: &'a str) -> &'a str {
    let rest = message.strip_prefix(agent);
    rest.and_then(|m| m.strip_prefix(": ")).unwrap_or(message)
}

impl Runs {
    pub(super) fn on_failed_turn(&self, run: &Run, kind: ErrorKind, message: &str, passes: bool) {
        if kind == ErrorKind::RateLimit {
            self.outage_is_over(&run.id);
            self.on_limit(run, message);
            return;
        }
        // Captain has no task, a trial waits as long as it goes on (`trials/runner/pause.rs`).
        let no_card = run.role == RunRole::Captain || run.trial_id.is_some();
        if no_card && (!passes || self.try_again_later(run).is_none()) {
            self.outage_is_over(&run.id);
        }
        // Captain's errors show in its chat, a trial's in its table; a budget stop is no surprise;
        // an answer about a finished task is read in the terminal it failed in.
        let Some(task_id) = run
            .task_id
            .as_deref()
            .filter(|_| !no_card && kind != ErrorKind::Budget && !self.is_follow_up(&run.id))
        else {
            return;
        };
        let next_try = if passes {
            self.try_again_later(run)
        } else {
            self.outage_is_over(&run.id);
            None
        };
        // One card for an outage, however often it was tried meanwhile.
        if next_try.is_some_and(|n| n > 1) {
            return;
        }
        // Told again in the words of the newest failure, never twice.
        self.close_failed_turn(&run.id);
        let title = self
            .store
            .query(|c| c.task_get(task_id))
            .map(|t| t.task.task.title)
            .unwrap_or_default();
        let model = &run.model;
        // The desktop app reads these sentences, with either name.
        let agent = pick::called(&run.adapter);
        let said: String = own_words(agent, message)
            .trim()
            .chars()
            .take(MAX_SAID)
            .collect();
        let restartable = matches!(run.role, RunRole::Worker | RunRole::Leader);
        let (body, options) = match (kind, restartable) {
            (ErrorKind::Model, true) => (
                format!(
                    "{agent} {CANNOT_USE}{model}\" for \"{title}\": there is no such model, or your account may not use it. Answer with a model's name: Quoll sets it on the task and starts it again.\n{agent} says: {said}"
                ),
                offers(&self.opts.default_model, model),
            ),
            // A verifier's model is not the task's: checking again picks one.
            (ErrorKind::Model, false) => (
                format!(
                    "{agent} {CANNOT_USE}{model}\" to verify \"{title}\": there is no such model, or your account may not use it. Stop this run and verify the task again with another model.\n{agent} says: {said}"
                ),
                Vec::new(),
            ),
            _ if next_try.is_some() => (
                format!(
                    "{agent} {STOPPED}{title}\" and waits. Quoll has it go on by itself once {agent} answers again. Send it a message to try right now.\n{agent} says: {said}"
                ),
                Vec::new(),
            ),
            _ => (
                format!(
                    "{agent} {STOPPED}{title}\" and waits. Once the cause is gone, send it a message and it goes on.\n{agent} says: {said}"
                ),
                Vec::new(),
            ),
        };
        let reason = if kind == ErrorKind::Model {
            AskReason::BadModel
        } else {
            AskReason::FailedTurn
        };
        self.card(run, AskKind::Stuck, reason, body, options);
    }

    /// The agent works again, or failed anew: what the card said is over.
    pub(super) fn close_failed_turn(&self, run_id: &str) {
        let open = self
            .store
            .query(|c| c.ask_open_stuck_of_run(run_id))
            .unwrap_or_default();
        for a in open.iter().filter(|a| is_ours(a)) {
            self.dismiss(&a.id, "the agent went on");
        }
    }

    /// The person chose `model` on the card: set it where the refused one came from, so the rest
    /// of the tree gets it too, and start the run again.
    pub async fn start_on_model(
        &self,
        run_id: &str,
        model: &str,
        actor: &str,
    ) -> Result<(), CaptainError> {
        let run = self.get(run_id)?;
        let Some(task_id) = run.task_id.clone() else {
            return Err(validation(format!("run {} has no task", run.id)));
        };
        let task = self.store.query(|c| c.task_get(&task_id))?.task.task;
        if matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled) {
            return Err(conflict(format!("task {task_id} is {}", task.intent)));
        }
        self.set_model(&run, model, actor)?;
        // A run that ended meanwhile, or that carried on and failed since, is not replaced.
        if run.state != RunState::Errored {
            return Err(conflict(format!("run {} is {}", run.id, run.state)));
        }
        // A run resumed after a daemon restart has no request of its own: it starts from the brief.
        let stored = lock(&self.st).requests.get(run_id).map(|r| r.req.clone());
        let mut req = if let Some(r) = stored {
            r
        } else {
            let brief = giving::hand(&self.rt, &self.store, &task_id, run.role).await?;
            let brief = if run.role == RunRole::Leader {
                leader_brief(&brief, &task_id, task.phase == TaskPhase::Draft)
            } else {
                brief
            };
            let mut r = StartRunRequest::new(&task_id, run.role, brief, model.to_owned());
            r.purpose = run.purpose;
            r.effort.clone_from(&run.effort);
            r
        };
        model.clone_into(&mut req.model);
        // `on_exited` starts it once the old process is gone, as after the trust dialog.
        lock(&self.st).trust_retries.insert(
            run.id.clone(),
            Request {
                req,
                tries: 0,
                new_model: true,
            },
        );
        self.sup
            .stop(
                &run.id,
                StopOptions {
                    force: true,
                    ..StopOptions::default()
                },
            )
            .await;
        Ok(())
    }

    /// The nearest task up the tree that names the refused model; the run's own task when none
    /// does (it was the default).
    fn set_model(&self, run: &Run, model: &str, actor: &str) -> Result<(), CaptainError> {
        let mut at = run.task_id.clone();
        let mut own = None;
        let mut holder = None;
        // Deeper than any real tree: bad data must not hang the answer.
        for _ in 0..64 {
            let Some(id) = at.take() else { break };
            let t = self.store.query(|c| c.task_get(&id))?.task.task;
            if t.model.is_some() {
                holder = Some(t);
                break;
            }
            at.clone_from(&t.parent_id);
            own.get_or_insert(t);
        }
        let named = holder.filter(|t| t.model.as_deref() == Some(run.model.as_str()));
        let Some(t) = named.or(own) else {
            return Ok(());
        };
        let p = UpdateParams {
            id: t.id,
            expect_version: t.version,
            patch: TaskPatch {
                model: Some(Some(model.to_owned())),
                ..TaskPatch::default()
            },
        };
        self.store
            .command_as(actor, |c, ctx| c.task_update(ctx, &p))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{offers, own_words};

    #[test]
    fn a_card_names_the_agent_once() {
        assert_eq!(own_words("Gemini", "Gemini: Error 500"), "Error 500");
        assert_eq!(own_words("Claude", "API Error: 500"), "API Error: 500");
    }

    #[test]
    fn the_default_comes_first_and_the_refused_model_is_not_offered() {
        assert_eq!(offers("sonnet", "gpt-9"), ["sonnet", "opus", "haiku"]);
        assert_eq!(offers("gpt-9", "gpt-9"), ["opus", "sonnet", "haiku"]);
        assert_eq!(offers("claude-x", "opus"), ["claude-x", "sonnet", "haiku"]);
    }
}
