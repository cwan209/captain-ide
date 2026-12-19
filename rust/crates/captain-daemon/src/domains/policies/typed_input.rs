//! What the person says straight to an agent goes on its task as a note, so its leader and
//! verifier hear it too (dogfood #302): before, only that one agent did; the leader relayed the
//! verifier's "add the second example" that the person had just told the worker to drop, the
//! worker refused the leader, and the leader asked the person what they had said.
//!
//! Two ways in: lines the person submits in a taken-over terminal (the supervisor rebuilds them
//! from their keys, so the note is written at Enter, #343, and never for a prompt the daemon typed
//! itself, #344), and messages they send with `capi run send` / the TUI message box.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use captain_core::domains::tasks::LogParams;
use captain_core::{Run, RunRole};
use captain_protocol::CaptainError;
use tokio::sync::mpsc;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::run_control::PersonTyped;
use crate::runtime::Runtime;
use crate::store::Store;

/// Starts every such note, so the verify brief and the leader can pick them out of the history.
pub const TYPED_MARK: &str = "the person typed in the terminal of";

const MAX_CHARS: usize = 2_000;

#[derive(Debug, Default)]
struct State {
    sub: Option<Subscription>,
}

#[derive(Debug)]
pub struct TypedInputNotes {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    state: Mutex<State>,
}

impl TypedInputNotes {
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

    fn on_typed(&self, run_id: &str, text: &str) {
        if !worth_noting(text) {
            return;
        }
        let Ok(run) = self.store.query(|c| c.run_get(run_id)).map(|r| r.run) else {
            return;
        };
        note_person_words(&self.store, &run, text, "take-over");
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
    let mut said: String = text.chars().take(MAX_CHARS).collect();
    if said.len() < text.len() {
        said.push('…');
    }
    let p = LogParams {
        id: task_id.to_owned(),
        kind: "note".into(),
        text: format!(
            "{TYPED_MARK} {} {} ({how}): {said}",
            run.role.as_str(),
            run.id
        ),
    };
    if let Err(err) = store.command_as("user", |c, ctx| c.task_log(ctx, &p)) {
        tracing::warn!(task = task_id, error = %err, "could not note what the person said");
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
                me.on_typed(&m.run_id, &m.text);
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
    use crate::testkit::{Harness, settle};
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
}
