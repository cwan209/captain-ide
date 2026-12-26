//! A worker on a subtask (or on a main task after a permission of its was denied, #251) that ends its turn with the task still todo, and nothing of its own
//! waiting on anyone, has stopped without handing the work over. Nobody hears about it: on the Mac
//! mini (12/17) a Haiku worker committed, said "done" and sat idle while the tree waited for good.
//! So the worker is reminded once; if its next turn ends the same way, whoever leads the tree is
//! told (its leader, else the person in Needs you). Once each, also over a daemon restart, so a quiet worker can't loop.
//! A worker that sets its own task blocked is stuck too: its last words go to the same reader at
//! once, or the task sits there with nobody told why (Luke 12/21).
//! On unless `CAPTAIN_WORKER_HANDOVER=0`; off in test mode unless `=1`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use captain_adapters::{AgentEvent, Origin};
use captain_core::domains::asks::DismissParams;
use captain_core::domains::runs::RunListParams;
use captain_core::{
    Ask, AskKind, AskListParams, AskState, CreateAskParams, ReadEventsParams, Run, RunRole,
    RunState, Task, TaskIntent,
};
use captain_protocol::{AskReason, CaptainError};

use super::handover_told::{self, Told, has_open_question};
use super::still_failing;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::policies::typed_input::{BY_MESSAGE, TYPED_MARK};
use crate::domains::tasks::decided::halted_after;
use crate::domains::text::clip;
use crate::own_lock::{self, OwnGuard};
use crate::run_control::{AgentEventMsg, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

/// In the ask about a task its worker set blocked; the desktop app knows the ask by it, and so does
/// [`is_card`] when it has no reason.
const BLOCKED: &str = " set the task blocked: it could not finish it.";
/// In the ask about a worker that stopped twice without handing over.
const QUIET: &str = " ended its turn twice without handing the task over or asking anything.";

/// Added to either when the person had denied the worker something: a second card right after a "no"
/// then says it is the outcome of that "no", not a new problem (Mac mini 12/22).
const DENIED: &str = " The person had denied it a permission.";

/// The card a worker's stop left, for the run that carries on after a restart: it says nothing a
/// restart changes, and the resumed worker, idle again, would not raise it a second time. `None`
/// for any other ask, and for a task that is no longer where the worker left it.
#[must_use]
pub fn carried_over(
    ask: &Ask,
    intent: TaskIntent,
    from: &str,
    to: &str,
) -> Option<(AskReason, String)> {
    let reason = match intent {
        TaskIntent::Blocked => AskReason::WorkerBlocked,
        TaskIntent::Todo => AskReason::WorkerQuiet,
        _ => return None,
    };
    is_card(ask, reason).then(|| (reason, ask.body.replace(&short_id(from), &short_id(to))))
}

fn waits(rest: &[String]) -> String {
    if rest.is_empty() {
        return String::new();
    }
    let names: Vec<String> = rest.iter().map(|t| format!("\"{t}\"")).collect();
    format!(
        " If all that is left needs the rest of {}, end your turn and do not hand over yet: you are told when it is done.",
        names.join(", ")
    )
}

/// Whether `ask` is this module's card for `reason`, also one from before cards had a reason.
fn is_card(ask: &Ask, reason: AskReason) -> bool {
    let said = if reason == AskReason::WorkerBlocked {
        BLOCKED
    } else {
        QUIET
    };
    ask.is_for(reason)
        || (ask.reason.is_none() && ask.author == "system" && ask.body.contains(said))
}

#[derive(Debug, Default)]
struct State {
    /// Reminded or reported by this daemon, should the run directory not take it.
    told: HashMap<String, Told>,
    /// Blocked tasks a leader was told about, by run and task version.
    blocked: HashSet<(String, i64)>,
    sub: Option<Subscription>,
}

#[derive(Debug)]
pub struct WorkerHandover {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    state: Mutex<State>,
}

impl WorkerHandover {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
    }

    fn told(&self, run_id: &str) -> Told {
        let kept = handover_told::read(&self.rt.config.runs_dir.join(run_id));
        kept.max(self.lock().told.get(run_id).copied().unwrap_or_default())
    }

    fn set_told(&self, run_id: &str, told: Told) {
        self.lock().told.insert(run_id.to_owned(), told);
        handover_told::write(&self.rt.config.runs_dir.join(run_id), told);
    }

    /// Whether the person denied one of `run`'s permissions on `task`.
    fn was_denied(&self, task: &str, run: &str) -> Result<bool, CaptainError> {
        let (asks, own) = self.store.query(|c| {
            let asks = c.ask_all(&AskListParams {
                task_id: Some(task.to_owned()),
                ..AskListParams::default()
            })?;
            Ok((asks, c.run_and_before(run)?))
        })?;
        Ok(asks.iter().any(|a| {
            a.kind == AskKind::Permission
                && a.run_id.as_ref().is_some_and(|id| own.contains(id))
                && a.answer.as_deref().is_some_and(|x| x.starts_with("deny"))
        }))
    }

    fn denied_note(&self, task: &str, run: &Run) -> Result<&'static str, CaptainError> {
        Ok(if self.was_denied(task, &run.id)? {
            DENIED
        } else {
            ""
        })
    }

    /// Whether the person is in a conversation with `run`: they typed in its terminal or sent it a
    /// message. An answer to this module's card is no conversation: they told it to carry on and
    /// left, and nobody heard it stop again (exploratory test 12/23).
    fn in_talk(&self, task: &str, run: &str, told: Told) -> Result<bool, CaptainError> {
        let (past, own) = self
            .store
            .query(|c| Ok((c.task_past(task)?, c.run_and_before(run)?)))?;
        let marks = own.iter().map(|id| format!("{TYPED_MARK} worker {id} "));
        let marks: Vec<String> = marks.collect();
        let last = past
            .iter()
            .rev()
            .filter(|i| i.kind == "task.logged")
            .find_map(|i| marks.iter().find_map(|m| i.text.split_once(m.as_str())));
        Ok(last.is_some_and(|(_, how)| told == Told::Nothing || !how.starts_with(BY_MESSAGE)))
    }

    pub async fn on_turn_ended(&self, run_id: &str, last: &str) -> Result<(), CaptainError> {
        let run = self.store.query(|c| c.run_get(run_id))?.run;
        let Some(task_id) = run.task_id.as_deref() else {
            return Ok(());
        };
        if run.role != RunRole::Worker {
            return Ok(());
        }
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        if task.intent == TaskIntent::Blocked && task.archived_at.is_none() {
            return self.on_blocked(&run, &task, last).await;
        }
        // A leader heard of a failed check when it failed.
        let failing = match self.leader_of(&task)? {
            None => self.store.query(|c| still_failing::untold(c, &task.id))?,
            Some(_) => None,
        };
        let mut told = self.told(&run.id);
        if told == Told::Reported && failing.is_none() {
            if !self.card_answered(&run, &task)? {
                return Ok(());
            }
            // Told how to go on, on the card itself: it may stop once more, and that is news.
            told = Told::Reminded;
        }
        if task.intent != TaskIntent::Todo || task.archived_at.is_some() {
            return Ok(());
        }
        // Its subtasks go on; the task is verified once they are done, so it has nothing to hand over.
        if self.store.query(|c| c.open_work_under(&task.id))? {
            return Ok(());
        }
        // A main task's worker the person talks to in its terminal is a conversation: quiet turns
        // are normal there. One nobody spoke to just stopped (desktop dogfood #594: a 直接跑 task
        // sat idle for good), and so did one the person denied something (#251).
        if task.parent_id.is_none()
            && failing.is_none()
            && self.in_talk(&task.id, &run.id, told)?
            && !self.was_denied(&task.id, &run.id)?
        {
            return Ok(());
        }
        // Its question is out (to its leader or the person): waiting is right.
        if self.asked(&run, &task)? {
            return Ok(());
        }
        let rc = self.rt.run_control();
        // The sandbox refused a host: the person is asked on a card, and a reminder now would
        // start a turn that keeps Claude's own prompt from ever being reported (#636).
        if rc.sandbox_prompt(&run.id).await {
            return Ok(());
        }
        // That took seconds. The person may have paused or cancelled the tree meanwhile, which stops
        // its agents: a card would ask about a worker that is gone (exploratory C20, 12/23).
        if self.over(&run, &task)? {
            return Ok(());
        }
        // It began on the first part of others' work, and is told when the rest is there: one that
        // tries the finished whole has nothing to hand over before that.
        let (rest, held) = self.store.query(|c| {
            let held = !c.task_too_early(&task.id)?.is_empty();
            Ok((c.task_rest_to_come(&task.id)?, held))
        })?;
        if (held || told == Told::Reminded && !rest.is_empty()) && failing.is_none() {
            return Ok(());
        }
        if told == Told::Nothing {
            self.set_told(&run.id, Told::Reminded);
            let text = format!(
                "[capi] Your turn ended and \"{}\" is still todo. If the work is done and committed, hand it over: `capi task set {} --intent verify --expect-version {}`. If you are stuck or need a decision, ask: `capi ask create --task-id {} --body \"…\"`. Otherwise carry on.{}",
                task.title,
                task.id,
                task.version,
                task.id,
                waits(&rest)
            );
            rc.send_to_run(&run.id, &text, Origin::System).await?;
            return Ok(());
        }
        self.set_told(&run.id, Told::Reported);
        if let Some(v) = failing {
            let p = still_failing::card(&task, &run, &v, last);
            self.store
                .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
            return Ok(());
        }
        let denied = self.denied_note(task_id, &run)?;
        let body = format!(
            "Worker {} on \"{}\" ({}){QUIET}{denied} Its last words:\n{}\nDecide: verify the task if the work is there (`{}`), tell the worker what is missing (`capi run send {} --text \"…\"`), or stop it.",
            short_id(&run.id),
            task.title,
            short_id(&task.id),
            clip(last.trim(), 800),
            self.verify_command(&task)?,
            short_id(&run.id)
        );
        self.tell(&run, &task, AskReason::WorkerQuiet, body).await
    }

    /// Somebody told `run` how to go on, in its terminal or with a message: the card that asks for
    /// that is over. It stayed while the worker worked on, and hid what the worker said when it
    /// stopped again (exploratory TQ45, 12/23).
    pub(super) fn on_told(&self, run_id: &str) -> Result<(), CaptainError> {
        let run = self.store.query(|c| c.run_get(run_id))?.run;
        let Some(task_id) = run.task_id.filter(|_| run.role == RunRole::Worker) else {
            return Ok(());
        };
        let (mut cards, own) = self.store.query(|c| {
            let cards = c.ask_all(&AskListParams {
                task_id: Some(task_id),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })?;
            Ok((cards, c.run_and_before(run_id)?))
        })?;
        cards.retain(|a| a.run_id.as_ref().is_some_and(|r| own.contains(r)));
        let mut again = false;
        for a in cards {
            let quiet = is_card(&a, AskReason::WorkerQuiet);
            if a.state == AskState::Answered {
                again |= quiet || still_failing::is_card(&a);
            }
            if a.state != AskState::Open || !(quiet || is_card(&a, AskReason::WorkerBlocked)) {
                continue;
            }
            let p = DismissParams {
                id: a.id,
                reason: Some("its worker was told how to go on".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
            again |= quiet;
        }
        if again {
            // Else nobody hears it stop once more.
            self.set_told(run_id, Told::Reminded);
        }
        Ok(())
    }

    /// Whether `run` ended or is about to be stopped, works again (that turn has an end of its own),
    /// or its task moved on, to the person too.
    fn over(&self, run: &Run, task: &Task) -> Result<bool, CaptainError> {
        self.store.query(|c| {
            let now = c.run_get(&run.id)?.run.state;
            Ok(now.is_terminal()
                || (now == RunState::Working && run.state != RunState::Working)
                || c.task_get(&task.id)?.task.task.intent != TaskIntent::Todo
                || still_failing::with_person(c, run, &task.id)?
                || halted_after(c, &task.id, &run.created_at)?)
        })
    }

    /// Whether an ask of `run`'s own is still open on its task.
    fn asked(&self, run: &Run, task: &Task) -> Result<bool, CaptainError> {
        self.store.query(|c| has_open_question(c, run, &task.id))
    }

    /// Whether the last card about `run` standing still was answered, not just put away.
    fn card_answered(&self, run: &Run, task: &Task) -> Result<bool, CaptainError> {
        let asks = self.store.query(|c| {
            c.ask_all(&AskListParams {
                task_id: Some(task.id.clone()),
                ..AskListParams::default()
            })
        })?;
        let ours = |a: &&Ask| {
            a.run_id.as_deref() == Some(run.id.as_str()) && is_card(a, AskReason::WorkerQuiet)
        };
        Ok(asks
            .iter()
            .filter(ours)
            .max_by(|a, b| a.id.cmp(&b.id))
            .is_some_and(|a| a.state == AskState::Answered))
    }

    fn open_asks(&self, task: &Task) -> Result<Vec<Ask>, CaptainError> {
        self.store.query(|c| {
            c.ask_all(&AskListParams {
                task_id: Some(task.id.clone()),
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })
    }

    /// The worker itself set its task blocked (the person's own blocked is a pause, #663, and a
    /// leader's is its decision). Also before a daemon restart: when it stopped again after one,
    /// still blocked, nobody was told (exploratory test 12/23).
    fn blocked_by(&self, run: &Run, task: &Task) -> Result<bool, CaptainError> {
        let (events, own) = self.store.query(|c| {
            let events = c.read_events(&ReadEventsParams {
                limit: Some(10_000),
                entity: Some("task".into()),
                entity_id: Some(task.id.clone()),
                ..ReadEventsParams::default()
            })?;
            Ok((events, c.run_and_before(&run.id)?))
        })?;
        let intent = |e: &captain_core::Event, side: &str| {
            e.payload
                .get(side)
                .and_then(|v| v.get("intent"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        };
        Ok(events
            .iter()
            .rev()
            .find(|e| {
                intent(e, "after").as_deref() == Some("blocked")
                    && intent(e, "before").as_deref() != Some("blocked")
            })
            .and_then(|e| e.actor.strip_prefix("run:"))
            .is_some_and(|by| own.iter().any(|id| id == by)))
    }

    async fn on_blocked(&self, run: &Run, task: &Task, last: &str) -> Result<(), CaptainError> {
        if !self.blocked_by(run, task)? || self.asked(run, task)? {
            return Ok(());
        }
        let open = self.open_asks(task)?;
        if open.iter().any(|a| is_card(a, AskReason::WorkerBlocked)) {
            return Ok(());
        }
        // A leader is told once each time the task is blocked: two agents could otherwise answer
        // each other for good. The person hears every reply that leaves it blocked.
        if self.leader_of(task)?.is_some()
            && !self.lock().blocked.insert((run.id.clone(), task.version))
        {
            return Ok(());
        }
        let denied = self.denied_note(&task.id, run)?;
        let body = format!(
            "Worker {} on \"{}\" ({}){BLOCKED}{denied} Its last words:\n{}\nDecide: tell the worker how to go on (`capi run send {} --text \"…\"`), verify the task if this is enough (`{}`), or stop it.",
            short_id(&run.id),
            task.title,
            short_id(&task.id),
            clip(last.trim(), 800),
            short_id(&run.id),
            self.verify_command(task)?,
        );
        self.tell(run, task, AskReason::WorkerBlocked, body).await
    }

    /// What starts a check for whoever [`Self::tell`] tells. A person who sets `verify` starts
    /// none (`verify/service/reworded.rs`), and the task stood still for good (real Claude, 12/23);
    /// an agent may not call `task verify`, and its handing over does start one.
    fn verify_command(&self, task: &Task) -> Result<String, CaptainError> {
        Ok(if self.leader_of(task)?.is_some() {
            format!(
                "capi task set {} --intent verify --expect-version {}",
                task.id, task.version
            )
        } else {
            format!("capi task verify {}", task.id)
        })
    }

    /// The live leader of the task's tree.
    fn leader_of(&self, task: &Task) -> Result<Option<Run>, CaptainError> {
        let (root, leaders) = self.store.query(|c| {
            let mut root = task.clone();
            while let Some(p) = root.parent_id.clone() {
                root = c.task_get(&p)?.task.task;
            }
            let leaders: Vec<_> = c
                .run_list(&RunListParams {
                    task_id: Some(root.id.clone()),
                    limit: Some(200),
                    ..RunListParams::default()
                })?
                .items
                .into_iter()
                .filter(|r| r.role == RunRole::Leader && r.state.is_live())
                .collect();
            Ok((root, leaders))
        })?;
        // The recorded leader, else one started by hand that the scheduler hasn't adopted yet.
        Ok(leaders
            .iter()
            .find(|r| root.leader_run_id.as_deref() == Some(r.id.as_str()))
            .or_else(|| leaders.first())
            .cloned())
    }

    /// Whoever leads the tree hears it: its leader, else the person in Needs you.
    async fn tell(
        &self,
        run: &Run,
        task: &Task,
        reason: AskReason,
        body: String,
    ) -> Result<(), CaptainError> {
        let rc = self.rt.run_control();
        if let Some(l) = self.leader_of(task)? {
            rc.send_to_run(&l.id, &format!("[capi] {body}"), Origin::System)
                .await?;
            return Ok(());
        }
        let p = CreateAskParams {
            goes_on_with: None,
            reason: Some(reason),
            options: Vec::new(),
            body,
            task_id: Some(task.id.clone()),
            run_id: Some(run.id.clone()),
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }
}

impl Domain for WorkerHandover {
    fn name(&self) -> &'static str {
        "worker-handover"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        if self.rt.config.flag("CAPTAIN_WORKER_HANDOVER") {
            let me = Arc::clone(&self);
            let sub = self.rt.bus.on(move |m: &AgentEventMsg| {
                if let AgentEvent::UserInput { origin, .. } = &m.event
                    && *origin != Some(Origin::System)
                    && let Err(err) = me.on_told(&m.run_id)
                {
                    tracing::warn!(run = m.run_id, error = %err, "could not close the card of a worker that goes on");
                }
                let AgentEvent::TurnEnded {
                    last_message,
                    background_work: false,
                } = &m.event
                else {
                    return;
                };
                let me = Arc::clone(&me);
                let run_id = m.run_id.clone();
                let last = last_message.clone().unwrap_or_default();
                tokio::spawn(async move {
                    if let Err(err) = me.on_turn_ended(&run_id, &last).await {
                        tracing::warn!(run = run_id, error = %err, "could not check a worker turn for a handover");
                    }
                });
            });
            self.lock().sub = Some(sub);
        }
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.lock().sub = None;
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests;
