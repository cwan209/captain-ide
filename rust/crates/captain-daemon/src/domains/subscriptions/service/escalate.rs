//! What was handed to an agent and brought nothing: ask the person.

use std::collections::HashSet;

use captain_core::{AskListParams, Run, RunState};
use captain_protocol::{CaptainError, ErrorCode};

use super::{Handling, Subscriptions, closed, event_ask};
use crate::clock::ms_from_iso;
use crate::run_control::short_id;

/// Ends the first line of the card when nobody acted on an event.
pub(super) const NO_SIGN: &str = " shows no sign of handling it, and no leader can take it over.";

impl Subscriptions {
    /// §14.4 auto-escalation: a handler that has shown no sign of work since it was told (no
    /// commit, note or ask on its task) within the limit hands the event to the nearest leader.
    /// Without a leader the person is asked. After a daemon restart the limit begins anew.
    pub async fn escalate(&self) {
        let limit = self.cfg.escalate_ms;
        let now = self.rt.clock.now_ms();
        let due: Vec<(String, Handling)> = self
            .handling
            .all()
            .into_iter()
            .filter(|(_, h)| now - ms_from_iso(&h.since).unwrap_or(now).max(self.began) >= limit)
            .collect();
        for (key, h) in due {
            let Err(err) = self.escalate_one(&key, &h).await else {
                continue;
            };
            // One that fails must not keep the others from being looked at.
            if err.code() == ErrorCode::NotFound {
                self.handling.forget(&key); // Its task was deleted.
            } else {
                tracing::warn!(task = %h.task_id, error = %err, "escalation check failed; trying again");
                self.handling.update(|m| {
                    m.entry(key).or_insert(h);
                });
            }
        }
    }

    async fn escalate_one(&self, key: &str, h: &Handling) -> Result<(), CaptainError> {
        let limit = self.cfg.escalate_ms;
        let task = self.store.query(|c| c.task_get(&h.task_id))?.task.task;
        if closed(&task) {
            self.handling.forget(key);
            return Ok(());
        }
        let handlers = self.handlers(h)?;
        // Still in a turn, or waiting on a permission: busy, not silent. Look again later.
        if handlers
            .iter()
            .any(|r| matches!(r.state, RunState::Working | RunState::WaitingPermission))
        {
            return Ok(());
        }
        self.handling.forget(key);
        if self.worked(h, &handlers)? {
            return Ok(());
        }
        // A merge commit that resolved a conflict is not in task_commits (Mac mini 12/17):
        // look at the branch itself.
        if let (true, Some(before), Some(head_of)) = (h.head_read, &h.head, &self.head_of)
            && let Some(head) = head_of(h.task_id.clone()).await
            && &head != before
        {
            return Ok(());
        }
        let leader = (self.leader_for)(&h.task_id);
        let mins = (limit + 30_000) / 60_000;
        // Name the task: a leader told only a PR and a run id said it was not its subtree.
        let line = format!(
            "{}. Task {} \"{}\" in your subtree: its run {} was told to handle it {mins} min ago and shows no sign of it",
            h.line,
            short_id(&task.id),
            task.title,
            short_id(&h.run_id)
        );
        if let Some(leader) = leader.filter(|l| l.id != h.run_id) {
            self.tell(
                &leader.id,
                &format!("{line}; you are handling it now."),
                true,
            );
            tracing::info!(task = %h.task_id, from = %h.run_id, "event escalated to the leader");
            return Ok(());
        }
        // Authored by the source and with the PR's URL on the second line, so the ask retires
        // with the PR's other asks when it merges or closes (retire_stale).
        let p = event_ask(
            format!(
                "Task {} \"{}\": {}. Its run {}{NO_SIGN}\n{}",
                short_id(&task.id),
                task.title,
                h.line,
                short_id(&h.run_id),
                h.url
            ),
            Some(h.task_id.clone()),
        );
        self.store
            .command_as(&format!("source:{}", h.source_id), |c, ctx| {
                c.ask_create(ctx, &p)
            })?;
        Ok(())
    }

    /// The run told to handle an event, and those that carried it on, over any number of restarts.
    fn handlers(&self, h: &Handling) -> Result<Vec<Run>, CaptainError> {
        let runs = self.runs_of(&h.task_id, false)?;
        self.store.query(|c| {
            let mut told = Vec::new();
            for r in runs {
                if c.run_and_before(&r.id)?.contains(&h.run_id) {
                    told.push(r);
                }
            }
            Ok(told)
        })
    }

    /// A sign the handler acted since it was told: a commit on the task, anything it wrote on the
    /// task, or an ask it raised (Mac mini 12/17: a worker that asked for help was escalated 22 s
    /// later). A turn alone is not: every delivered message makes one.
    fn worked(&self, h: &Handling, handlers: &[Run]) -> Result<bool, CaptainError> {
        let ids: HashSet<&str> = handlers.iter().map(|r| r.id.as_str()).collect();
        let actors: HashSet<String> = handlers.iter().map(|r| format!("run:{}", r.id)).collect();
        let since = h.since.as_str();
        if self
            .store
            .query(|c| c.task_commits(&h.task_id))?
            .iter()
            .any(|c| c.created_at.as_str() > since)
        {
            return Ok(true);
        }
        let asks = self.store.query(|c| {
            c.ask_all(&AskListParams {
                task_id: Some(h.task_id.clone()),
                ..AskListParams::default()
            })
        })?;
        if asks.iter().any(|a| {
            a.created_at.as_str() > since && a.run_id.as_deref().is_some_and(|r| ids.contains(r))
        }) {
            return Ok(true);
        }
        let past = self.store.query(|c| c.task_past(&h.task_id))?;
        Ok(past
            .iter()
            .any(|e| e.ts.as_str() > since && actors.contains(&e.actor)))
    }
}
