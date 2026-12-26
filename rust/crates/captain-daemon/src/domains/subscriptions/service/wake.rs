//! Getting a line to the agent that looks after an item: into its run, or by resuming it.

use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::{Run, RunListParams, RunRole, RunState, Watch};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::unheard::{self, COPY, HANDLING, LEADER_TOO, LEADING};
use super::{Handling, Observed, Subscriptions, closed, event_ask, todo};
use crate::domains::git::ship::outgrown::{CONFLICTS, hears_later};
use crate::run_control::{Resume, StartRunRequest, short_id};
use crate::runtime::Phase;

/// Comes once per PR and may be what a tree waits for: not held back like comments and checks. A
/// leader told of one merge heard of the next, which it waited for, 5 minutes later (real Claude,
/// 12/23).
fn settles(o: &Observed) -> bool {
    matches!(o.change.kind.as_str(), "pr.merged" | "pr.closed")
}

impl Subscriptions {
    pub(super) fn runs_of(&self, task_id: &str, live: bool) -> Result<Vec<Run>, CaptainError> {
        let p = RunListParams {
            task_id: Some(task_id.to_owned()),
            live: live.then_some(true),
            limit: (!live).then_some(20),
            ..RunListParams::default()
        };
        // Trial variants never get deliveries (§21.2): only the picked result meets the world.
        Ok(self
            .store
            .query(|c| c.run_list(&p))?
            .items
            .into_iter()
            .filter(|r| r.trial_id.is_none())
            .collect())
    }

    /// The run handling this task: the named one if live, else the task's newest live non-leader
    /// run.
    fn handler_run(&self, sub: &Watch) -> Result<Option<Run>, CaptainError> {
        let named = sub
            .actions
            .iter()
            .find(|a| a.get("do").and_then(Value::as_str) == Some("wake_run"))
            .and_then(|a| a.get("runId"))
            .and_then(Value::as_str);
        if let Some(r) = named.and_then(|id| self.run(id))
            && r.state.is_live()
            && r.trial_id.is_none()
        {
            return Ok(Some(r));
        }
        let Some(task_id) = &sub.task_id else {
            return Ok(None);
        };
        let live = self.runs_of(task_id, true)?;
        let handler = live
            .iter()
            .find(|r| r.role == RunRole::Worker)
            .or_else(|| live.iter().find(|r| r.role != RunRole::Leader));
        if let Some(h) = handler {
            return Ok(Some(h.clone()));
        }
        // Its worker ended: it still knows the code best, so it is resumed to handle it (#105).
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        if closed(&task) {
            return Ok(None);
        }
        Ok(self
            .runs_of(task_id, false)?
            .into_iter()
            .find(|r| r.role == RunRole::Worker && r.session_ref.is_some()))
    }

    pub(super) fn wake_run(&self, sub: &Watch, o: &Observed) -> Result<Vec<String>, CaptainError> {
        if let Some(run) = self.handler_run(sub)? {
            self.tell(
                &run.id,
                &format!(
                    "{}{HANDLING} {}{}",
                    o.line(),
                    o.detail_hint(),
                    todo(&o.change.kind)
                ),
                settles(o),
            );
            if let Some(task_id) = &sub.task_id {
                let key = format!("{task_id}|{}|{}", o.item_key, o.change.observation_key);
                self.handling.set(
                    &key,
                    Handling {
                        run_id: run.id.clone(),
                        task_id: task_id.clone(),
                        line: o.line(),
                        source_id: o.source_id.clone(),
                        url: o.url().to_owned(),
                        head_read: false,
                        head: None,
                        since: self.now(),
                    },
                );
                if let Some(head_of) = &self.head_of {
                    let fut = head_of(task_id.clone());
                    let weak = self.me.clone();
                    tokio::spawn(async move {
                        let sha = fut.await;
                        let Some(me) = weak.upgrade() else { return };
                        me.handling.update(|m| {
                            if let Some(h) = m.get_mut(&key) {
                                h.head_read = true;
                                h.head = sha;
                            }
                        });
                    });
                }
            }
            return Ok(vec![format!("wake_run:{}", run.id)]);
        }
        // Nobody on the task: its leader handles it, or the user if there is none (§14.4).
        let leader = sub.task_id.as_deref().and_then(|t| (self.leader_for)(t));
        if let Some(leader) = leader {
            self.tell(
                &leader.id,
                &format!(
                    "{}{LEADING}{} is live, so you are handling this; {}",
                    o.line(),
                    short_id(sub.task_id.as_deref().unwrap_or_default()),
                    o.detail_hint()
                ),
                settles(o),
            );
            return Ok(vec![format!("wake_leader:{}", leader.id)]);
        }
        self.ask_user(sub.task_id.as_deref(), o)?;
        Ok(vec!["ask_user".into()])
    }

    pub(super) fn wake_leader(
        &self,
        sub: &Watch,
        o: &Observed,
        also_run: bool,
    ) -> Result<Vec<String>, CaptainError> {
        let Some(task_id) = &sub.task_id else {
            return Ok(vec![]);
        };
        let leader = (self.leader_for)(task_id);
        let handler = if also_run {
            self.handler_run(sub)?
        } else {
            None
        };
        let Some(leader) = leader else {
            return Ok(vec![]);
        };
        if handler.as_ref().is_some_and(|h| h.id == leader.id) {
            return Ok(vec![]);
        }
        if also_run && handler.is_none() {
            return Ok(vec![]); // wake_run already made the leader the handler
        }
        let note = match &handler {
            None => format!("{LEADER_TOO} {}", o.detail_hint()),
            Some(h) => format!(
                "{COPY}{} is handling it; act only if you need to step in",
                short_id(&h.id)
            ),
        };
        self.tell(&leader.id, &format!("{}{note}", o.line()), settles(o));
        Ok(vec![format!("wake_leader:{}", leader.id)])
    }

    pub(super) fn deliver(self: Arc<Self>, target: &str, lines: Vec<String>) {
        let Some(run) = self.run(target) else {
            self.outbox.sent(target, &lines); // Deleted with its task.
            return;
        };
        let run = self.current(run.clone()).unwrap_or(run);
        // Not yet: after a restart its process is not back, before its session it has no inbox, and
        // while the person has its terminal nothing goes in. The run's own queue for these is lost
        // with the daemon; here the news stays on disk.
        if self.rt.phase() != Phase::Ready
            || run.taken_over
            || matches!(run.state, RunState::Queued | RunState::Starting)
        {
            self.later(target, &lines);
            return;
        }
        // The handler's clock starts when it hears, not when the source saw it: the coalescing
        // window ate 60 of a 90 s escalation limit on the Mac mini (12/17).
        let heard = self.now();
        self.handling.update(|m| {
            for h in m.values_mut().filter(|h| h.run_id == target) {
                h.run_id.clone_from(&run.id);
                if h.since < heard {
                    h.since.clone_from(&heard);
                }
            }
        });
        let mut text = if let [one] = lines.as_slice() {
            format!("[Quoll] {one}")
        } else {
            let list: Vec<String> = lines.iter().map(|l| format!("- {l}")).collect();
            format!("[Quoll] Updates from watched sources:\n{}", list.join("\n"))
        };
        let target = target.to_owned();
        let me = Arc::clone(&self);
        tokio::spawn(async move {
            if let Some(more) = me.solved_already(&run, &lines).await {
                text = format!("{text}\n{more}");
            }
            let sent = if run.state.is_live() {
                let rc = me.rt.run_control();
                rc.send_to_run(&run.id, &text, Origin::System)
                    .await
                    .map(|_| ())
            } else {
                me.resume_with(&run, &text, &lines).await
            };
            match sent {
                Ok(()) => me.outbox.sent(&target, &lines),
                Err(err) => {
                    // It ended in between, most likely: the next try resumes it.
                    tracing::warn!(run = %run.id, error = %err, "could not deliver source news yet");
                    me.later(&target, &lines);
                }
            }
        });
    }

    /// What an agent that hears of a conflict must know first: somebody below it solved it.
    async fn solved_already(&self, run: &Run, lines: &[String]) -> Option<String> {
        let told = |l: &&String| l.contains(CONFLICTS) && l.contains(HANDLING);
        let line = lines.iter().find(told)?;
        let mut bases = self.seen(line).into_iter().map(|s| s.base_ref);
        let base = bases.find(|b| !b.is_empty())?;
        self.solved_below.get()?(run.task_id.clone()?, base).await
    }

    fn later(&self, target: &str, lines: &[String]) {
        for line in lines {
            self.coalescer.add(target, line, true);
        }
    }

    /// The run that carries on `run`'s session now: a restart or earlier news may have resumed it,
    /// more than once.
    fn current(&self, mut run: Run) -> Result<Run, CaptainError> {
        if let Some(task_id) = run.task_id.clone() {
            // Newest first, so walking back finds each resumed run after the one it came from.
            let all = self.runs_of(&task_id, false)?;
            for next in all.iter().rev() {
                if next.resumed_from.as_deref() == Some(run.id.as_str()) {
                    run = next.clone();
                }
            }
            // A run that a second restart ended before it began has no successor: the next one
            // carries on what it was to carry on. The person read "nobody is on it" about an agent
            // that was at work (exploratory C36, 12/25).
            let up = |r: &Run| r.state.is_live() || r.state == RunState::Queued;
            if !up(&run) {
                let other = all.into_iter().find(|r| up(r) && r.role == run.role);
                run = other.unwrap_or(run);
            }
        }
        Ok(run)
    }

    /// The run ended before its news arrived: continue its session with the news as the first
    /// message (§14.4, #105), unless its task is finished. When that fails, the person hears.
    async fn resume_with(
        &self,
        run: &Run,
        text: &str,
        lines: &[String],
    ) -> Result<(), CaptainError> {
        let task = match &run.task_id {
            Some(t) => Some(self.store.query(|c| c.task_get(t))?.task.task),
            None => None,
        };
        let lines = self.still_true(task.as_ref(), lines).await;
        if lines.is_empty() {
            return Ok(());
        }
        let open = task.as_ref().is_some_and(|t| !closed(t));
        let rc = self.rt.run_control();
        if open
            && run.session_ref.is_some()
            && let Some(task_id) = &run.task_id
        {
            let mut req = StartRunRequest::new(task_id, run.role, String::new(), run.model.clone());
            req.effort.clone_from(&run.effort);
            req.resume = Some(Resume {
                from: run.id.clone(),
                note: Some(text.to_owned()),
            });
            match rc.start_run(req, "system").await {
                Ok(resumed) => {
                    tracing::info!(from = %run.id, run = %resumed.id, "resumed a run to deliver source news");
                    return Ok(());
                }
                Err(err) => {
                    tracing::warn!(run = %run.id, error = %err, "resume for source news failed");
                }
            }
        }
        if let Some(t) = &task
            && hears_later(&self.rt.config, t, &lines)
        {
            return Ok(());
        }
        let lines = self.without_its_reason(task.as_ref(), lines);
        let lines = self.without_their_own(task.as_ref(), lines).await;
        if lines.is_empty() {
            return Ok(());
        }
        let p = event_ask(unheard::card(task.as_ref(), &lines), run.task_id.clone());
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }
}
