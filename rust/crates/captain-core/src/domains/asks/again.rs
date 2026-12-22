//! The daemon remembers in memory what it has told, so after a restart it says it again: one merge
//! conflict got one more identical card at every start (12/22). Two open cards with the same words
//! tell the person nothing more than one, whoever in the daemon raised them.

use rusqlite::Connection;

use super::{closed, select_asks, write};
use crate::Result;
use crate::model::{Ask, AskKind, AskState};
use crate::sql::scalar;
use crate::tx::Tx;

/// The open card that already says what `new` would, if it still stands. One from before its task
/// last changed, or about an earlier run, is closed instead: said once more now, it is news.
pub(super) fn said_already(
    tx: &mut Tx<'_>,
    new: &Ask,
    request_id: Option<&str>,
) -> Result<Option<Ask>> {
    // An agent may ask the same thing twice, and every permission request waits for its own answer.
    if tx.actor() != "system" || request_id.is_some() || new.kind == AskKind::Permission {
        return Ok(None);
    }
    let same = select_asks(
        tx.conn,
        "WHERE state = 'open' AND author = 'system' AND request_id IS NULL
           AND kind = ?1 AND task_id IS ?2 AND body = ?3 ORDER BY id",
        &[&new.kind.as_str(), &new.task_id, &new.body],
    )?;
    let changed = task_changed_at(tx.conn, new.task_id.as_deref())?;
    let mut stands = None;
    for before in same {
        if stands.is_none()
            && before.run_id == new.run_id
            && changed.as_ref().is_none_or(|at| before.created_at >= *at)
        {
            stands = Some(before);
            continue;
        }
        let reason = "said again";
        let mut after = Ask {
            state: AskState::Dismissed,
            ..before.clone()
        };
        closed(tx, &mut after, Some(reason));
        write(tx, "ask.dismissed", &before, &after, Some(reason))?;
    }
    Ok(stands)
}

fn task_changed_at(conn: &Connection, task: Option<&str>) -> Result<Option<String>> {
    let Some(id) = task else {
        return Ok(None);
    };
    let at = scalar(conn, "SELECT updated_at FROM tasks WHERE id = ?1", &[&id])?;
    Ok(at.as_str().map(str::to_owned))
}
