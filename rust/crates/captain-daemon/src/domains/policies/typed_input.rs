//! What the person says straight to an agent goes on its task as a note, so its leader and
//! verifier hear it too (dogfood #302): before, only that one agent did; the leader relayed the
//! verifier's "add the second example" that the person had just told the worker to drop, the
//! worker refused the leader, and the leader asked the person what they had said.
//!
//! Two ways in: lines the person submits in a taken-over terminal (the supervisor rebuilds them
//! from their keys, so the note is written at Enter, #343, and never for a prompt the daemon typed
//! itself, #344), and messages they send with `capi run send` / the TUI message box.

use std::sync::{Arc, Mutex};

use captain_core::domains::tasks::LogParams;
use captain_core::{Run, RunRole, TaskIntent};
use captain_protocol::CaptainError;
use tokio::sync::mpsc;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::verify::Verify;
use crate::own_lock::{self, OwnGuard};
use crate::run_control::PersonTyped;
use crate::runtime::Runtime;
use crate::store::Store;

/// Starts every such note, so the verify brief and the leader can pick them out of the history.
pub const TYPED_MARK: &str = "the person typed in the terminal of";

/// How the words came, in such a note, when the person sent them instead of typing them there.
pub const BY_MESSAGE: &str = "(message)";

/// Starts the note of a message Captain sent to a task that was reopened: the person's request, in
/// Captain's words.
pub const RELAY_MARK: &str = "Quoll passed on a request to";

const MAX_CHARS: usize = 2_000;

#[derive(Debug, Default)]
struct State {
    sub: Option<Subscription>,
}

#[derive(Debug)]
pub struct TypedInputNotes {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    verify: Arc<Verify>,
    state: Mutex<State>,
}

impl TypedInputNotes {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, verify: Arc<Verify>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            verify,
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
    }

    /// Such a message is only answered: it asks nothing of the work.
    fn about_finished(&self, run: &Run) -> bool {
        run.task_id.as_deref().is_some_and(|id| {
            self.store.query(|c| c.task_get(id)).is_ok_and(|t| {
                matches!(t.task.task.intent, TaskIntent::Done | TaskIntent::Cancelled)
            })
        })
    }

    fn on_typed(&self, m: &PersonTyped) {
        if !m.sent && !worth_noting(&m.text) {
            return;
        }
        let Ok(run) = self.store.query(|c| c.run_get(&m.run_id)).map(|r| r.run) else {
            return;
        };
        let how = if !m.sent {
            "take-over"
        } else if self.about_finished(&run) {
            "question about the finished task"
        } else {
            "message"
        };
        if !(m.sent && only_goes_on(&m.text)) {
            note_person_words(&self.store, &run, &m.text, how);
        }
        // A check of its work goes on, but is not acted on before the worker has answered.
        if let (RunRole::Worker, Some(task)) = (run.role, run.task_id.as_deref()) {
            self.verify.person_spoke_to_worker(task);
        }
    }
}

/// A permission dialog's answer ("1", "y") or a slash command is not something said about the
/// work.
fn worth_noting(text: &str) -> bool {
    let t = text.trim();
    t.chars().filter(|c| !c.is_whitespace()).count() >= 2
        && !t.chars().all(|c| c.is_ascii_digit())
        && !t.starts_with('/')
}

/// A message "Go on", as the button on a stopped agent sends it, asks nothing new of the work: the
/// task's page listed it as a requirement, and its verifier was given it as one (exploratory round
/// 124, 12/25).
fn only_goes_on(text: &str) -> bool {
    let words = text.to_lowercase();
    let words = words.trim_matches(|c: char| !c.is_alphanumeric());
    matches!(
        words,
        "接着做"
            | "接着"
            | "继续"
            | "继续做"
            | "继续吧"
            | "go on"
            | "continue"
            | "please continue"
            | "carry on"
            | "keep going"
            | "resume"
    )
}

/// Logs what the person said to `run` on its task. Captain's terminal is its chat with the
/// person, already the conversation.
pub fn note_person_words(store: &Store, run: &Run, text: &str, how: &str) {
    let text = text.trim();
    let Some(task_id) = run.task_id.as_deref() else {
        return;
    };
    if text.is_empty() || run.role == RunRole::Captain {
        return;
    }
    let mark = format!("{TYPED_MARK} {} {} ({how})", run.role.as_str(), run.id);
    log_words(store, "user", task_id, &mark, text);
}

/// Logs a request Captain sent to a reopened task: the verifier never saw it, and passed the old
/// work.
pub fn note_relayed_request(store: &Store, run: &Run, text: &str) {
    if let Some(task_id) = run.task_id.as_deref() {
        let mark = format!("{RELAY_MARK} {} {}", run.role.as_str(), run.id);
        log_words(store, "system", task_id, &mark, text.trim());
    }
}

fn log_words(store: &Store, actor: &str, task_id: &str, mark: &str, text: &str) {
    let mut said: String = text.chars().take(MAX_CHARS).collect();
    if said.len() < text.len() {
        said.push('…');
    }
    let p = LogParams {
        id: task_id.to_owned(),
        kind: "note".into(),
        text: format!("{mark}: {said}"),
    };
    if let Err(err) = store.command_as(actor, |c, ctx| c.task_log(ctx, &p)) {
        tracing::warn!(task = task_id, error = %err, "could not note what was said");
    }
}

impl Domain for TypedInputNotes {
    fn name(&self) -> &'static str {
        "typed-input-notes"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        // Off the supervisor's input path: a note is a database write.
        let (tx, mut rx) = mpsc::unbounded_channel::<PersonTyped>();
        let sub = self.rt.bus.on(move |m: &PersonTyped| {
            let _ = tx.send(m.clone());
        });
        let me = Arc::clone(&self);
        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                me.on_typed(&m);
            }
        });
        self.lock().sub = Some(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.lock().sub = None;
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Harness, RunCall, settle};
    use captain_core::domains::tasks::HistoryParams;
    use serde_json::json;

    async fn setup(role: RunRole) -> (Harness, String, Run) {
        let h = Harness::new(true).await;
        let t = h
            .ok("task.create", json!({"title": "t", "brief": "b"}))
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let id = h.agent(role, Some(&t)).run.unwrap().id;
        let run = h.store.query(|c| c.run_get(&id)).unwrap().run;
        (h, t, run)
    }

    async fn typed(h: &Harness, run: &str, text: &str) {
        h.rt.bus.emit(&PersonTyped {
            run_id: run.to_owned(),
            text: text.to_owned(),
            sent: false,
        });
        settle().await;
    }

    fn notes(h: &Harness, task: &str) -> Vec<String> {
        h.store
            .query(|c| {
                c.task_history(&HistoryParams {
                    id: task.to_owned(),
                    limit: Some(100),
                    cursor: None,
                })
            })
            .unwrap()
            .items
            .into_iter()
            .filter(|i| i.kind == "task.logged")
            .map(|i| i.text)
            .collect()
    }

    #[tokio::test]
    async fn a_line_the_person_typed_goes_on_the_task_at_once() {
        let (h, t, run) = setup(RunRole::Worker).await;
        typed(&h, &run.id, "docs: one example is enough").await;
        assert_eq!(
            notes(&h, &t),
            vec![format!(
                "note: {TYPED_MARK} worker {} (take-over): docs: one example is enough",
                run.id
            )]
        );
    }

    #[tokio::test]
    async fn dialog_answers_and_slash_commands_are_not_noted() {
        let (h, t, run) = setup(RunRole::Leader).await;
        for k in ["1", "2", "y", "12", "/compact"] {
            typed(&h, &run.id, k).await;
        }
        assert!(notes(&h, &t).is_empty(), "{:?}", notes(&h, &t));
    }

    #[tokio::test]
    async fn to_go_on_is_no_requirement() {
        let (h, t, run) = setup(RunRole::Worker).await;
        for k in [
            "接着做",
            "继续。",
            "Go on",
            "continue!",
            "go on with the tests first",
        ] {
            h.rt.bus.emit(&PersonTyped {
                run_id: run.id.clone(),
                text: k.to_owned(),
                sent: true,
            });
        }
        settle().await;
        let notes = notes(&h, &t);
        assert!(
            notes.len() == 1 && notes[0].ends_with("go on with the tests first"),
            "{notes:?}"
        );
    }

    #[tokio::test]
    async fn a_sent_message_is_noted_as_a_message() {
        let (h, t, run) = setup(RunRole::Worker).await;
        note_person_words(&h.store, &run, "use one example", "message");
        assert_eq!(
            notes(&h, &t),
            vec![format!(
                "note: {TYPED_MARK} worker {} (message): use one example",
                run.id
            )]
        );
    }

    /// Luke 12/24: he typed "done?", and his task went back to todo without its check.
    #[tokio::test]
    async fn speaking_to_a_worker_under_verification_leaves_its_check_alone() {
        let h = Harness::new(true).await;
        let t = h
            .ok(
                "task.create",
                json!({"title": "t", "brief": "b", "acceptance": "1. ok"}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let worker = h.agent(RunRole::Worker, Some(&t));
        let v = h.ok("task.get", json!({"id": t})).await["task"]["version"].clone();
        h.call_as(
            &worker,
            "task.update",
            json!({"id": t, "expectVersion": v, "patch": {"intent": "verify"}}),
            crate::domain::CallOptions::default(),
        )
        .await
        .unwrap();
        let out = h.ok("task.verify", json!({"id": t})).await;
        let verifier = out["verifierRunId"].as_str().unwrap().to_owned();
        let worker_run = worker.run.unwrap().id;
        typed(&h, &worker_run, "done?").await;
        let task = h.store.query(|c| c.task_get(&t)).unwrap().task.task;
        assert_eq!(task.intent, captain_core::TaskIntent::Verify);
        assert!(h.domains.verify.is_checking(&t));
        let calls = h.runs.calls();
        assert!(
            !calls.iter().any(|c| match c {
                RunCall::Stop(id) => *id == verifier,
                RunCall::Send(id, _) => *id == worker_run,
                _ => false,
            }),
            "{calls:?}"
        );
    }
}
