//! Agents that lost their conversation: their session was gone, so they started over from the brief.
//! One card names them all. After one restart that hit every agent there was a card for each, 11 in
//! all (12/23).

use std::sync::PoisonError;

use captain_core::domains::tasks::LogParams;
use captain_core::{AskKind, AskState, CreateAskParams, Run};

use super::Runs;
use crate::run_control::short_id;

/// The agents this daemon started over, and the open card about them.
#[derive(Debug, Default)]
pub(super) struct StartedOver {
    lines: Vec<String>,
    card: Option<String>,
}

fn many(lines: &[String]) -> String {
    format!(
        "{} agents could not resume their sessions, so each started a fresh one from its task brief. Earlier conversations are not in their context:\n{}",
        lines.len(),
        lines.join("\n")
    )
}

impl Runs {
    /// Puts on its task that `fresh` works on it in place of the agent whose conversation could
    /// not go on.
    pub(super) fn note_new_agent(&self, fresh: &Run) {
        let Some(task) = &fresh.task_id else { return };
        let p = LogParams {
            id: task.clone(),
            kind: "note".into(),
            text: format!(
                "The earlier agent's conversation could not be continued, so a new agent ({}) took over. It starts from the brief and from what was done.",
                short_id(&fresh.id)
            ),
        };
        if let Err(err) = self
            .store
            .command_as("system", |c, ctx| c.task_log(ctx, &p))
        {
            tracing::warn!(task, error = %err, "could not note a new agent");
        }
    }

    /// Tells the person that `fresh` does not know what `run` was told.
    pub(super) fn tell_started_over(&self, run: &Run, fresh: &Run) {
        let title = run
            .task_id
            .as_ref()
            .and_then(|t| self.store.query(|c| c.task_get(t)).ok())
            .map(|g| g.task.task.title);
        let line = match (title, &run.task_id) {
            (Some(title), Some(id)) => format!("- \"{title}\" ({})", short_id(id)),
            _ => format!("- {}", short_id(&fresh.id)),
        };
        // Held while the card is written: two that start over at once must not write two. No domain's
        // state (`own_lock.rs`): nothing else takes it, so nobody waits for it with the store held.
        let mut told = self
            .started_over
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let open = told
            .card
            .take()
            .filter(|id| self.get_ask(id).is_some_and(|a| a.state == AskState::Open));
        if open.is_none() {
            told.lines.clear();
        }
        told.lines.push(line);
        let one = told.lines.len() == 1;
        let p = CreateAskParams {
            body: if one {
                format!(
                    "Run {} could not resume its session, so {} started a fresh one from the task brief. Earlier conversation is not in its context.",
                    run.id, fresh.id
                )
            } else {
                many(&told.lines)
            },
            task_id: run.task_id.clone().filter(|_| one),
            run_id: one.then(|| fresh.id.clone()),
            kind: Some(AskKind::Interrupted),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        match self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        {
            Ok(a) => {
                told.card = Some(a.ask.id);
                if let Some(old) = open {
                    self.dismiss(&old, "one card names all of them");
                }
            }
            Err(e) => {
                told.card = open;
                tracing::error!(run_id = fresh.id, error = %e, "could not file an ask");
            }
        }
    }
}
