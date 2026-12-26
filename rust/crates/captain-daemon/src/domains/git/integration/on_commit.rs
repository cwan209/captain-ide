//! What others wait for goes to them at a worker's first commit, without the worker's doing. Asked
//! to run a command for it, two of six did (a real plan, 12/26), one of them two minutes after it had
//! written that the others could start; and one that had its code after 26 minutes committed after 49.
//! So the commit itself is the sign, and a worker that alone holds others up is asked for one.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use captain_adapters::Origin;
use captain_core::domains::tasks::WaitedFor;
use captain_protocol::{CaptainError, ErrorCode};

use super::Integration;
use crate::clock::ms_from_iso;
use crate::domains::git::worktrees::SoFar;

const EVERY: Duration = Duration::from_secs(10);
/// Files left beside a commit may have been forgotten in it, and the next one brings them. After
/// this long they are the work that goes on.
const SETTLED_MS: i64 = 2 * 60_000;
/// Before this, a worker is still finding its way.
const URGE_AFTER_MS: i64 = 10 * 60_000;

/// What a pass must not do twice.
#[derive(Debug, Default)]
pub(super) struct Seen {
    /// The newest commit tried of each task.
    tried: HashMap<String, String>,
    /// Runs that were asked to commit.
    urged: HashSet<String>,
}

impl Integration {
    pub(super) fn look_for_commits(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let mut seen = Seen::default();
            loop {
                tokio::time::sleep(EVERY).await;
                me.look(&mut seen).await;
            }
        })
    }

    async fn look(&self, seen: &mut Seen) {
        let found = match self.store.query(captain_core::Core::tasks_waited_for) {
            Ok(found) => found,
            Err(e) => {
                tracing::warn!(error = %e, "could not look who waits for whom");
                return;
            }
        };
        for w in found {
            if let Err(e) = self.look_at(&w, seen).await {
                tracing::info!(task = w.task, why = %e, "not handed on at its commit");
            }
        }
    }

    async fn look_at(&self, w: &WaitedFor, seen: &mut Seen) -> Result<(), CaptainError> {
        let Some(rec) = self.worktrees.record_of(&w.task)? else {
            return Ok(());
        };
        let (tip, at) = match self.worktrees.committed(&rec).await? {
            SoFar::New { tip, at } => (tip, at),
            SoFar::Nothing => return self.urge(w, seen).await,
            SoFar::Unclear => return Ok(()),
        };
        if seen.tried.get(&w.task) == Some(&tip) {
            return Ok(());
        }
        if self.rt.clock.now_ms() - at < SETTLED_MS
            && !self
                .worktrees
                .dirty_files(Path::new(&rec.path))
                .await?
                .is_empty()
        {
            return Ok(());
        }
        seen.tried.insert(w.task.clone(), tip);
        match self.worktrees.hand_on_commits(&w.task).await {
            Ok(h) => {
                if !h.to.is_empty() {
                    tracing::info!(task = w.task, to = ?h.to, "handed on at its commit");
                }
                Ok(())
            }
            // Better solved now, while it is small, than when the task is done.
            Err(e) if e.body.code == ErrorCode::Conflict => {
                let hint = e.body.hint.clone().unwrap_or_default();
                let hint = hint.trim_end_matches(", then run this again");
                let text = format!(
                    "[capi] Others wait for what you have committed, but {}. Please {hint}.",
                    e.body.message
                );
                self.say(&w.run, &text).await
            }
            Err(e) => Err(e),
        }
    }

    /// Asks once for a commit when nothing else holds the others up.
    async fn urge(&self, w: &WaitedFor, seen: &mut Seen) -> Result<(), CaptainError> {
        let since = w.since.as_deref().and_then(ms_from_iso);
        let long = since.is_some_and(|s| self.rt.clock.now_ms() - s >= URGE_AFTER_MS);
        if !long || w.alone.is_empty() || seen.urged.contains(&w.run) {
            return Ok(());
        }
        let can = self.worktrees.could_start_on(&w.task).await?;
        let alone = w.alone.iter().filter(|(id, _)| can.contains(id));
        let names: Vec<String> = alone.map(|(_, title)| format!("\"{title}\"")).collect();
        if names.is_empty() {
            return Ok(());
        }
        seen.urged.insert(w.run.clone());
        let text = format!(
            "[capi] Only your task still holds up {}, and nothing of it is committed. If the part they build on is there and builds, commit it now and go on with your tests after that: they start from your commit by themselves. If it is not, write that part next and commit it first.",
            names.join(", ")
        );
        self.say(&w.run, &text).await
    }

    async fn say(&self, run: &str, text: &str) -> Result<(), CaptainError> {
        self.rt
            .run_control()
            .send_to_run(run, text, Origin::System)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "on_commit_tests.rs"]
mod tests;
