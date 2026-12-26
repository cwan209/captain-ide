//! A person opened a finished or paused task again without a word to its agent. The agent goes on
//! in its own conversation: a new one read everything again, and did not know what was tried and
//! why. Only when the conversation cannot go on does a new agent start, and the task says so.

use std::path::Path;
use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::{Run, RunRole};
use captain_protocol::CaptainError;

use super::follow_up::{caught_up, fresh_brief};
use super::start::Preparing;
use super::{Runs, lock};
use crate::run_control::StartRunRequest;

/// What the agent hears before the brief: nobody wrote what is missing.
fn note(id: &str, role: RunRole) -> String {
    const OPEN: &str =
        "[capi] This task is open again (todo): it was finished or paused, and was taken up again.";
    if role == RunRole::Leader {
        return format!(
            "{OPEN} You lead it again, as the brief below says; if this session was read-only before, it no longer is. Nobody wrote to you what is missing. Agents were stopped and subtasks may have changed meanwhile: look at the tree as it is now (`capi task tree --root-id {id}`) and at what was said since (`capi task history {id}`) before you act on what you remember."
        );
    }
    format!(
        "{OPEN} You are its worker again and may change files; if this session was read-only before, it no longer is. Nobody wrote to you what is missing. See what was said since (`capi task history {id}`), compare the work in this directory with the brief as it is now, which may have changed, and do what is not done yet. Keep what is right. Commit, then hand the task over to be verified: `capi task set {id} --intent verify --expect-version <n>` (`capi task get {id}` shows the version). If nothing is missing, say so in one line and hand it over as it is."
    )
}

const MADE_AGAIN: &str = "[capi] This directory was removed after the task was finished and is made again: only what was committed is in it, and its branch may be a new one.";

impl Runs {
    pub fn briefed_again_at(&self, task_id: &str) -> Option<String> {
        lock(&self.st).briefed_again.get(task_id).cloned()
    }

    /// The brief in `req` was read just now, and its run is recorded once its worktree is made, which can
    /// take minutes. A change of the task in between is one that the agent does not know.
    pub(super) fn reads_brief(&self, req: &StartRunRequest) {
        let works = matches!(req.role, RunRole::Worker | RunRole::Leader) && req.trial.is_none();
        let Some(id) = req.task_id.as_ref().filter(|_| works) else {
            return;
        };
        // Taken up again: read before that began.
        if !self.is_preparing(id) {
            let now = self.rt.clock.now_iso();
            lock(&self.st).briefed_again.insert(id.clone(), now);
        }
    }

    /// See [`crate::run_control::RunControl::take_up_again`].
    pub async fn take_up_again(
        self: &Arc<Self>,
        prev: &str,
        mut req: StartRunRequest,
    ) -> Result<Run, CaptainError> {
        // The brief in `req` was read just now; the start can take minutes.
        let now = self.rt.clock.now_iso();
        let prev = self.get(prev)?;
        let Some(id) = prev.task_id.clone() else {
            return self.start_run(req, "system").await;
        };
        // A message of the person may resume the same session at this moment (`reviving.rs`).
        let _one = self.reviving.turn(&id).await;
        self.store
            .query(|c| c.check_role_free(&id, prev.role, false))?;
        // Not open any more: a plain start says why it is refused.
        let Some(task) = self.answers_for(&prev)? else {
            return self.start_run(req, "system").await;
        };
        // The person picked this model's version of the work.
        if prev.trial_id.is_some() && task.model.is_none() {
            req.model.clone_from(&prev.model);
            req.effort.clone_from(&prev.effort);
        }
        lock(&self.st).briefed_again.insert(id.clone(), now);
        let _on = Preparing::new(self, id.clone());
        let there = Path::new(&prev.cwd).is_dir();
        let mut said = note(&id, prev.role);
        let mut same_place = true;
        if let Some(w) = &self.worktrees {
            same_place = w.place(&id).await?.path() == prev.cwd;
            if !there && same_place {
                said = format!("{MADE_AGAIN}\n\n{said}");
            }
        }
        if let Some(up) = self.catch_up(&id).await {
            said = format!("{}\n\n{said}", caught_up(&up, prev.role));
        }
        let said = self.note_with_held(&prev.id, &said);
        let brief = std::mem::take(&mut req.brief);
        req.brief = fresh_brief(&brief, &id, &said);
        let note = format!("{said}\n\n## The brief\n\n{brief}");
        let resumable = same_place && self.resumable(&prev);
        self.go_on_with(&prev, req, note, Origin::System, resumable)
            .await
    }
}
