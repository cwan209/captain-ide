//! Acting on a panel's verdicts, also when the daemon stops at that moment. A clean stop closes the
//! database: what a verdict leads to could not be written, the note of the check was dropped all the
//! same, and the task stayed in verify for good (exploratory R1, 12/22).

use std::sync::Arc;
use std::time::Duration;

use captain_protocol::CaptainError;

use super::died::Died;
use super::not_checked::Failed;
use super::{Flight, Verify};

/// How long a stop waits for a verdict being acted on: git and a few writes. What takes longer is
/// done by the next daemon.
const STOP_WAIT: Duration = Duration::from_secs(3);

impl Verify {
    /// One verifier has answered (or gone quiet): stop it, and act once the whole panel has.
    pub(super) fn settle(self: &Arc<Self>, task_id: &str, panel: u64, run_id: &str) {
        let me = Arc::clone(self);
        let task_id = task_id.to_owned();
        let run_id = run_id.to_owned();
        tokio::spawn(async move {
            if let Err(err) = me.settle_inner(&task_id, panel, &run_id).await {
                if me.stopping() {
                    tracing::info!(task = task_id, error = %err, "a verdict is left for the next daemon");
                    return;
                }
                tracing::error!(task = task_id, error = %err, "acting on a verdict failed");
                // If that cannot be told either (the disk is full, say), the next daemon judges it
                // on the saved panel.
                if me.not_checked(&task_id, Failed::ToFinish, &err) {
                    me.over(&task_id, panel, true);
                }
            }
        });
    }

    async fn settle_inner(
        self: &Arc<Self>,
        task_id: &str,
        panel: u64,
        run_id: &str,
    ) -> Result<(), CaptainError> {
        self.stop_quietly(run_id).await;
        if self.archived(task_id).await? {
            self.drop_archived(&[task_id.to_owned()]);
            return Ok(());
        }
        let over = self.turn_over(task_id, panel).await?;
        let _acting = self.acting.read().await;
        // Those who deliver a task that becomes done are about to stop too.
        if self.stopping() {
            return Ok(());
        }
        let waits = matches!(
            self.lock().in_flight.get(task_id),
            Some(Flight::Panel(p))
                if p.id == panel && !p.starting && p.answered() && p.waits() && p.died == Died::Yes
        );
        if waits {
            self.after_pause(task_id, panel, run_id);
            return Ok(());
        }
        let flight = {
            let mut st = self.lock();
            match st.in_flight.get(task_id) {
                Some(Flight::Panel(p)) if p.id == panel && !p.starting && p.answered() => {
                    let p = (**p).clone();
                    st.in_flight.remove(task_id);
                    p
                }
                _ => return Ok(()),
            }
        };
        if over || self.withdrawn(task_id, flight.since)? {
            self.act_on(task_id, flight).await?;
        } else {
            self.never_ended(task_id).await?;
        }
        // A new panel started in its place has its own entry; that one stays.
        self.over(task_id, panel, false);
        Ok(())
    }

    /// Whether the task is archived, once an archive under way is through.
    pub(super) async fn archived(&self, task_id: &str) -> Result<bool, CaptainError> {
        self.rt.archiving.over(task_id).await;
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        Ok(task.archived_at.is_some())
    }

    pub(super) fn stopping(&self) -> bool {
        self.rt.shutdown.is_cancelled()
    }

    /// The check is over: a restart need not finish it. Unless it failed because the daemon is
    /// stopping.
    pub(super) fn over(&self, task_id: &str, panel: u64, failed: bool) {
        if !(failed && self.stopping()) {
            self.saved.done(task_id, panel);
        }
    }

    pub(super) async fn finish_acting(&self) {
        if tokio::time::timeout(STOP_WAIT, self.acting.write())
            .await
            .is_err()
        {
            tracing::warn!("stopping while a verdict is still being acted on");
        }
    }
}
