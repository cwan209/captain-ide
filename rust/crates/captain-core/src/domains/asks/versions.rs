//! What the person answers a version of an eval (a trial variant) is about that version alone: two
//! versions of one task may be told opposite things. It becomes a decision of the task when that
//! version is picked. Before, every answer did at once, and the verifier of a later eval read both
//! "Chinese" and "English" as standing decisions and failed good work (real eval, 12/23).

use captain_protocol::IdKind;
use rusqlite::Connection;

use super::{select_asks, write};
use crate::domains::wiki;
use crate::model::Ask;
use crate::sql::{resolve_id, scalar, select};
use crate::tx::Tx;
use crate::{Core, Result};

/// A run of a version that is not the picked one (`r` = runs).
const NOT_PICKED: &str = "r.trial_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM trials t WHERE t.id = r.trial_id AND t.state = 'picked'
      AND t.picked_variant = r.variant)";

/// Whether an answer to `ask` is about the task, not only about one version of an eval.
pub(super) fn is_about_task(conn: &Connection, ask: &Ask) -> Result<bool> {
    Ok(scalar(
        conn,
        &format!("SELECT 1 FROM runs r WHERE r.id = ?1 AND {NOT_PICKED}"),
        &[&ask.run_id],
    )?
    .is_null())
}

/// After a pick of `variant`: its answers are the task's decisions, and those of a version picked
/// before are no longer.
pub(crate) fn follow_pick(tx: &mut Tx<'_>, trial_id: &str, variant: i64) -> Result<()> {
    let answered = "WHERE state = 'answered' AND kind = 'question' AND closed_by = 'user'";
    let others = select_asks(
        tx.conn,
        &format!(
            "{answered} AND decision_wiki_id IS NOT NULL
               AND run_id IN (SELECT id FROM runs WHERE trial_id = ?1 AND variant <> ?2)
             ORDER BY answered_at, id"
        ),
        &[&trial_id, &variant],
    )?;
    for page in others.iter().filter_map(|a| a.decision_wiki_id.as_deref()) {
        wiki::withdraw_decision(tx, page)?;
    }
    let picked = select_asks(
        tx.conn,
        &format!(
            "{answered} AND run_id IN (SELECT id FROM runs WHERE trial_id = ?1 AND variant = ?2)
             ORDER BY answered_at, id"
        ),
        &[&trial_id, &variant],
    )?;
    for ask in picked {
        if let Some(page) = &ask.decision_wiki_id {
            wiki::restore_decision(tx, page)?;
        } else if let Some(said) = &ask.answer {
            let page = wiki::record_decision(tx, &ask, said)?;
            let after = Ask {
                decision_wiki_id: Some(page.id),
                ..ask.clone()
            };
            // Not `ask.answered`: that would tell the agent the answer a second time.
            write(
                tx,
                "ask.routed",
                &ask,
                &after,
                Some("its version was picked"),
            )?;
        }
    }
    Ok(())
}

impl Core {
    /// The runs of the task's eval versions that are not picked: what they were told and what they
    /// report says nothing about the task's own work.
    pub fn runs_of_versions_not_picked(&self, task_id: &str) -> Result<Vec<String>> {
        #[derive(serde::Deserialize)]
        struct Row {
            id: String,
        }
        let id = resolve_id(&self.conn, IdKind::Task, task_id)?;
        let rows: Vec<Row> = select(
            &self.conn,
            &format!("SELECT r.id FROM runs r WHERE r.task_id = ?1 AND {NOT_PICKED}"),
            &[&id],
        )?;
        Ok(rows.into_iter().map(|r| r.id).collect())
    }
}
