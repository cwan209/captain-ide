//! Take-over, the person's attention, and permission approvals.

use std::collections::HashSet;
use std::path::Path;

use captain_adapters::{AgentEvent, ApprovalDecision, Approvals};
use captain_core::domains::asks::ALLOWED_FOR_TASK;
use captain_core::{Ask, AskKind, AskState, Run, RunRole, UpdateRunParams};
use captain_protocol::{AskReason, CaptainError};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::events::Committed;
use crate::supervisor::left_behind;

use super::{
    ANSWER_IN_TERMINAL, NeedsUser, RunNeedsUser, Runs, decidable_in_captain, lock, validation,
};

const NOT_FOR_A_VERIFIER: &str = "Refused: nobody is asked for a reviewer. What it may run \
without a yes are the repository's own commands (`make test`, `go test ./...`, `npm test`), with \
nothing chained on but looking at their output. If this one asked to leave the sandbox, run it \
inside. If a criterion cannot be checked that way, say so \
in your verdict; do not count it against the work.";

impl Runs {
    // ---- takeover ----------------------------------------------------------------------------

    fn terminal_asks(&self, run_id: &str) -> Vec<Ask> {
        self.store
            .query(|c| c.ask_open_permissions_of_run(run_id))
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.ask)
            .filter(|a| !decidable_in_captain(a))
            .collect()
    }

    /// `run.takeover`: the person's keystrokes reach the pty only while this is on (§7.3).
    pub fn takeover(&self, r: &str, on: bool, actor: &str) -> Result<Run, CaptainError> {
        let run = self.get(r)?;
        if on && !self.sup.has(&run.id) {
            return Err(validation(format!(
                "run {} has no live terminal to take over",
                run.id
            )));
        }
        self.update(
            &UpdateRunParams {
                id: run.id.clone(),
                taken_over: Some(on),
                ..UpdateRunParams::default()
            },
            actor,
        )?;
        self.sup.set_taken_over(&run.id, on);
        // Taken over to answer a dialog only the terminal can answer: hand it back once that is
        // done, or the run stays "taken over" and Captain's messages wait (web, Mac mini 12/17).
        let for_dialog = on && !self.terminal_asks(&run.id).is_empty();
        let mut st = lock(&self.st);
        if for_dialog {
            st.for_dialog.insert(run.id.clone());
        } else {
            st.for_dialog.remove(&run.id);
        }
        drop(st);
        if !on {
            self.spawn_flush(&run.id);
        }
        self.get(&run.id)
    }

    fn hand_back_after_dialog(&self, run_id: &str) {
        if !lock(&self.st).for_dialog.contains(run_id) || !self.terminal_asks(run_id).is_empty() {
            return;
        }
        lock(&self.st).for_dialog.remove(run_id);
        let Ok(run) = self.get(run_id) else { return };
        if !run.taken_over || run.state.is_terminal() {
            return;
        }
        let _ = self.update(
            &UpdateRunParams {
                id: run_id.to_owned(),
                taken_over: Some(false),
                ..UpdateRunParams::default()
            },
            "system",
        );
        self.sup.set_taken_over(run_id, false);
        self.spawn_flush(run_id);
    }

    pub(super) fn needs_user(
        &self,
        run: &Run,
        kind: NeedsUser,
        detail: String,
        request_id: Option<String>,
    ) {
        let (name, ask_kind) = match kind {
            NeedsUser::WorkspaceTrust => ("workspace_trust", AskKind::Stuck),
            NeedsUser::MessageNotDelivered => ("message_not_delivered", AskKind::Question),
            NeedsUser::Permission => ("permission", AskKind::Permission),
        };
        if kind != NeedsUser::Permission {
            self.rt.bus.emit(&RunNeedsUser {
                run_id: run.id.clone(),
                kind: name,
                detail: detail.clone(),
            });
        }
        if kind == NeedsUser::MessageNotDelivered {
            self.card(run, ask_kind, AskReason::NotDelivered, detail, Vec::new());
        } else {
            self.ask(&run.id, run.task_id.clone(), ask_kind, detail, request_id);
        }
    }

    // ---- approvals ---------------------------------------------------------------------------

    /// The person has the agent's terminal and its dialog is there to answer.
    pub(super) fn answers_in_terminal(&self, run: &Run) -> bool {
        run.taken_over && !lock(&self.st).asks_only_here.contains(&run.id)
    }

    /// A permission ask whose hook is still open.
    #[must_use]
    pub fn is_awaiting_approval(&self, ask_id: &str) -> bool {
        lock(&self.st).awaiting.contains(ask_id)
    }

    /// The hook's reply when a permission request needs no person: the run never waits and no card
    /// appears.
    pub async fn allow_unasked(
        &self,
        run_id: &str,
        event: &str,
        payload: &Value,
    ) -> Option<String> {
        let run = self.get(run_id).ok()?;
        let adapter = self.adapter(&run.adapter).ok()?;
        if adapter.capabilities().approvals != Approvals::Decide {
            return None;
        }
        let ends = adapter.only_ends(event, payload);
        let why = if adapter.asks_only_to_read(event, payload, &self.opts.home) {
            "a read-only lookup"
        } else if lock(&self.st).own_code_free.contains(&run.id)
            && adapter.runs_own_code(event, payload, Path::new(&run.cwd), &self.opts.home)
        {
            "a command of the task's own repository, or a look at a file"
        } else if let (Some(task), Some(call)) = (run.task_id, adapter.exact_call(event, payload))
            && lock(&self.st).allowed_calls.contains(&(task, call))
        {
            "a command the person allowed for this task"
        } else if left_behind::all_of_run(&run.id, &self.opts.home, ends).await {
            "it ends only what this run started"
        } else if run.role == RunRole::Verifier && adapter.exact_call(event, payload).is_some() {
            // It has nobody to ask: a card would hold up the check until the person saw it.
            tracing::info!(run = run_id, "a verifier's request was refused");
            return adapter.approval_reply(&ApprovalDecision {
                allow: false,
                message: Some(NOT_FOR_A_VERIFIER.into()),
            });
        } else {
            return None;
        };
        tracing::info!(run = run_id, why, "allowed without asking");
        adapter.approval_reply(&ApprovalDecision {
            allow: true,
            message: None,
        })
    }

    /// See `Adapter::exact_call`.
    #[must_use]
    pub fn exact_call(&self, run_id: &str, event: &str, payload: &Value) -> Option<String> {
        let run = self.get(run_id).ok()?;
        self.adapter(&run.adapter).ok()?.exact_call(event, payload)
    }

    /// Hold a permission hook open until the person decides in Captain (§8.2). Returns the text
    /// the hook prints for the agent, or `None`: no decision in time, the person is at the
    /// terminal, or the adapter can't take decisions. Then only the agent's own dialog can answer.
    ///
    /// `gone` fires when the hook's connection closes. Claude kills the hook when the person
    /// answers No in its dialog (Mac mini, 12/15), and nothing else says so: the ask closes then.
    ///
    /// `exact` is remembered for the task when the person allows it for the task.
    pub async fn await_approval(
        &self,
        run_id: &str,
        request_id: &str,
        exact: Option<String>,
        gone: CancellationToken,
    ) -> Option<String> {
        let run = self.get(run_id).ok()?;
        let adapter = self.adapter(&run.adapter).ok()?;
        if adapter.capabilities().approvals != Approvals::Decide {
            return None;
        }
        // Whoever took over answers in the terminal; holding the hook would only delay Claude.
        if self.answers_in_terminal(&run) {
            return None;
        }
        let ask = self
            .store
            .query(|c| c.ask_open_permission(run_id, request_id))
            .ok()??;
        lock(&self.st).awaiting.insert(ask.id.clone());
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();
        let watched = ask.id.clone();
        let sub = self.rt.bus.on(move |b: &Committed| {
            if b.0
                .iter()
                .any(|e| e.entity == "ask" && e.entity_id == watched)
            {
                let _ = tx.send(());
            }
        });
        let deadline = tokio::time::sleep(self.opts.approval_wait);
        tokio::pin!(deadline);
        let outcome = loop {
            tokio::select! {
                () = gone.cancelled() => {
                    if self.get_ask(&ask.id).is_some_and(|a| a.state == AskState::Open) {
                        self.dismiss(&ask.id, "the agent stopped waiting (answered in its terminal)");
                    }
                    break None;
                }
                () = &mut deadline => {
                    if lock(&self.st).asks_only_here.contains(run_id) {
                        self.dismiss(&ask.id, "Quoll stopped waiting for a decision; the agent was refused");
                        break None;
                    }
                    self.to_terminal(run_id, &ask, request_id, "Quoll stopped waiting for a decision.");
                    break None;
                }
                Some(()) = rx.recv() => {
                    if let Some(now) = self.get_ask(&ask.id)
                        && now.state != AskState::Open
                    {
                        break Some(now);
                    }
                }
            }
        };
        drop(sub);
        lock(&self.st).awaiting.remove(&ask.id);
        let decided = outcome?;
        if decided.state != AskState::Answered {
            return None;
        }
        // Only the person allows. `Asks::answer` keeps an agent's words out of the answer; this
        // holds for whatever else may close an ask one day.
        let person = decided.closed_by.as_deref() == Some("user");
        let answer = decided.answer?;
        if person
            && answer == ALLOWED_FOR_TASK
            && let (Some(task), Some(call)) = (run.task_id, exact)
        {
            lock(&self.st).allowed_calls.insert((task, call));
        }
        let message = answer.strip_prefix("deny: ").map(str::to_owned);
        adapter.approval_reply(&ApprovalDecision {
            allow: person && (answer == "allow" || answer == ALLOWED_FOR_TASK),
            message,
        })
    }

    /// No hook can carry a decision on this ask any more, but the agent's dialog still waits:
    /// it is filed again for the same request, saying where to answer (Mac mini 12/17).
    fn to_terminal(&self, run_id: &str, ask: &Ask, request_id: &str, why: &str) {
        if self
            .get_ask(&ask.id)
            .is_none_or(|a| a.state != AskState::Open)
        {
            return;
        }
        let Ok(run) = self.get(run_id) else { return };
        if run.state.is_terminal() {
            return;
        }
        self.dismiss(
            &ask.id,
            &format!("{why} Filed again to be answered in the terminal."),
        );
        self.ask(
            run_id,
            run.task_id,
            AskKind::Permission,
            format!("{}\n\n{why} {ANSWER_IN_TERMINAL}", ask.body),
            Some(request_id.to_owned()),
        );
    }

    /// Permission asks the agent no longer waits on: answered in the terminal, or it gave up.
    pub(super) fn close_stale_permissions(
        &self,
        run_id: &str,
        reason: &str,
        event: Option<&AgentEvent>,
    ) {
        // Claude shows its own dialog while the hook waits (Mac mini, 12/15), so a waited-on ask
        // can be answered there too: the call running says so. Another tool call finishing says
        // nothing about this one, so a waited-on ask stays for that.
        let (is_tool, answered): (bool, HashSet<String>) = match event {
            Some(AgentEvent::ToolCall { answers, .. }) => (
                true,
                answers.clone().unwrap_or_default().into_iter().collect(),
            ),
            _ => (false, HashSet::new()),
        };
        let open = self
            .store
            .query(|c| c.ask_open_permissions_of_run(run_id))
            .unwrap_or_default();
        for p in open {
            // A network card waits for the person whatever the agent does; the run's end closes it.
            if event.is_some() && super::network::host_of(&p.ask).is_some() {
                continue;
            }
            let waited = self.is_awaiting_approval(&p.ask.id);
            let ran_it = p.request_id.as_ref().is_some_and(|r| answered.contains(r));
            if !waited || !is_tool || ran_it {
                self.dismiss(&p.ask.id, reason);
            }
        }
        self.hand_back_after_dialog(run_id);
    }
}
