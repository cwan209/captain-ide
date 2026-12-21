//! A worker on a subtask (or on a main task after a permission of its was denied, #251) that ends its turn with the task still todo, and nothing of its own
//! waiting on anyone, has stopped without handing the work over. Nobody hears about it: on the Mac
//! mini (12/17) a Haiku worker committed, said "done" and sat idle while the tree waited for good.
//! So the worker is reminded once; if its next turn ends the same way, whoever leads the tree is
//! told (its leader, else the person in Needs you). Once per run each, so a quiet worker can't loop.
//! On unless `CAPTAIN_WORKER_HANDOVER=0`; off in test mode unless `=1`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use captain_adapters::{AgentEvent, Origin};
use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::HistoryParams;
use captain_core::{AskKind, AskListParams, AskState, CreateAskParams, RunRole, TaskIntent};
use captain_protocol::CaptainError;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::policies::typed_input::TYPED_MARK;
use crate::domains::text::clip;
use crate::run_control::{AgentEventMsg, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug, Default)]
struct State {
    reminded: HashSet<String>,
    reported: HashSet<String>,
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

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the person denied one of `run`'s permissions on `task`.
    fn was_denied(&self, task: &str, run: &str) -> Result<bool, CaptainError> {
        let asks = self.store.query(|c| {
            c.ask_list(&AskListParams {
                task_id: Some(task.to_owned()),
                limit: Some(200),
                ..AskListParams::default()
            })
        })?;
        Ok(asks.items.iter().any(|a| {
            a.kind == AskKind::Permission
                && a.run_id.as_deref() == Some(run)
                && a.answer.as_deref().is_some_and(|x| x.starts_with("deny"))
        }))
    }

    /// Whether the person said something to `run` (typed in its terminal or sent it a message).
    fn person_spoke(&self, task: &str, run: &str) -> Result<bool, CaptainError> {
        let mark = format!("{TYPED_MARK} worker {run} ");
        let history = self.store.query(|c| {
            c.task_history(&HistoryParams {
                id: task.to_owned(),
                limit: Some(500),
                cursor: None,
            })
        })?;
        Ok(history
            .items
            .iter()
            .any(|i| i.kind == "task.logged" && i.text.contains(&mark)))
    }

    pub async fn on_turn_ended(&self, run_id: &str, last: &str) -> Result<(), CaptainError> {
        let run = self.store.query(|c| c.run_get(run_id))?.run;
        let Some(task_id) = run.task_id.as_deref() else {
            return Ok(());
        };
        if run.role != RunRole::Worker || self.lock().reported.contains(&run.id) {
            return Ok(());
        }
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        if task.intent != TaskIntent::Todo || task.archived_at.is_some() {
            return Ok(());
        }
        // A main task's worker the person talks to in its terminal is a conversation: quiet turns
        // are normal there. One nobody spoke to just stopped (desktop dogfood #594: a 直接跑 task
        // sat idle for good), and so did one the person denied something (#251).
        if task.parent_id.is_none()
            && self.person_spoke(&task.id, &run.id)?
            && !self.was_denied(&task.id, &run.id)?
        {
            return Ok(());
        }
        // Its question is out (to its leader or the person): waiting is right.
        let author = format!("run:{}", run.id);
        let waiting = self
            .store
            .query(|c| {
                c.ask_list(&AskListParams {
                    task_id: Some(task.id.clone()),
                    state: Some(AskState::Open),
                    limit: Some(200),
                    ..AskListParams::default()
                })
            })?
            .items
            .iter()
            .any(|a| a.author == author);
        if waiting {
            return Ok(());
        }
        let rc = self.rt.run_control();
        // The sandbox refused a host: the person is asked on a card, and a reminder now would
        // start a turn that keeps Claude's own prompt from ever being reported (#636).
        if rc.sandbox_prompt(&run.id).await {
            return Ok(());
        }
        if self.lock().reminded.insert(run.id.clone()) {
            let text = format!(
                "[captain] Your turn ended and \"{}\" is still todo. If the work is done and committed, hand it over: `capi task set {} --intent verify --expect-version {}`. If you are stuck or need a decision, ask: `capi ask create --task-id {} --body \"…\"`. Otherwise carry on.",
                task.title, task.id, task.version, task.id
            );
            rc.send_to_run(&run.id, &text, Origin::System).await?;
            return Ok(());
        }
        self.lock().reported.insert(run.id.clone());
        let body = format!(
            "Worker {} on \"{}\" ({}) ended its turn twice without handing the task over or asking anything. Its last words:\n{}\nDecide: set the task to verify if the work is there (`capi task set {} --intent verify`), tell the worker what is missing (`capi run send {} --text \"…\"`), or stop it.",
            short_id(&run.id),
            task.title,
            short_id(&task.id),
            clip(last.trim(), 800),
            task.id,
            short_id(&run.id)
        );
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
        let leader = leaders
            .iter()
            .find(|r| root.leader_run_id.as_deref() == Some(r.id.as_str()))
            .or_else(|| leaders.first());
        if let Some(l) = leader {
            rc.send_to_run(&l.id, &format!("[captain] {body}"), Origin::System)
                .await?;
            return Ok(());
        }
        let p = CreateAskParams {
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
