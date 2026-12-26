//! Claude ended soon after a session was resumed. Only when it says that it has no such session is
//! the conversation gone; whatever else stopped it may be over a moment later. A fresh session at
//! the first early end cost agents their conversation for a passing trouble (12/23), so the same
//! session is opened again first, a few times.

use std::time::Duration;

use captain_core::{Run, RunRole, RunState};

use super::{Queued, Runs, lock};
use crate::run_control::{Resume, StartRunRequest};
use crate::supervisor::ExitInfo;

/// Before each new try at the same session.
const PAUSES: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(15),
    Duration::from_secs(60),
];

/// What Claude says, before anything else, of a session it does not have.
const NO_SESSION: &str = "No conversation found";

/// What a resumed run needs to be started once more, on its session or on a new one.
#[derive(Debug, Clone)]
pub(super) struct Again {
    /// For a new session, should the old one be gone.
    pub brief: String,
    /// What the resumed session is told; empty: it waits at its prompt.
    pub note: String,
    /// Tries at this session so far, after the first.
    pub tries: usize,
}

impl Again {
    pub(super) const fn new(brief: String, note: String) -> Self {
        Self {
            brief,
            note,
            tries: 0,
        }
    }
}

/// How an early end after a resume goes on.
pub(super) enum After {
    /// The same session, after a pause.
    Same(Again, Duration),
    /// A new session.
    Fresh(Again),
}

impl Runs {
    /// `None` for a run that was not resumed, that had held, or that ended as it should.
    pub(super) fn after_resume(
        &self,
        run: Option<&Run>,
        resuming: Option<(i64, Again)>,
        info: &ExitInfo,
    ) -> Option<After> {
        let (deadline, again) = resuming?;
        if info.stopped_by_us || self.rt.clock.now_ms() >= deadline {
            return None;
        }
        // It had come up and was closed (`/exit`): no trouble with its session.
        if info.exit_code == Some(0) && run.is_some_and(|r| r.state != RunState::Starting) {
            return None;
        }
        let log = run.map(|r| self.sup.run_dir(&r.id).join("output.log"));
        let said = log.as_deref().and_then(super::early_exit::end_of_log);
        let gone = said.as_ref().is_some_and(|s| s.contains(NO_SESSION));
        let pause = PAUSES.get(again.tries).copied();
        tracing::warn!(
            run_id = run.map(|r| r.id.as_str()),
            exit = ?info.exit_code,
            tries = again.tries,
            gone,
            said = log.as_deref().and_then(super::early_exit::last_words),
            "a resumed run ended at once"
        );
        Some(match pause {
            Some(p) if !gone => After::Same(again, self.opts.resume_again.unwrap_or(p)),
            _ => After::Fresh(again),
        })
    }

    pub(super) async fn go_on_after(&self, run: Run, after: After, waiting: Vec<Queued>) {
        match after {
            After::Same(again, pause) => self.resume_again(run, again, pause, waiting).await,
            After::Fresh(again) => self.resume_failed(run, again.brief, waiting).await,
        }
    }

    /// Opens the session of `run` once more after `pause`. Its row is there meanwhile, so that no
    /// other agent takes the task and the next daemon goes on with it.
    async fn resume_again(
        &self,
        run: Run,
        mut again: Again,
        pause: Duration,
        waiting: Vec<Queued>,
    ) {
        again.tries += 1;
        let mut req = StartRunRequest::new(
            run.task_id.as_deref().unwrap_or_default(),
            run.role,
            again.brief.clone(),
            run.model.clone(),
        );
        req.task_id.clone_from(&run.task_id);
        req.purpose = run.purpose;
        req.effort.clone_from(&run.effort);
        req.follow_up = self.is_follow_up(&run.id);
        req.resume = Some(Resume {
            from: run.id.clone(),
            note: Some(again.note.clone()),
        });
        let p = match self.prepare(req, "system", None).await {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(run_id = run.id, error = %e, "could not open the session again");
                if run.role == RunRole::Leader {
                    self.reroute_from_leader(&run.id);
                }
                self.resume_failed(run, again.brief, waiting).await;
                return;
            }
        };
        let next = p.run.clone();
        self.close_resume_notes(&run, "its session is opened again");
        self.queue(&next.id, waiting);
        if again.note.is_empty() {
            self.note_quiet_resume(&next.id, &self.rt.clock.now_iso());
        }
        if run.role == RunRole::Leader {
            self.reroute_leader(&run.id, &next.id);
        }
        {
            let mut st = lock(&self.st);
            if st.written_to.remove(&run.id) {
                st.written_to.insert(next.id.clone());
            }
            if st.nothing_said.remove(&run.id) {
                st.nothing_said.insert(next.id.clone());
            }
        }
        if self.is_follow_up(&next.id) {
            self.lead(&next);
        }
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            // The row stays queued, and the next daemon resumes it.
            () = self.rt.shutdown.cancelled() => return,
        }
        self.enter_gate(&next.id).await;
        // Stopped while it waited: its task was finished, or the person closed it.
        if self
            .get(&next.id)
            .map_or(true, |r| r.state != RunState::Queued)
        {
            self.started(&next.id, false);
            return;
        }
        if let Err(e) = self.launch_resumed(p, again.clone()).await
            && !self.rt.shutdown.is_cancelled()
        {
            tracing::warn!(run_id = next.id, error = %e, "could not start the session again");
            let left = self.take_queued(&next.id);
            if run.role == RunRole::Leader {
                self.reroute_from_leader(&next.id);
            }
            self.resume_failed(next, again.brief, left).await;
        }
    }
}
