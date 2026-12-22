//! What the daemon needs to know to carry a run on across its own restart (§7.5).

use crate::domains::runs::select_runs;
use crate::{Core, Result, Run};

impl Core {
    /// The run that carries on `run_id`'s session: itself while it is up, else the newest live or
    /// queued run resumed from it, over any number of restarts. None once all of them ended.
    pub fn run_carrying_on(&self, run_id: &str) -> Result<Option<Run>> {
        let up = select_runs(
            &self.conn,
            "WHERE state NOT IN ('exited', 'killed', 'interrupted') AND id IN (
                 WITH RECURSIVE chain(id) AS (
                     SELECT ?1
                     UNION SELECT r.id FROM runs r JOIN chain ON r.resumed_from = chain.id)
                 SELECT id FROM chain)
             ORDER BY id DESC LIMIT 1",
            &[&run_id],
        )?;
        Ok(up.into_iter().next().map(|r| r.run))
    }
}
