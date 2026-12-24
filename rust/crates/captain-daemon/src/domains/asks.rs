//! Needs-you use cases (§5.4): who an ask goes to, and telling the agents involved. A worker's
//! question goes to the live leader of its tree; a leader that can't answer hands it to the user.
//! Answers go back to the asking run as a message, because the agent is waiting for them.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use captain_adapters::Origin;
use captain_adapters::marks::OUTSIDE_SANDBOX;
use captain_core::domains::asks::{
    AnswerParams, DecideParams, Decision, DismissParams, RouteParams, Scope,
};
use captain_core::{
    Ask, AskKind, AskListParams, AskState, CreateAskParams, Run, RunRole, RunState,
};
use captain_protocol::{CaptainError, ErrorCode, Role};
use serde::Deserialize;

use crate::bus::Subscription;
use crate::caller::Caller;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::events::Committed;
use crate::run_control::short_id;
use crate::runtime::Runtime;
use crate::store::Store;

/// A failure as a sentence for a card, with what fixes it: the hint is all that says how.
pub(crate) fn with_fix(e: &CaptainError) -> String {
    let hint = e.body.hint.as_deref();
    let hint = hint.map_or_else(String::new, |h| {
        format!(" Fix: {}.", h.trim_end_matches('.'))
    });
    format!("{}.{hint}", e.body.message.trim_end_matches('.'))
}

mod route;

#[derive(Debug)]
pub struct Asks {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    sub: Mutex<Option<Subscription>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateParams {
    pub body: String,
    pub task_id: Option<String>,
    pub route_to: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreesParams {
    pub route_to: Option<String>,
}

impl Asks {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            sub: Mutex::new(None),
        })
    }

    /// The leader nearest above a task: a live leader run on the task itself or an ancestor.
    pub fn leader_for(&self, task_id: &str) -> Result<Option<Run>, CaptainError> {
        self.store.query(|c| {
            let leaders: Vec<_> = c
                .runs_active()?
                .into_iter()
                .filter(|r| r.run.role == RunRole::Leader && r.run.state.is_live())
                .collect();
            if leaders.is_empty() {
                return Ok(None);
            }
            let mut seen = HashSet::new();
            let mut cur = Some(task_id.to_owned());
            while let Some(id) = cur {
                if !seen.insert(id.clone()) {
                    break;
                }
                if let Some(here) = leaders
                    .iter()
                    .find(|r| r.run.task_id.as_deref() == Some(id.as_str()))
                {
                    return Ok(Some(c.run_get(&here.run.id)?.run));
                }
                cur = c.task_row(&id)?.parent_id;
            }
            Ok(None)
        })
    }

    /// Who answers for a task: its live leader, else the person.
    pub fn route_for(&self, task_id: &str) -> Result<String, CaptainError> {
        Ok(self
            .leader_for(task_id)?
            .map_or_else(|| "user".to_owned(), |l| format!("leader:{}", l.id)))
    }

    /// Default route for an ask the caller did not route: workers and verifiers ask their leader.
    pub fn default_route(
        &self,
        caller: &Caller,
        task_id: Option<&str>,
    ) -> Result<String, CaptainError> {
        let Some(run) = &caller.run else {
            return Ok("user".into());
        };
        if !matches!(caller.kind, Role::Worker | Role::Verifier) {
            return Ok("user".into());
        }
        match task_id.or(run.task_id.as_deref()) {
            None => Ok("user".into()),
            Some(t) => self.route_for(t),
        }
    }

    pub fn create(&self, call: &Call, p: CreateParams) -> Result<Ask, CaptainError> {
        let run_task = call.caller.run.as_ref().and_then(|r| r.task_id.clone());
        let task_id = p.task_id.or(run_task);
        // Archiving a task closes its cards; a new one would wait where nobody looks.
        if let Some(t) = &task_id
            && self.store.query(|c| c.task_row(t))?.archived_at.is_some()
        {
            return Err(
                CaptainError::new(ErrorCode::Conflict, format!("task {t} is archived"))
                    .with_hint("restore it first"),
            );
        }
        let route_to = match p.route_to {
            Some(r) => self.reachable(&call.caller, task_id.as_deref(), r)?,
            None => self.default_route(&call.caller, task_id.as_deref())?,
        };
        // The person already has the sandbox's own card for this host (#636): a second card
        // asking to allow it in a prompt they cannot see only doubles it.
        if let Some(run) = call.caller.run.as_ref()
            && let Some(host) = self
                .store
                .query(|c| c.ask_open_of_run(&run.id))?
                .iter()
                .filter_map(super::runs::service::network_host)
                .find(|h| p.body.contains(h.as_str()))
        {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!("The person already has a card asking whether you may reach {host}."),
            )
            .with_hint("Do not ask about it or wait for it: end your turn. Claude asks on its sandbox prompt then, and the card answers it."));
        }
        // Which trial a variant's question comes from (§21.2): the task alone does not say.
        let body = match call.caller.run.as_ref().and_then(|r| r.trial_id.as_deref()) {
            Some(trial) => format!("[trial {}] {}", short_id(trial), p.body),
            None => p.body,
        };
        let cp = CreateAskParams {
            reason: None,
            body,
            task_id,
            run_id: call.caller.run.as_ref().map(|r| r.id.clone()),
            kind: None,
            route_to: Some(route_to),
            options: p.options,
            request_id: None,
        };
        Ok(self
            .store
            .command(call, |c, ctx| c.ask_create(ctx, &cp))?
            .ask)
    }

    pub fn answer(&self, call: &Call, p: &AnswerParams) -> Result<Ask, CaptainError> {
        // The daemon's own permission asks act only on Allow: an answer in words (允许) was
        // recorded and then read as a deny (#413).
        let before = self.store.query(|c| c.ask_get(&p.id))?.ask;
        if before.state == AskState::Open
            && (super::repo_asks::parse(&before).is_some()
                || super::new_repo::remote::parse(&before).is_some()
                || super::runs::service::network_host(&before).is_some())
        {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!("{} is a permission: allow or deny it", short_id(&before.id)),
            )
            .with_hint(format!(
                "capi ask decide {} --decision allow (or deny)",
                short_id(&before.id)
            )));
        }
        if before.state == AskState::Open
            && before.kind == AskKind::Permission
            && call.caller.actor != "user"
        {
            return Ok(self.store.command(call, |c, ctx| c.ask_advise(ctx, p))?.ask);
        }
        super::verify::service::answers::only_the_person_accepts(&before, p, &call.caller.actor)?;
        let for_model =
            before.state == AskState::Open && super::runs::service::asks_for_model(&before);
        if for_model {
            // The answer becomes the task's model as it is, so a sentence would only fail again.
            super::tasks::input::check_model(p.text.trim())?;
        }
        let ask = self
            .store
            .command(call, |c, ctx| c.ask_answer_recording(ctx, p))?
            .ask;
        if for_model {
            if !call.opts.dry_run
                && let Some(run) = ask.run_id.clone()
            {
                self.start_on_model(run, p.text.trim().to_owned(), call.caller.actor.clone());
            }
            return Ok(ask);
        }
        // A plan review's answer is a send back: plan reviews tell Captain, with what to do next.
        // Captain hears answers to its own asks from the Captain service, which starts it when it
        // is off (`captain/service/answers.rs`).
        // Accepting a failed check finishes the task (verify/service/answers.rs): its worker has
        // nothing left to do, and hearing the words would start it again.
        let accepted =
            call.caller.actor == "user" && super::verify::service::answers::accepts(&ask, &p.text);
        if !call.opts.dry_run
            && ask.kind != AskKind::PlanReview
            && ask.author != "captain"
            && !accepted
        {
            let target = ask.run_id.clone();
            // The person's answer reaches the agent as the person's own words (#132); a leader's
            // or Captain's stays relayed, so it can't grant what only the person can.
            if call.caller.actor == "user" && ask.kind == AskKind::Stuck {
                // Answering "Claude is not trusted here" means "go again" (#342).
                self.start_or_tell(
                    target,
                    format!("Answer to your question {}:\n{}", short_id(&ask.id), p.text),
                );
            } else if call.caller.actor == "user" {
                self.tell_run(
                    target,
                    format!("Answer to your question {}:\n{}", short_id(&ask.id), p.text),
                    Origin::User,
                );
            } else {
                self.tell_run(
                    target,
                    format!(
                        "[Captain] Answer to your question {} from {}:\n{}",
                        short_id(&ask.id),
                        call.caller.actor,
                        p.text
                    ),
                    Origin::Agent,
                );
            }
        }
        Ok(ask)
    }

    pub fn decide(&self, call: &Call, p: &DecideParams) -> Result<Ask, CaptainError> {
        let ask = self.store.query(|c| c.ask_get(&p.id))?.ask;
        if ask.kind == AskKind::Permission
            && ask.state == AskState::Open
            && !self.rt.run_control().is_awaiting_approval(&ask.id)
            // The daemon's own repo asks wait on no run: their domains apply the answer.
            && super::repo_asks::parse(&ask).is_none()
            && super::new_repo::remote::parse(&ask).is_none()
            && super::runs::service::network_host(&ask).is_none()
        {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!(
                    "the agent is no longer waiting for a decision on {}",
                    short_id(&ask.id)
                ),
            )
            .with_hint("answer the dialog in the run's terminal (take it over), or stop the run"));
        }
        if p.scope == Some(Scope::Task)
            && !(p.decision == Decision::Allow
                && ask.task_id.is_some()
                && ask.body.starts_with(OUTSIDE_SANDBOX))
        {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                "scope task is only for allowing a command outside the sandbox, on a task",
            )
            .with_hint("decide it without --scope"));
        }
        let decided = self.store.command(call, |c, ctx| c.ask_decide(ctx, p))?.ask;
        if !call.opts.dry_run && super::runs::service::network_host(&decided).is_some() {
            let (rt, ask) = (Arc::clone(&self.rt), decided.clone());
            tokio::spawn(async move { rt.run_control().network_decided(&ask).await });
        }
        Ok(decided)
    }

    /// Closing a permission the agent waits on is a no: closed without one, the agent would wait
    /// on with no card left to answer.
    pub fn dismiss(&self, call: &Call, p: &DismissParams) -> Result<Ask, CaptainError> {
        let ask = self.store.query(|c| c.ask_get(&p.id))?.ask;
        if ask.kind == AskKind::Permission && ask.state == AskState::Open {
            if self.rt.run_control().is_awaiting_approval(&ask.id)
                || super::runs::service::network_host(&ask).is_some()
            {
                let deny = DecideParams {
                    id: ask.id,
                    decision: Decision::Deny,
                    message: p.reason.clone(),
                    scope: None,
                };
                return self.decide(call, &deny);
            }
            let run = ask
                .run_id
                .as_ref()
                .map(|r| self.store.query(|c| c.run_get(r)));
            if let Some(r) = run.transpose()?
                && r.run.state == RunState::WaitingPermission
            {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "the agent still waits in its terminal for an answer to {}",
                        short_id(&ask.id)
                    ),
                )
                .with_hint(
                    "answer the dialog in the run's terminal (take it over), or stop the run",
                ));
            }
        }
        Ok(self
            .store
            .command(call, |c, ctx| c.ask_dismiss(ctx, p))?
            .ask)
    }

    fn captain_run(&self) -> Result<Option<String>, CaptainError> {
        Ok(self
            .store
            .query(captain_core::Core::runs_active)?
            .into_iter()
            .find(|r| r.run.role == RunRole::Captain)
            .map(|r| r.run.id))
    }

    /// An agent an ask is routed to learns about it now, instead of polling the inbox.
    fn notify_route(&self, ask: &Ask) -> Result<(), CaptainError> {
        let target = if let Some(run) = ask.route_to.strip_prefix("leader:") {
            Some(run.to_owned())
        } else if ask.route_to == "captain" {
            self.captain_run()?
        } else {
            None
        };
        let from = ask
            .run_id
            .as_ref()
            .map_or_else(|| ask.author.clone(), |r| format!("run {}", short_id(r)));
        let task = ask
            .task_id
            .as_ref()
            .map_or_else(String::new, |t| format!(" on task {}", short_id(t)));
        let id = short_id(&ask.id);
        let (what, how) = if ask.kind == AskKind::Permission {
            (
                "Permission request",
                "Only the person can allow or deny it. Say what you advise and why, and it goes back to them",
            )
        } else {
            ("Question", "Answer")
        };
        self.tell_run(
            target,
            [
                format!("[Captain] {what} {id} for you from {from}{task}:"),
                ask.body.clone(),
                String::new(),
                format!("{how}: capi ask answer {id} --text \"...\""),
                format!("Can't answer it: capi ask route {id} --route-to user"),
            ]
            .join("\n"),
            Origin::System,
        );
        Ok(())
    }

    /// A run held at the trust check starts again; any other run hears the person's answer.
    fn start_or_tell(&self, run_id: Option<String>, text: String) {
        let Some(run_id) = run_id else { return };
        let up = self.carrying_on(&run_id);
        let rt = Arc::clone(&self.rt);
        tokio::spawn(async move {
            let rc = rt.run_control();
            if rc.start_again_after_trust(&run_id).await {
                return;
            }
            let run_id = up.unwrap_or(run_id);
            // An ended run has nobody to tell; that is not worth a warning.
            if let Err(e) = rc.send_to_run(&run_id, &text, Origin::User).await
                && e.body.code != ErrorCode::Conflict
            {
                tracing::warn!(run_id, error = %e, "could not tell a run about an ask");
            }
        });
    }

    /// The model named on the card of a run whose model Claude refused. A failure gets a card of
    /// its own: the one just answered is closed.
    fn start_on_model(&self, run_id: String, model: String, actor: String) {
        let rt = Arc::clone(&self.rt);
        let store = Arc::clone(&self.store);
        tokio::spawn(async move {
            let Err(e) = rt.run_control().model_chosen(&run_id, &model, &actor).await else {
                return;
            };
            tracing::warn!(run_id, error = %e, "could not start a run on another model");
            let task_id = store
                .query(|c| c.run_get(&run_id))
                .ok()
                .and_then(|r| r.run.task_id);
            let cp = CreateAskParams {
                body: super::runs::service::not_started_on(&model, &e.body.message),
                task_id,
                kind: Some(AskKind::Stuck),
                route_to: Some("user".into()),
                ..CreateAskParams::default()
            };
            if let Err(e) = store.command_as("system", |c, ctx| c.ask_create(ctx, &cp)) {
                tracing::error!(error = %e, "could not file an ask");
            }
        });
    }

    fn carrying_on(&self, run_id: &str) -> Option<String> {
        let up = self.store.query(|c| c.run_carrying_on(run_id)).ok()?;
        up.map(|r| r.id)
    }

    /// The run may have been resumed as a new one since (a daemon restart): that one waits for
    /// the message now, and the old row would take it nowhere.
    fn tell_run(&self, run_id: Option<String>, text: String, origin: Origin) {
        let Some(run_id) = run_id.and_then(|r| self.carrying_on(&r)) else {
            return;
        };
        let rt = Arc::clone(&self.rt);
        tokio::spawn(async move {
            if let Err(e) = rt.run_control().send_to_run(&run_id, &text, origin).await {
                tracing::warn!(run_id, error = %e, "could not tell a run about an ask");
            }
        });
    }

    /// Bus listener: runs under the store lock, so it only picks the ask ids and hands them to a
    /// task that reads them once the lock is free.
    fn on_committed(self: &Arc<Self>, batch: &Committed) {
        let ids: Vec<String> = batch
            .0
            .iter()
            .filter(|e| {
                e.entity == "ask"
                    && matches!(
                        e.json.get("type").and_then(|v| v.as_str()),
                        Some("ask.created" | "ask.routed")
                    )
            })
            .map(|e| e.entity_id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            for id in ids {
                let Ok(got) = me.store.query(|c| c.ask_get(&id)) else {
                    continue;
                };
                if got.ask.state == AskState::Open
                    && let Err(err) = me.notify_route(&got.ask)
                {
                    tracing::warn!(ask = got.ask.id, error = %err, "could not route an ask");
                }
            }
        });
    }
}

impl Domain for Asks {
    fn name(&self) -> &'static str {
        "asks"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.sync("ask.create", move |p: CreateParams, call: &Call| {
            Ok(serde_json::json!({ "ask": me.create(call, p)? }))
        })?;
        let me = Arc::clone(&self);
        reg.sync("ask.list", move |p: AskListParams, _: &Call| {
            me.store.query(|c| c.ask_list(&p))
        })?;
        let me = Arc::clone(&self);
        reg.sync("ask.trees", move |p: TreesParams, _: &Call| {
            me.store.query(|c| c.ask_trees(p.route_to.as_deref()))
        })?;
        let me = Arc::clone(&self);
        reg.sync("ask.answer", move |p: AnswerParams, call: &Call| {
            Ok(serde_json::json!({ "ask": me.answer(call, &p)? }))
        })?;
        let me = Arc::clone(&self);
        reg.sync("ask.decide", move |p: DecideParams, call: &Call| {
            Ok(serde_json::json!({ "ask": me.decide(call, &p)? }))
        })?;
        let me = Arc::clone(&self);
        reg.sync("ask.route", move |mut p: RouteParams, call: &Call| {
            let task = me.store.query(|c| c.ask_get(&p.id))?.ask.task_id;
            p.route_to = me.reachable(&call.caller, task.as_deref(), p.route_to)?;
            me.store.command(call, |c, ctx| c.ask_route(ctx, &p))
        })?;
        let me = Arc::clone(&self);
        reg.sync("ask.dismiss", move |p: DismissParams, call: &Call| {
            Ok(serde_json::json!({ "ask": me.dismiss(call, &p)? }))
        })
    }

    /// Tell the agent an ask is routed to, whoever made or moved the ask. The daemon's own domains
    /// write asks straight to core (`verify_fail`, merge problems), so hooking only ask.create and
    /// ask.route left them unseen (Mac mini 12/17, PR #159).
    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let sub = self.rt.bus.on(move |b: &Committed| me.on_committed(b));
        *self.sub.lock().unwrap_or_else(PoisonError::into_inner) = Some(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.sub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::caller::CallerRun;
    use crate::testkit::{FakeRuns, RunCall, call, create, live_run, runtime, settle, store};

    #[tokio::test]
    async fn worker_question_goes_to_the_nearest_live_leader_and_is_delivered() {
        let rt = runtime();
        let st = store(&rt);
        let runs = FakeRuns::new(&st);
        rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
        let asks = Asks::new(Arc::clone(&rt), Arc::clone(&st));
        Arc::clone(&asks).start().await.unwrap();
        let root = create(&st, json!({"title": "root"}));
        let mid = create(&st, json!({"title": "mid", "parentId": root.id}));
        let leaf = create(&st, json!({"title": "leaf", "parentId": mid.id}));
        let leader = live_run(&st, Some(&root.id), RunRole::Leader);
        let worker = live_run(&st, Some(&leaf.id), RunRole::Worker);
        assert_eq!(
            asks.route_for(&leaf.id).unwrap(),
            format!("leader:{}", leader.id)
        );
        let caller = Caller {
            token: None,
            actor: format!("run:{}", worker.id),
            kind: Role::Worker,
            run: Some(CallerRun {
                id: worker.id.clone(),
                role: Role::Worker,
                task_id: Some(leaf.id.clone()),
                trial_id: None,
            }),
        };
        let ask = asks
            .create(
                &call(&rt, caller),
                CreateParams {
                    options: Vec::new(),
                    body: "which API?".into(),
                    task_id: None,
                    route_to: None,
                },
            )
            .unwrap();
        assert_eq!(ask.route_to, format!("leader:{}", leader.id));
        assert_eq!(ask.task_id.as_deref(), Some(leaf.id.as_str()));
        settle().await;
        let sent = runs.calls();
        assert!(
            matches!(&sent[..], [RunCall::Send(to, text)] if *to == leader.id && text.contains("which API?") && text.contains("capi ask answer")),
            "{sent:?}"
        );
        // The person answers: the worker hears it as the person's words.
        asks.answer(
            &call(&rt, Caller::user()),
            &AnswerParams {
                id: ask.id.clone(),
                text: "REST".into(),
            },
        )
        .unwrap();
        settle().await;
        let sent = runs.calls();
        assert!(
            matches!(sent.last(), Some(RunCall::Send(to, text)) if *to == worker.id && text.starts_with("Answer to your question")),
            "{sent:?}"
        );
    }

    #[tokio::test]
    async fn an_agents_answer_to_a_permission_is_advice_for_the_person() {
        let rt = runtime();
        let st = store(&rt);
        let runs = FakeRuns::new(&st);
        rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
        let asks = Asks::new(Arc::clone(&rt), Arc::clone(&st));
        let root = create(&st, json!({"title": "root"}));
        let leader = live_run(&st, Some(&root.id), RunRole::Leader);
        let p = CreateAskParams {
            body: "Bash: make deploy".into(),
            task_id: Some(root.id.clone()),
            kind: Some(AskKind::Permission),
            route_to: Some(format!("leader:{}", leader.id)),
            ..CreateAskParams::default()
        };
        let id = st
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
            .unwrap()
            .ask
            .id;
        let caller = Caller {
            token: None,
            actor: format!("run:{}", leader.id),
            kind: Role::Leader,
            run: Some(CallerRun {
                id: leader.id.clone(),
                role: Role::Leader,
                task_id: Some(root.id.clone()),
                trial_id: None,
            }),
        };
        let text = "allow".to_owned();
        let ask = asks
            .answer(&call(&rt, caller), &AnswerParams { id, text })
            .unwrap();
        assert_eq!((ask.state, ask.answer), (AskState::Open, None));
        assert_eq!(ask.route_to, "user");
        assert!(ask.body.starts_with("Bash: make deploy\n"), "{}", ask.body);
        assert!(ask.body.ends_with(":\nallow"), "{}", ask.body);
    }

    #[tokio::test]
    async fn daemon_written_asks_are_delivered_too() {
        // PR #159: a verify_fail routed to a leader by the daemon itself reached nobody.
        let rt = runtime();
        let st = store(&rt);
        let runs = FakeRuns::new(&st);
        rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
        let asks = Asks::new(Arc::clone(&rt), Arc::clone(&st));
        Arc::clone(&asks).start().await.unwrap();
        let root = create(&st, json!({"title": "root"}));
        let leader = live_run(&st, Some(&root.id), RunRole::Leader);
        let p = CreateAskParams {
            reason: None,
            options: Vec::new(),
            body: "verify failed".into(),
            task_id: Some(root.id.clone()),
            run_id: None,
            kind: Some(AskKind::VerifyFail),
            route_to: Some(format!("leader:{}", leader.id)),
            request_id: None,
        };
        st.command_as("system", |c, ctx| c.ask_create(ctx, &p))
            .unwrap();
        settle().await;
        assert!(matches!(&runs.calls()[..], [RunCall::Send(to, _)] if *to == leader.id));
        // No leader: the person.
        let other = create(&st, json!({"title": "other"}));
        assert_eq!(asks.route_for(&other.id).unwrap(), "user");
    }
}
