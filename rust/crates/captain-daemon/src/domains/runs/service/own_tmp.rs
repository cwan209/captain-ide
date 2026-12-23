//! The temporary directory of a run ([`run_tmp`]): given at its start, removed when it is not needed.

use captain_core::Run;

use super::{Runs, lock};
use crate::clock::ms_from_iso;
use crate::domains::run_tmp::{self, Need};

const HOUR_MS: i64 = 60 * 60 * 1000;
/// A finished task is often spoken to again in the days after, and then its files are of use.
const KEEP_MS: i64 = 7 * 24 * HOUR_MS;

fn need(run: &Run, now_ms: i64) -> Need {
    // An end that cannot be read is no reason to delete.
    let end = run.ended_at.as_deref().and_then(ms_from_iso);
    match end.filter(|_| !run.state.is_live()) {
        Some(end) if now_ms - end >= KEEP_MS => Need::Nothing,
        Some(end) if now_ms - end >= HOUR_MS => Need::Small,
        _ => Need::All,
    }
}

impl Runs {
    /// Without one the run still works, in the directory all of Claude's sessions share.
    pub(super) fn own_tmp(&self, id: &str, resumed: Option<&str>) -> Option<String> {
        run_tmp::give(&self.opts.tmp_root, &self.opts.runs_dir, id, resumed)
            .inspect_err(
                |e| tracing::warn!(run = id, error = %e, "no temporary directory of its own"),
            )
            .ok()
            .map(|d| d.display().to_string())
    }

    /// Once an hour, removes the directories of runs that ended a week ago, and the huge files
    /// of those that ended an hour ago.
    pub fn sweep_tmp(&self) {
        let now = self.rt.clock.now_ms();
        {
            let mut st = lock(&self.st);
            if st.tmp_swept_at.is_some_and(|t| now - t < HOUR_MS) {
                return;
            }
            st.tmp_swept_at = Some(now);
        }
        let (store, runs_dir) = (self.store.clone(), self.opts.runs_dir.clone());
        tokio::task::spawn_blocking(move || {
            run_tmp::sweep(&runs_dir, |id| {
                store
                    .query(|c| c.run_get(id))
                    .map_or(Need::All, |r| need(&r.run, now))
            });
        });
    }
}
