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

    /// `run_id` and the runs it carries on, newest first: after a daemon restart an agent goes on as
    /// a new run, and what it did or asked before has the old one's id.
    pub fn run_and_before(&self, run_id: &str) -> Result<Vec<String>> {
        let mut ids = vec![run_id.to_owned()];
        let mut from = self.run_get(run_id)?.run.resumed_from;
        while let Some(id) = from.filter(|id| !ids.contains(id)) {
            from = self.run_get(&id)?.run.resumed_from;
            ids.push(id);
        }
        Ok(ids)
    }

    /// Whether something happened after `since` that a leader has to act on or hear about: work
    /// moved in its tree, someone commented on the plan, a question reached it or was answered.
    /// What the leader did itself is no news, nor is what every restart does again (runs it
    /// interrupts, workers it starts again because the last daemon had not come to them, asks it
    /// moves or closes), or each restart would find news. When in doubt it
    /// is news: that costs one turn, a missed answer stalls the tree.
    pub fn leader_has_news(&self, run: &Run, since: &str) -> Result<bool> {
        let v = crate::sql::scalar(
            &self.conn,
            "WITH RECURSIVE tree(id) AS (
                 SELECT ?2
                 UNION SELECT t.id FROM tasks t JOIN tree ON t.parent_id = tree.id)
             SELECT 1 FROM events e
             LEFT JOIN runs r ON e.entity = 'run' AND r.id = e.entity_id
             LEFT JOIN asks a ON e.entity = 'ask' AND a.id = e.entity_id
             WHERE e.seq > coalesce((SELECT seq FROM events
                                     WHERE entity = 'run' AND entity_id = ?1 AND type = 'run.created'), 0)
               AND e.ts > ?3
               AND e.actor <> 'run:' || ?1
               AND CASE e.type
                 WHEN 'task.created' THEN e.entity_id IN (SELECT id FROM tree)
                 WHEN 'comment.added' THEN e.entity_id IN (SELECT id FROM tree)
                 WHEN 'comment.replied' THEN e.entity_id IN (SELECT id FROM tree)
                 WHEN 'task.updated' THEN e.entity_id IN (SELECT id FROM tree) AND (
                      json_extract(e.payload, '$.before.intent') IS NOT json_extract(e.payload, '$.after.intent')
                   OR json_extract(e.payload, '$.before.phase') IS NOT json_extract(e.payload, '$.after.phase'))
                 WHEN 'run.ended' THEN r.task_id IN (SELECT id FROM tree) AND (
                      r.purpose = 'plan_check'
                   OR (r.role = 'worker' AND r.state <> 'interrupted'
                       AND (r.last_signal IS NOT 'reconciler:never_started' OR r.trial_id IS NOT NULL)))
                 WHEN 'ask.created' THEN a.route_to = 'leader:' || ?1
                 WHEN 'ask.routed' THEN a.route_to = 'leader:' || ?1 AND e.actor <> 'system'
                 WHEN 'ask.answered' THEN a.kind <> 'permission' AND a.task_id IN (SELECT id FROM tree)
                 WHEN 'ask.dismissed' THEN a.task_id IN (SELECT id FROM tree) AND e.actor <> 'system'
                 ELSE 0 END
             LIMIT 1",
            &[&run.id, &run.task_id, &since],
        )?;
        Ok(!v.is_null())
    }
}
