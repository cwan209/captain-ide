//! The reply style check (§12) as a turn-end handler: reads only neutral agent events, reminds and
//! never blocks, never asks the person. Also in safe mode: the person can still talk to Captain.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use captain_adapters::{AgentEvent, Origin};
use captain_core::domains::tasks::LogParams;
use captain_core::{Run, RunRole};
use captain_protocol::CaptainError;
use tokio::sync::mpsc;

use super::reply_style::{self, REMINDER_MARK, ReplyStyleSettings, Violation};
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::workspace_config;
use crate::run_control::AgentEventMsg;
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug, Default)]
struct RunState {
    last_reminded_ms: Option<i64>,
    /// The running turn answers a reminder: its reply is not checked, so reminders never loop.
    answering_reminder: bool,
}

#[derive(Debug)]
enum Seen {
    Ended,
    Input(String),
    Turn(String),
}

#[derive(Debug, Default)]
struct State {
    runs: HashMap<String, RunState>,
    sub: Option<Subscription>,
}

#[derive(Debug)]
pub struct ReplyStylePolicy {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    state: Mutex<State>,
}

/// The settings from config.json, read at each turn so a change applies without a restart. A bad
/// section was already dropped (and logged) by the loader, so the defaults apply then.
#[must_use]
pub fn settings(rt: &Runtime) -> ReplyStyleSettings {
    let cfg = workspace_config::load(&rt.config.home).reply_style;
    reply_style::resolve(cfg.as_ref(), rt.config.test)
        .or_else(|_| reply_style::resolve(None, rt.config.test))
        .unwrap_or_else(|_| ReplyStyleSettings {
            enabled: false,
            roles: Vec::new(),
            cooldown_ms: 0,
            rules: reply_style::ReplyStyleRules {
                language: None,
                max_chars: None,
                forbid: Vec::new(),
            },
        })
}

/// The language the check holds Captain to, for Captain's system prompt from the start.
#[must_use]
pub fn captain_reply_language(rt: &Runtime) -> Option<reply_style::Language> {
    let s = settings(rt);
    if s.enabled && s.roles.iter().any(|r| r == "captain") {
        s.rules.language
    } else {
        None
    }
}

impl ReplyStylePolicy {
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

    async fn on_event(&self, run_id: &str, seen: Seen) {
        let reply = match seen {
            Seen::Ended => {
                self.lock().runs.remove(run_id);
                return;
            }
            Seen::Input(text) => {
                if text.contains(REMINDER_MARK) {
                    self.lock()
                        .runs
                        .entry(run_id.to_owned())
                        .or_default()
                        .answering_reminder = true;
                }
                return;
            }
            Seen::Turn(reply) => reply,
        };
        if let Some(s) = self.lock().runs.get_mut(run_id)
            && s.answering_reminder
        {
            s.answering_reminder = false;
            return;
        }
        if reply.trim().is_empty() {
            return;
        }
        let settings = settings(&self.rt);
        if !settings.enabled {
            return;
        }
        let Ok(run) = self.store.query(|c| c.run_get(run_id)).map(|r| r.run) else {
            return;
        };
        if !settings.roles.iter().any(|r| r == run.role.as_str()) {
            return;
        }
        let violations = reply_style::check(&reply, &settings.rules);
        if violations.is_empty() {
            return;
        }
        let now = self.rt.clock.now_ms();
        let remind = {
            let mut st = self.lock();
            let s = st.runs.entry(run.id.clone()).or_default();
            let remind = s
                .last_reminded_ms
                .is_none_or(|last| now - last >= settings.cooldown_ms);
            if remind {
                s.last_reminded_ms = Some(now);
            }
            remind
        };
        let rules: Vec<&str> = violations.iter().map(|v| v.rule.as_str()).collect();
        tracing::info!(run = run.id, role = run.role.as_str(), rules = ?rules, reminded = remind, "reply style not followed");
        self.record(&run, &rules, remind);
        if remind {
            self.remind(&run, &violations).await;
        }
    }

    /// Visible beside the run's work; Captain's dock row is enough for Captain.
    fn record(&self, run: &Run, rules: &[&str], reminded: bool) {
        let Some(task_id) = run.task_id.as_deref() else {
            return;
        };
        let p = LogParams {
            id: task_id.to_owned(),
            kind: "note".into(),
            text: format!(
                "reply style ({} {}): {}{}",
                run.role.as_str(),
                run.id,
                rules.join(", "),
                if reminded { "; reminded" } else { "" }
            ),
        };
        if let Err(err) = self
            .store
            .command_as("system", |c, ctx| c.task_log(ctx, &p))
        {
            tracing::warn!(task = task_id, error = %err, "could not note a reply style finding");
        }
    }

    /// Captain gets a note under the person's next message, never a turn that could swallow one.
    async fn remind(&self, run: &Run, violations: &[Violation]) {
        let rc = self.rt.run_control();
        if run.role == RunRole::Captain {
            rc.style_note_captain(&run.id, &reply_style::note_text(violations));
            return;
        }
        let text = reply_style::reminder_text(violations);
        if let Err(err) = rc.send_to_run(&run.id, &text, Origin::System).await {
            tracing::warn!(run = run.id, error = %err, "reply style reminder not delivered");
        }
    }
}

impl Domain for ReplyStylePolicy {
    fn name(&self) -> &'static str {
        "policies"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        // One worker in event order: a reminder's input must be seen before that turn ends.
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, Seen)>();
        let sub = self.rt.bus.on(move |m: &AgentEventMsg| {
            let seen = match &m.event {
                AgentEvent::SessionEnded { .. } => Seen::Ended,
                AgentEvent::UserInput { text, .. } => Seen::Input(text.clone()),
                AgentEvent::TurnEnded { last_message, .. } => {
                    Seen::Turn(last_message.clone().unwrap_or_default())
                }
                _ => return,
            };
            let _ = tx.send((m.run_id.clone(), seen));
        });
        let me = Arc::clone(&self);
        tokio::spawn(async move {
            while let Some((run_id, seen)) = rx.recv().await {
                me.on_event(&run_id, seen).await;
            }
        });
        self.lock().sub = Some(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        let mut st = self.lock();
        // Dropping the subscription drops the sender, which ends the worker.
        st.sub = None;
        st.runs.clear();
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Harness, RunCall, settle};
    use serde_json::json;

    const ENGLISH: &str = "I have finished the change and pushed the branch for review now.";

    async fn setup() -> (Harness, String) {
        let h = Harness::new(true).await;
        std::fs::create_dir_all(&h.rt.config.home).unwrap();
        std::fs::write(
            h.rt.config.home.join("config.json"),
            json!({"replyStyle": {"enabled": true, "roles": ["captain", "worker"], "language": "zh"}}).to_string(),
        )
        .unwrap();
        let t = h
            .ok("task.create", json!({"title": "t", "brief": "b"}))
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        (h, t)
    }

    async fn event(h: &Harness, run: &str, event: AgentEvent) {
        h.rt.bus.emit(&AgentEventMsg {
            run_id: run.to_owned(),
            ts: h.rt.clock.now_iso(),
            event,
        });
        settle().await;
    }

    async fn turn(h: &Harness, run: &str, text: &str) {
        event(
            h,
            run,
            AgentEvent::TurnEnded {
                last_message: Some(text.to_owned()),
                background_work: false,
            },
        )
        .await;
    }

    fn sent(h: &Harness) -> Vec<RunCall> {
        h.runs
            .calls()
            .into_iter()
            .filter(|c| {
                matches!(
                    c,
                    RunCall::Send(..) | RunCall::Notify(_) | RunCall::StyleNote(_)
                )
            })
            .collect()
    }

    fn notes(h: &Harness, task: &str) -> Vec<String> {
        h.store
            .query(|c| {
                c.task_history(&captain_core::domains::tasks::HistoryParams {
                    id: task.to_owned(),
                    limit: Some(100),
                    cursor: None,
                })
            })
            .unwrap()
            .items
            .into_iter()
            .map(|i| i.text)
            .filter(|t| t.contains("reply style"))
            .collect()
    }

    #[tokio::test]
    async fn a_worker_is_reminded_once_per_cooldown_and_the_task_notes_it() {
        let (h, t) = setup().await;
        let run = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        turn(
            &h,
            &run,
            "好的，我已经完成了这个改动，并且推送了分支等待审阅。",
        )
        .await;
        assert!(sent(&h).is_empty());

        turn(&h, &run, ENGLISH).await;
        let calls = sent(&h);
        assert_eq!(calls.len(), 1);
        let RunCall::Send(to, text) = &calls[0] else {
            panic!("{calls:?}")
        };
        assert_eq!(to, &run);
        assert!(text.contains(REMINDER_MARK), "{text}");

        // Within the cooldown: noted, not reminded again.
        turn(&h, &run, ENGLISH).await;
        assert_eq!(sent(&h).len(), 1);
        let n = notes(&h, &t);
        assert_eq!(n.len(), 2, "{n:?}");
        assert!(n.iter().any(|x| x.ends_with("language; reminded")), "{n:?}");
        assert!(n.iter().any(|x| x.ends_with("language")), "{n:?}");

        h.rt.clock.advance(11 * 60_000);
        turn(&h, &run, ENGLISH).await;
        assert_eq!(sent(&h).len(), 2);
    }

    #[tokio::test]
    async fn the_turn_answering_a_reminder_is_not_checked() {
        let (h, t) = setup().await;
        let run = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        event(
            &h,
            &run,
            AgentEvent::UserInput {
                text: format!("{REMINDER_MARK} to the person: …"),
                msg_id: None,
                mid_turn: false,
                origin: Some(Origin::System),
            },
        )
        .await;
        turn(&h, &run, ENGLISH).await;
        assert!(sent(&h).is_empty());
        assert!(notes(&h, &t).is_empty());
        // The next turn is checked again.
        turn(&h, &run, ENGLISH).await;
        assert_eq!(sent(&h).len(), 1);
    }

    #[tokio::test]
    async fn captain_gets_a_note_instead_of_a_turn_and_other_roles_are_left_alone() {
        let (h, t) = setup().await;
        let captain = h.agent(RunRole::Captain, None).run.unwrap().id;
        turn(&h, &captain, ENGLISH).await;
        let calls = sent(&h);
        assert!(
            matches!(&calls[..], [RunCall::StyleNote(text)] if !text.contains(REMINDER_MARK)),
            "{calls:?}"
        );
        let leader = h.agent(RunRole::Leader, Some(&t)).run.unwrap().id;
        turn(&h, &leader, ENGLISH).await;
        assert_eq!(sent(&h).len(), 1);
    }

    #[tokio::test]
    async fn off_in_test_mode_unless_configured() {
        let h = Harness::new(true).await;
        let t = h
            .ok("task.create", json!({"title": "t", "brief": "b"}))
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let run = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        turn(&h, &run, ENGLISH).await;
        assert!(sent(&h).is_empty());
        assert_eq!(captain_reply_language(&h.rt), None);
    }
}
