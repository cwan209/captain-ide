//! What one task leaves for those that wait on it. A worker's closing words are for the person
//! (Luke 12/25), and the next agent never read them anyway: its brief only named the task it had
//! waited on. So what the next one must know is a log entry of its own, and its brief quotes it.

use rusqlite::Connection;

use super::rows::load_task;
use crate::error::OrInternal as _;
use crate::json::{js_len, js_prefix};
use crate::sql::{query, resolve_id};
use crate::{Core, Result};
use captain_protocol::IdKind;

/// How such an entry begins, in every language: it is found by it.
const MARK: &str = "For the next tasks:";
/// Of one entry, and how many entries; the newest say how things are now.
const LONGEST: usize = 700;
const MOST: usize = 8;

/// `task` and all above it: what one of those waits on, it waits on.
const UP: &str = "up(id) AS (SELECT ?1 UNION SELECT t.parent_id FROM tasks t JOIN up USING (id)
    WHERE t.parent_id IS NOT NULL)";

/// The notes of the tasks that `task` waited on, those below them too.
pub(super) fn section(conn: &Connection, task: &str) -> Result<Option<String>> {
    let mut notes: Vec<(String, String)> = query(
        conn,
        &format!(
            "WITH RECURSIVE {UP}, below(id) AS (
               SELECT blocker_id FROM task_deps JOIN up ON blocked_id = up.id
               UNION SELECT t.id FROM tasks t JOIN below ON t.parent_id = below.id)
             SELECT t.title, e.payload ->> '$.text' FROM events e
             JOIN below ON e.entity_id = below.id JOIN tasks t ON t.id = below.id
             WHERE e.type = 'task.logged' AND ltrim(e.payload ->> '$.text') LIKE ?2 || '%'
             ORDER BY e.seq DESC LIMIT {MOST}"
        ),
        &[&task as &dyn rusqlite::ToSql, &MARK],
        |r| Ok((r.get(0).or_internal()?, r.get(1).or_internal()?)),
    )?;
    notes.reverse();
    let lines: Vec<String> = notes
        .iter()
        .filter_map(|(title, text)| {
            let text = text.trim().get(MARK.len()..)?.trim();
            let cut = if js_len(text) > LONGEST { "…" } else { "" };
            let text = js_prefix(text, LONGEST).replace('\n', "\n  ");
            (!text.is_empty()).then(|| format!("- {title}: {text}{cut}"))
        })
        .collect();
    Ok((!lines.is_empty()).then(|| {
        format!(
            "## Left for you\n\nNoted by the agents of the tasks this one waited on:\n\n{}",
            lines.join("\n")
        )
    }))
}

impl Core {
    /// What a worker about to start is told when others wait on its task.
    pub fn task_passes_on(&self, r: &str) -> Result<Option<String>> {
        let conn = &self.conn;
        let id = resolve_id(conn, IdKind::Task, r)?;
        load_task(conn, &id)?;
        let next: Vec<String> = query(
            conn,
            &format!(
                "WITH RECURSIVE {UP} SELECT DISTINCT t.title FROM task_deps d
                 JOIN up ON d.blocker_id = up.id JOIN tasks t ON t.id = d.blocked_id
                 WHERE t.archived_at IS NULL AND t.intent NOT IN ('done', 'cancelled')
                 ORDER BY t.ord, t.id"
            ),
            &[&id as &dyn rusqlite::ToSql],
            |r| r.get(0).or_internal(),
        )?;
        if next.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!(
            "## What waits on this\n\n{}\n\nTheir agents see your merged code and their own brief, never your closing message. When they need something the code does not show at a glance (a function to call, a command, a limit), log it before you hand over: `capi task log {id} --kind note --text \"{MARK} <one to three short sentences>\"`, beginning with those English words as they stand, whatever language the rest is in: the next brief is found by them. Nothing to pass on: log nothing.",
            next.iter()
                .map(|t| format!("- {t}"))
                .collect::<Vec<_>>()
                .join("\n")
        )))
    }
}
