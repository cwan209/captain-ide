//! A worker that commits once more in the very turn it handed its task over in: 16 seconds after
//! the handover the check was void, and the person got a card asking them to press "verify again"
//! (real Claude, 12/23). The commit is the worker's and the worker is done, so the task as it now
//! stands is checked, and nobody is asked.

use std::path::Path;
use std::sync::Arc;

use captain_core::ReadEventsParams;
use captain_protocol::CaptainError;

use super::{Panel, TaskPlace, Verify};
use crate::clock::ms_from_iso;

impl Verify {
    /// Checks the task anew when what moved is its worker's own last commit. Returns whether it did.
    /// The next check begins after that turn, so this cannot go round in circles.
    pub(super) async fn handed_early(
        self: &Arc<Self>,
        task_id: &str,
        place: &TaskPlace,
        flight: &Panel,
        now: &str,
    ) -> Result<bool, CaptainError> {
        let moved = flight.before.lines().next() != now.lines().next();
        let TaskPlace::Git { path, .. } = place else {
            return Ok(false);
        };
        let Some(worker) = self.worker_of(task_id)?.filter(|_| moved) else {
            return Ok(false);
        };
        let Some(ended) = self.turn_end(&worker.id, flight.seq) else {
            return Ok(false);
        };
        // Later than the turn, it is the verifier's or the person's.
        let committed = self.worktrees.committed_at(Path::new(path)).await;
        if committed.is_none_or(|at| at > ended) {
            return Ok(false);
        }
        self.note(
            task_id,
            "The worker committed once more after it handed the task over, so that check does not count; it is verified again.",
        )?;
        if !self.is_checking(task_id) {
            let models = (!flight.models.is_empty()).then_some(flight.models.as_slice());
            self.about_to_check(task_id, "handed early");
            self.verify_since(task_id, None, models, flight.since, true)
                .await?;
        }
        Ok(true)
    }

    /// When the turn that was under way at event `seq` ended, in ms since the epoch.
    fn turn_end(&self, run: &str, seq: i64) -> Option<i64> {
        let p = ReadEventsParams {
            since: seq,
            limit: Some(1000),
            entity: Some("run".into()),
            entity_id: Some(run.to_owned()),
            ..ReadEventsParams::default()
        };
        let events = self.store.query(|c| c.read_events(&p)).ok()?;
        let state = |e: &captain_core::Event, side: &str| {
            let v = e.payload.get(side)?.get("state")?;
            v.as_str().map(str::to_owned)
        };
        events
            .iter()
            .find(|e| {
                state(e, "before").as_deref() == Some("working")
                    && state(e, "after").is_some_and(|s| s != "working")
            })
            .and_then(|e| ms_from_iso(&e.ts))
    }
}
