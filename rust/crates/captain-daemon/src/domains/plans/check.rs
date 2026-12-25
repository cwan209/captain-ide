//! plan.check (#109): when Luke splits a task by hand, a headless reviewer reads the split and
//! leaves its findings as comments on the nodes they concern. It never changes the tree, and the
//! person never sees a finding (Luke 12/24): the tree's leader deals with them, whoever ran the check
//! and whoever split the tree (`deliver.rs`).
//!
//! The checker calls `capi plan finding` once per problem and `capi plan checked` at the end. A
//! turn that ends without `checked` is run once more, fresh, as a verifier's is; findings it
//! already left stay.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use captain_adapters::{PermissionMode, RunPolicy};
use captain_core::domains::tasks::{LogParams, TaskTreeParams};
use captain_core::{
    AddCommentParams, CommentField, Run, RunPurpose, RunRole, RunState, TaskDep, TaskNode,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

mod deliver;
mod restart;

pub use super::check_text::checker_brief;
use super::check_text::with_what_was_asked;
use super::check_text::{checked_quote, count, open_findings, retry_note};
use super::is_live_node;
use super::reshape::{RESHAPE_LABEL, ReshapeInput, what};
use super::reviews::{FiledUnsubmitted, PlanReviews, SubmitParams};
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::git::Worktrees;
use crate::domains::git::worktrees::TaskPlace;
use crate::domains::tasks::input::check_model;
use crate::domains::verify::in_flight::InFlightFile;
use crate::domains::verify::{plan_checker_model, verifier_model};
use crate::own_lock::{self, OwnGuard};
use crate::run_control::{RunChanged, StartRunRequest, StopOptions, git_writes, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

/// A plan checker reads the split and the code it is about; it writes nothing but its findings
/// (#109: "never edits the tree"). Like a leader, its directory and git are read-only, so its Bash
/// can explore (ls, git log, grep) but not change anything; nothing it runs waits for a person. It
/// is started with the verifier role (the same read-only reviewer, judging a plan, not a diff) and
/// purpose `plan_check`, so nothing shows it as an acceptance check.
#[must_use]
pub fn checker_policy() -> RunPolicy {
    RunPolicy {
        allowed_tools: Some(["Bash", "Read", "Grep", "Glob"].map(String::from).to_vec()),
        deny_rules: Some(git_writes()),
        permission_mode: Some(PermissionMode::DontAsk),
        read_only_cwd: Some(true),
        no_user_mcp: Some(true),
        ..RunPolicy::default()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckParams {
    pub id: String,
    pub model: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FindingParams {
    pub task_id: String,
    pub kind: String,
    #[serde(default)]
    pub field: Option<CommentField>,
    pub quote: Option<String>,
    pub body: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckedParams {
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub task_id: String,
    pub run_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counted {
    pub task_id: String,
    pub findings: u32,
}

/// An open finding left by an earlier check.
#[derive(Debug, Clone)]
pub struct EarlierFinding {
    pub task_id: String,
    pub kind: String,
    pub body: String,
}

#[derive(Debug, Clone)]
struct Check {
    task_id: String,
    run_id: String,
    /// The checked task and every live node below it: the only nodes findings may point at.
    nodes: HashSet<String>,
    findings: u32,
    /// Who asked: an agent hears the result, also when another one deals with the findings.
    requester: String,
    model: String,
    brief: String,
    retried: bool,
    /// `plan checked` ran: the result is recorded, but the run keeps its turn until it goes idle.
    /// Stopping it at once lost the turn's cost (the result event never came, Mac mini 12/17) and
    /// refused the findings it still sent after `checked` in the same command.
    done: bool,
    /// A reshape check (tree optimizer, shadow mode): suggestions for a tree that is running,
    /// recorded on its nodes and told to nobody.
    reshape: bool,
}

#[derive(Debug, Default)]
struct State {
    by_run: HashMap<String, Check>,
    /// Trees already checked on submit. Once per tree: Haiku Captain fixed the findings,
    /// resubmitted, got a fresh check with new findings, and looped eight times (~$0.5) on the Mac
    /// mini (#194). In memory on purpose: after a daemon restart one more check is cheap, and an
    /// explicit `capi plan check` (or K in the TUI) still runs any time. With the person's
    /// send-backs counted then: a resubmit after the person sent it back is checked again (their
    /// note can change the plan as much as a first draft, Mac mini 12/21).
    checked_on_submit: HashMap<String, u32>,
    /// Checks being started: a second check of the same tree is refused while the first starts.
    starting: HashSet<String>,
    /// Leaders that were given findings, and whether they have worked since (`deliver.rs`).
    handling: HashMap<String, bool>,
    subs: Vec<Subscription>,
}

#[derive(Debug)]
pub struct PlanCheck {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    reviews: Arc<PlanReviews>,
    on_submit: bool,
    state: Mutex<State>,
    /// Checks not finished yet, for the next daemon (`restart.rs`).
    saved: InFlightFile,
}

impl PlanCheck {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        worktrees: Arc<Worktrees>,
        reviews: Arc<PlanReviews>,
    ) -> Arc<Self> {
        let on_submit = rt.config.flag("CAPTAIN_PLAN_CHECK_ON_SUBMIT");
        let saved = InFlightFile::named(&rt.config.home, "plan-check-in-flight.json");
        Arc::new(Self {
            rt,
            store,
            worktrees,
            reviews,
            on_submit,
            state: Mutex::new(State::default()),
            saved,
        })
    }

    fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
    }

    pub async fn check(
        self: &Arc<Self>,
        id: &str,
        model: Option<String>,
        actor: &str,
    ) -> Result<Started, CaptainError> {
        self.check_as(id, model, actor, None).await
    }

    /// A plan check, or with `reshape` a reshape check of a running tree.
    pub async fn check_as(
        self: &Arc<Self>,
        id: &str,
        model: Option<String>,
        actor: &str,
        reshape: Option<&ReshapeInput>,
    ) -> Result<Started, CaptainError> {
        let (task, live, deps, parent, prose, earlier) = self.store.query(|c| {
            let task = c.task_get(id)?.task;
            if !is_live_node(&task) {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("task {} is archived or cancelled", short_id(&task.task.id)),
                ));
            }
            let tree = c.task_tree(&TaskTreeParams {
                root_id: Some(task.task.id.clone()),
                ..TaskTreeParams::default()
            })?;
            let live: Vec<TaskNode> = tree.nodes.into_iter().filter(is_live_node).collect();
            if live.len() < 2 {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("task {} has no subtasks to check", short_id(&task.task.id)),
                )
                .with_hint("split it first (capi task new … --parent), then check the split"));
            }
            let parent = match &task.task.parent_id {
                Some(p) => Some(c.task_get(p)?.task),
                None => None,
            };
            let prose = c
                .plan_get(&task.task.id)?
                .plan
                .map(|p| p.prose)
                .unwrap_or_default();
            let earlier = open_findings(c, &task.task.id)?;
            Ok((task, live, tree.deps, parent, prose, earlier))
        })?;
        let ids: HashSet<String> = live.iter().map(|n| n.task.id.clone()).collect();
        {
            let mut st = self.lock();
            let busy = st
                .by_run
                .values()
                .map(|c| {
                    (
                        c.task_id.clone(),
                        c.run_id.clone(),
                        c.nodes.contains(&task.task.id),
                    )
                })
                .chain(
                    st.starting
                        .iter()
                        .map(|t| (t.clone(), String::new(), false)),
                )
                .find(|(t, _, covers)| *covers || ids.contains(t));
            if let Some((t, run, _)) = busy {
                let running = if run.is_empty() {
                    "starting".to_owned()
                } else {
                    short_id(&run)
                };
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "a plan check of {} is already running ({running})",
                        short_id(&t)
                    ),
                )
                .with_hint("wait for it: its findings go to the leader of the tree"));
            }
            st.starting.insert(task.task.id.clone());
        }
        let started = self
            .start_check(
                &task,
                &live,
                &deps,
                parent.as_ref(),
                &prose,
                &earlier,
                model,
                actor,
                reshape,
            )
            .await;
        self.lock().starting.remove(&task.task.id);
        let (run, check) = started?;
        let used = check.model.clone();
        self.follow(check);
        self.note(
            &task.task.id,
            &format!(
                "{} started ({used}, run {})",
                what(reshape.is_some()),
                short_id(&run.id)
            ),
        );
        self.heard_late(&run.id);
        Ok(Started {
            task_id: task.task.id,
            run_id: run.id,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_check(
        &self,
        task: &TaskNode,
        live: &[TaskNode],
        deps: &[TaskDep],
        parent: Option<&TaskNode>,
        prose: &str,
        earlier: &[EarlierFinding],
        model: Option<String>,
        actor: &str,
        reshape: Option<&ReshapeInput>,
    ) -> Result<(Run, Check), CaptainError> {
        let place = self.worktrees.place(&task.task.id).await?;
        let plain = matches!(place, TaskPlace::Plain { .. });
        // Suggestions for a running tree (reshape) come often and stop nobody: the cheap model does.
        let default = if reshape.is_some() {
            verifier_model
        } else {
            plan_checker_model
        };
        let used = model.unwrap_or_else(|| default(&self.rt.config));
        let brief = if let Some(r) = reshape {
            r.brief(&task.task.id, live, deps, plain, earlier, prose)
        } else {
            let said = self.reviews.sent_back_with(&task.task.id)?;
            let brief = checker_brief(&task.task.id, live, deps, parent, plain, earlier, prose);
            with_what_was_asked(brief, &said)
        };
        let mut req = StartRunRequest::new(
            &task.task.id,
            RunRole::Verifier,
            brief.clone(),
            used.clone(),
        );
        req.purpose = Some(RunPurpose::PlanCheck);
        req.cwd = Some(place.path().to_owned());
        req.policy = Some(checker_policy());
        let run = self.rt.run_control().start_run(req, actor).await?;
        let check = Check {
            task_id: task.task.id.clone(),
            run_id: run.id.clone(),
            nodes: live.iter().map(|n| n.task.id.clone()).collect(),
            findings: 0,
            requester: actor.to_owned(),
            model: used,
            brief,
            retried: false,
            done: false,
            reshape: reshape.is_some(),
        };
        Ok((run, check))
    }

    /// After a planner submits a plan for review: check it once, so that it hears the findings and
    /// can fix the plan before the person gets to it
    /// (Mac mini 12/17: Haiku Captain wrote "first the backend, then the page" and added no
    /// dependency). A check already running on that tree is enough, and so is one earlier submit
    /// check of it; a failure to start is logged, never the submit's problem.
    pub async fn after_submit(self: &Arc<Self>, root_id: &str, actor: &str) {
        if !self.on_submit || actor == "user" {
            return;
        }
        let sent_back = self.reviews.sent_backs(root_id);
        {
            let mut st = self.lock();
            if st
                .checked_on_submit
                .get(root_id)
                .is_some_and(|seen| *seen >= sent_back)
                || st.by_run.values().any(|c| c.nodes.contains(root_id))
            {
                return;
            }
            st.checked_on_submit.insert(root_id.to_owned(), sent_back);
        }
        if let Err(err) = self.check(root_id, None, actor).await {
            tracing::warn!(task = root_id, error = %err, "could not check a submitted plan");
            // Only a daemon log line before: the person reviewing it could not tell that no check
            // ran (a leader that kept a small task whole, Mac mini 12/21).
            self.note(
                root_id,
                &format!("plan submitted without a plan check: {}", err.body.message),
            );
        }
    }

    /// plan.finding by the checker itself.
    pub fn finding(&self, run_id: &str, p: FindingParams) -> Result<Counted, CaptainError> {
        let (check_task, nodes, reshape) = {
            let st = self.lock();
            let check = check_of(&st, run_id)?;
            (check.task_id.clone(), check.nodes.clone(), check.reshape)
        };
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task;
        let id = task.task.id.clone();
        if !nodes.contains(&id) {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!(
                    "task {} is not part of the split you are checking",
                    short_id(&id)
                ),
            )
            .with_hint(format!(
                "point at {} or a task below it",
                short_id(&check_task)
            )));
        }
        let field = p.field.unwrap_or(CommentField::Node);
        let quote = match field {
            CommentField::Node => None,
            f => Some(checked_quote(&task, f, p.quote.as_deref())?),
        };
        let cp = AddCommentParams {
            task_id: id.clone(),
            field,
            quote,
            prefix: None,
            suffix: None,
            spot: None,
            body: p.body,
            label: Some(if reshape {
                format!("{RESHAPE_LABEL}:{}", p.kind)
            } else {
                p.kind
            }),
        };
        // A #161 comment thread authored by the checker run: not routed to agents (only the
        // user's are).
        self.store
            .command_as(&format!("run:{run_id}"), |c, ctx| c.comment_add(ctx, &cp))?;
        let mut st = self.lock();
        let findings = st.by_run.get_mut(run_id).map_or(0, |c| {
            c.findings += 1;
            c.findings
        });
        Ok(Counted {
            task_id: id,
            findings,
        })
    }

    /// plan.checked by the checker itself: the check is over.
    pub fn checked(self: &Arc<Self>, run_id: &str, summary: &str) -> Result<Counted, CaptainError> {
        let check = {
            let mut st = self.lock();
            let check = st.by_run.get_mut(run_id).ok_or_else(not_a_checker)?;
            if check.done {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    "this plan check already has its summary",
                ));
            }
            check.done = true;
            check.clone()
        };
        self.finish(
            &check,
            &format!(
                "{} done: {}. {summary}",
                what(check.reshape),
                count(check.findings)
            ),
        );
        Ok(Counted {
            task_id: check.task_id,
            findings: check.findings,
        })
    }

    fn follow(&self, check: Check) {
        self.save(&check);
        self.lock().by_run.insert(check.run_id.clone(), check);
    }

    /// A checker that ended before it was known as one: nobody acted on its end, and the check
    /// stayed "already running" (12/23).
    fn heard_late(self: &Arc<Self>, run_id: &str) {
        if let Ok(now) = self.store.query(|c| c.run_get(run_id)) {
            self.on_run_changed(&now.run);
        }
    }

    fn on_run_changed(self: &Arc<Self>, run: &Run) {
        // A headless checker goes idle after its one turn; without `checked` by then it never
        // will.
        if run.state != RunState::Idle && !run.state.is_terminal() {
            return;
        }
        // The daemon is stopping and takes the checker with it: the next one starts it again.
        if self.rt.shutdown.is_cancelled() {
            return;
        }
        let Some(check) = self.lock().by_run.remove(&run.id) else {
            return;
        };
        let me = Arc::clone(self);
        let run = run.clone();
        tokio::spawn(async move {
            if let Err(err) = me.after_turn(check, run).await {
                tracing::error!(error = %err, "plan check could not finish");
            }
        });
    }

    async fn after_turn(self: &Arc<Self>, check: Check, run: Run) -> Result<(), CaptainError> {
        self.stop_quietly(&run.id).await;
        if check.done {
            return Ok(());
        }
        if !check.retried {
            tracing::warn!(
                task = check.task_id,
                "plan checker ended without `plan checked`; starting it again"
            );
            let mut req = StartRunRequest::new(
                &check.task_id,
                RunRole::Verifier,
                format!(
                    "{}\n\n{}",
                    check.brief,
                    retry_note(check.findings, &check.task_id)
                ),
                check.model.clone(),
            );
            req.purpose = Some(RunPurpose::PlanCheck);
            req.cwd = Some(run.cwd.clone());
            req.policy = Some(checker_policy());
            let started = self.rt.run_control().start_run(req, "system").await;
            let again = started.inspect_err(|_| self.saved.forget(&check.task_id))?;
            let check = Check {
                run_id: again.id.clone(),
                retried: true,
                ..check
            };
            self.follow(check);
            self.heard_late(&again.id);
            return Ok(());
        }
        self.finish(
            &check,
            &format!(
                "plan check stopped without a summary (run {}): {} left on the nodes",
                short_id(&run.id),
                count(check.findings)
            ),
        );
        Ok(())
    }

    fn note(&self, task_id: &str, text: &str) {
        let p = LogParams {
            id: task_id.to_owned(),
            kind: "note".into(),
            text: text.to_owned(),
        };
        if let Err(err) = self
            .store
            .command_as("system", |c, ctx| c.task_log(ctx, &p))
        {
            tracing::warn!(task = task_id, error = %err, "could not log on the checked task");
        }
    }

    async fn stop_quietly(&self, run_id: &str) {
        let live = self
            .store
            .query(|c| c.run_get(run_id))
            .map(|r| r.run.state.is_live());
        match live {
            Ok(true) => {
                let opts = StopOptions {
                    finished: true,
                    ..StopOptions::default()
                };
                if let Err(err) = self.rt.run_control().stop_run(run_id, opts).await {
                    tracing::warn!(run = run_id, error = %err, "could not stop a plan checker");
                }
            }
            Ok(false) => {}
            Err(err) => tracing::warn!(run = run_id, error = %err, "could not stop a plan checker"),
        }
    }
}

fn not_a_checker() -> CaptainError {
    CaptainError::new(
        ErrorCode::Forbidden,
        "plan.finding and plan.checked are for a running plan check",
    )
    .with_hint("only the checker that `capi plan check` started records findings")
}

fn check_of<'a>(st: &'a State, run_id: &str) -> Result<&'a Check, CaptainError> {
    st.by_run.get(run_id).ok_or_else(not_a_checker)
}

impl Domain for PlanCheck {
    fn name(&self) -> &'static str {
        "plan-check"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("plan.submit", move |p: SubmitParams, call: Call| {
            let me = Arc::clone(&me);
            async move {
                if call.opts.dry_run {
                    return Err(CaptainError::new(
                        ErrorCode::Validation,
                        "plan.submit has no dry run",
                    ));
                }
                let ask = me.reviews.submit(&call, &p)?;
                if let Some(root) = ask.task_id.clone() {
                    let actor = call.caller.actor.clone();
                    let me = Arc::clone(&me);
                    tokio::spawn(async move { me.after_submit(&root, &actor).await });
                }
                Ok(serde_json::json!({ "ask": ask }))
            }
        })?;
        let me = Arc::clone(&self);
        reg.method("plan.check", move |p: CheckParams, call: Call| {
            let me = Arc::clone(&me);
            async move {
                if call.opts.dry_run {
                    return Err(CaptainError::new(
                        ErrorCode::Validation,
                        "plan.check has no dry run: it starts a reviewer",
                    ));
                }
                p.model.as_deref().map_or(Ok(()), check_model)?;
                me.check(&p.id, p.model, &call.caller.actor).await
            }
        })?;
        let me = Arc::clone(&self);
        reg.sync("plan.finding", move |p: FindingParams, call: &Call| {
            let run = call.caller.run.as_ref().ok_or_else(|| {
                CaptainError::new(ErrorCode::Forbidden, "plan.finding is for plan checkers")
            })?;
            me.finding(&run.id, p)
        })?;
        let me = Arc::clone(&self);
        reg.sync("plan.checked", move |p: CheckedParams, call: &Call| {
            let run = call.caller.run.as_ref().ok_or_else(|| {
                CaptainError::new(ErrorCode::Forbidden, "plan.checked is for plan checkers")
            })?;
            me.checked(&run.id, &p.summary)
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let sub = self.rt.bus.on(move |RunChanged(run): &RunChanged| {
            me.on_run_changed(run);
            me.on_leader_turn(run);
        });
        let me = Arc::clone(&self);
        let filed = self.rt.bus.on(move |f: &FiledUnsubmitted| {
            let (me, f) = (Arc::clone(&me), f.clone());
            tokio::spawn(async move { me.after_submit(&f.root_id, &f.planner).await });
        });
        self.lock().subs = vec![sub, filed];
        let pending = self.saved.load();
        if !pending.is_empty() {
            tokio::spawn(Arc::clone(&self).check_again(pending));
        }
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.lock().subs.clear();
        Box::pin(async {})
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
