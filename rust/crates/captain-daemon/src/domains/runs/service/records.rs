//! Store access for runs and asks, and the read-only queries.

use std::collections::HashSet;
use std::path::PathBuf;

use captain_core::domains::asks::{DismissParams, RerouteParams};
use captain_core::domains::runs::{RunPage, run_in_the_way};
use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::{
    Ask, AskKind, Confidence, Core, CreateAskParams, CreateRunParams, Run, RunListParams,
    RunRecord, RunRole, RunState, TaskIntent, TouchParams, TransitionParams, UpdateRunParams,
};
use captain_protocol::{AskReason, CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::run_control::{RunChanged, StartRunRequest};

use super::{Runs, conflict};

/// The task and the tasks above it that are done, cancelled, paused or archived.
fn halted(c: &Core, task_id: &str) -> Result<HashSet<String>, CaptainError> {
    let mut out = HashSet::new();
    let mut seen = HashSet::new();
    let mut at = Some(task_id.to_owned());
    while let Some(id) = at.take() {
        let t = c.task_row(&id)?;
        if !seen.insert(t.id.clone()) {
            break;
        }
        let open = matches!(t.intent, TaskIntent::Todo | TaskIntent::Verify);
        if !open || t.archived_at.is_some() {
            out.insert(t.id);
        }
        at = t.parent_id;
    }
    Ok(out)
}

/// The start was overtaken: another run has the task, or the person stopped the task meanwhile.
/// Nothing to tell anyone.
#[must_use]
pub fn overtaken(e: &CaptainError) -> bool {
    run_in_the_way(e).is_some()
        || e.body
            .data
            .as_ref()
            .is_some_and(|d| d.get("haltedBy").is_some())
}

impl Runs {
    // ---- core access -------------------------------------------------------------------------

    pub fn get(&self, r: &str) -> Result<Run, CaptainError> {
        Ok(self.with_activity(self.store.query(|c| c.run_get(r))?.run))
    }

    pub fn record(&self, r: &str) -> Result<RunRecord, CaptainError> {
        self.store.query(|c| c.run_record(r))
    }

    pub fn list(&self, p: &RunListParams) -> Result<RunPage, CaptainError> {
        let mut page = self.store.query(|c| c.run_list(p))?;
        page.items = (page.items.into_iter())
            .map(|r| self.with_activity(r))
            .collect();
        Ok(page)
    }

    pub(super) fn changed(&self, rec: &RunRecord) {
        self.rt.bus.emit(&RunChanged(rec.run.clone()));
    }

    /// What holds a start's task back now; `None` for runs that do not work on it.
    pub(super) fn halted_above(
        &self,
        req: &StartRunRequest,
    ) -> Result<Option<HashSet<String>>, CaptainError> {
        match &req.task_id {
            Some(t) if matches!(req.role, RunRole::Worker | RunRole::Leader) => {
                self.store.query(|c| halted(c, t)).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// `halted`: what [`Self::halted_above`] said when the start began. The person may cancel or
    /// pause the task while its worktree is made; there is no row yet for that to stop.
    pub(super) fn create(
        &self,
        p: &CreateRunParams,
        actor: &str,
        halted_before: Option<&HashSet<String>>,
    ) -> Result<RunRecord, CaptainError> {
        let rec = self
            .store
            .command_as(actor, |c, ctx| {
                // Under the lock that adds the row. Every start made its worktree before it got
                // here, so an earlier check let starts 0.15 s apart all through (exploratory test
                // N5, 12/22). A trial variant has a worktree of its own.
                if let (Some(task), None) = (&p.task_id, &p.trial) {
                    c.check_role_free(task, p.role, false)?;
                }
                if let (Some(before), Some(task)) = (halted_before, &p.task_id)
                    && let Some(id) = halted(c, task)?.difference(before).next()
                {
                    return Err(conflict(format!(
                        "task {id} was finished or paused while its run was starting"
                    ))
                    .with_data(json!({ "haltedBy": id })));
                }
                c.run_create(ctx, p)
            })?
            .run;
        // Not one the daemon starts itself, in place of a worker whose session is gone: the check of
        // what that worker handed over goes on.
        let asked = actor != "system" && p.resumed_from.is_none();
        if p.role == RunRole::Worker && p.trial.is_none() && asked {
            self.back_to_work(p.task_id.as_deref());
        }
        self.changed(&rec);
        Ok(rec)
    }

    /// A new worker on a task that waits for its check: there is work to do again, and that work is
    /// what gets checked. Left at verify, handing it over would change nothing, so nobody checked it
    /// and the task stood still (exploratory test, 12/23). A resumed worker only carries on.
    fn back_to_work(&self, task_id: Option<&str>) {
        let Some(id) = task_id else { return };
        let moved = self.store.query(|c| c.task_row(id)).and_then(|task| {
            if task.intent != TaskIntent::Verify {
                return Ok(());
            }
            let p = UpdateParams {
                id: task.id,
                expect_version: task.version,
                patch: TaskPatch {
                    intent: Some(TaskIntent::Todo),
                    ..TaskPatch::default()
                },
            };
            self.store
                .command_as("system", |c, ctx| c.task_update(ctx, &p))
                .map(|_| ())
        });
        if let Err(e) = moved {
            tracing::warn!(task = id, error = %e, "could not set the task back to todo");
        }
    }

    /// A legal transition, or `None` when the table forbids it (a late hook must not move a run
    /// back).
    #[allow(clippy::option_option)]
    pub(super) fn transition(
        &self,
        id: &str,
        to: RunState,
        confidence: Confidence,
        signal: &str,
        exit_code: Option<Option<i64>>,
    ) -> Option<RunRecord> {
        let p = TransitionParams {
            id: id.to_owned(),
            to,
            confidence,
            signal: Some(signal.to_owned()),
            exit_code,
        };
        match self
            .store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        {
            Ok(r) => {
                self.changed(&r.run);
                Some(r.run)
            }
            Err(e) if e.body.code == ErrorCode::Conflict => None,
            Err(e) => {
                tracing::error!(run_id = id, error = %e, "run transition failed");
                None
            }
        }
    }

    pub(super) fn touch(&self, id: &str, signal: Option<String>, output_at: Option<String>) {
        let p = TouchParams {
            id: id.to_owned(),
            signal,
            output_at,
        };
        // No events: liveness only (the row may not exist yet for output before create returns).
        let _ = self
            .store
            .command_as("system", |c, ctx| c.run_touch(ctx, &p));
    }

    pub(super) fn update(
        &self,
        p: &UpdateRunParams,
        actor: &str,
    ) -> Result<RunRecord, CaptainError> {
        let rec = self
            .store
            .command_as(actor, |c, ctx| c.run_update(ctx, p))?
            .run;
        self.changed(&rec);
        Ok(rec)
    }

    pub(super) fn ask(
        &self,
        run_id: &str,
        task_id: Option<String>,
        kind: AskKind,
        body: String,
        request_id: Option<String>,
    ) {
        self.file_ask(&CreateAskParams {
            reason: None,
            options: Vec::new(),
            body,
            task_id,
            run_id: Some(run_id.to_owned()),
            kind: Some(kind),
            route_to: None,
            request_id,
        });
    }

    /// A card about `run` that the daemon finds again by its reason. `options`: answers it offers
    /// as buttons.
    pub(super) fn card(
        &self,
        run: &Run,
        kind: AskKind,
        reason: AskReason,
        body: String,
        options: Vec<String>,
    ) {
        self.file_ask(&CreateAskParams {
            reason: Some(reason),
            options,
            body,
            task_id: run.task_id.clone(),
            run_id: Some(run.id.clone()),
            kind: Some(kind),
            route_to: None,
            request_id: None,
        });
    }

    /// The new card's id.
    pub(super) fn file_ask(&self, p: &CreateAskParams) -> Option<String> {
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, p))
            .inspect_err(|e| {
                tracing::error!(run_id = p.run_id.as_deref(), error = %e, "could not file an ask");
            })
            .ok()
            .map(|a| a.ask.id)
    }

    pub(super) fn get_ask(&self, id: &str) -> Option<Ask> {
        self.store.query(|c| c.ask_get(id)).ok().map(|a| a.ask)
    }

    pub(super) fn dismiss(&self, id: &str, reason: &str) {
        let p = DismissParams {
            id: id.to_owned(),
            reason: Some(reason.to_owned()),
        };
        let _ = self
            .store
            .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p));
    }

    fn reroute(&self, from: String, to: String, reason: String) {
        let p = RerouteParams { from, to, reason };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.ask_reroute(ctx, &p))
        {
            tracing::warn!(error = %e, "could not reroute asks");
        }
    }

    /// Asks routed to a leader that ended go to the person, so nothing waits on a dead run (§5.4).
    pub(super) fn reroute_from_leader(&self, run_id: &str) {
        self.reroute(
            format!("leader:{run_id}"),
            "user".into(),
            format!("leader run {run_id} ended"),
        );
    }

    /// A leader resumed after a restart keeps the asks routed to the run it carries on (§7.5).
    pub(super) fn reroute_leader(&self, from: &str, to: &str) {
        self.reroute(
            format!("leader:{from}"),
            format!("leader:{to}"),
            format!("leader run {from} resumed as {to}"),
        );
    }

    // ---- queries -----------------------------------------------------------------------------

    #[must_use]
    pub fn live_count(&self) -> usize {
        self.store
            .query(captain_core::Core::runs_active)
            .map_or(0, |rs| rs.iter().filter(|r| r.run.state.is_live()).count())
    }

    /// A run credential (§10.4): the token must belong to this live run.
    #[must_use]
    pub fn verify_token(&self, run_id: &str, token: &str) -> Option<RunRecord> {
        use subtle::ConstantTimeEq;
        let rec = self.store.query(|c| c.run_by_token(token)).ok()??;
        let same: bool = rec.run_token.as_bytes().ct_eq(token.as_bytes()).into();
        (same && rec.run.id == run_id).then_some(rec)
    }

    /// The run's directory under runs/.
    #[must_use]
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.sup.run_dir(run_id)
    }

    /// `run.screen`: the last lines of a live terminal and whether it is at an empty prompt.
    pub fn screen(&self, r: &str, lines: usize) -> Result<Value, CaptainError> {
        let run = self.get(r)?;
        let (Some((text, cols, rows)), Some(probe)) =
            (self.sup.text(&run.id, lines), self.sup.probe(&run.id))
        else {
            return Err(conflict(format!("run {} has no live terminal", run.id))
                .with_hint("ended runs replay from their log"));
        };
        let at = self.adapter(&run.adapter)?.is_at_input_prompt(&probe);
        Ok(serde_json::json!({ "text": text, "cols": cols, "rows": rows, "atInputPrompt": at }))
    }
}
