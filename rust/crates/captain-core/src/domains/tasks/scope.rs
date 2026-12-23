//! The part of the task forest a read works out. A task's derived fields depend on its own tree and
//! on every tree a dependency links to it, never on the rest, so the rest is not read: a year of
//! finished, archived work made each read of one task 0.1 s, and a start of the daemon 6 s (12/23).

use rusqlite::{Connection, ToSql};

use crate::Result;
use crate::sql::pluck_strings;

/// The ids to read, as a JSON array for `json_each`; `None` is every task.
pub(super) struct Scope(Option<String>);

impl Scope {
    pub(super) const ALL: Self = Self(None);

    /// Everything that `id`'s derived fields can depend on.
    pub(super) fn of(conn: &Connection, id: &str) -> Result<Self> {
        Self::around(conn, "id = ?1", &[&id])
    }

    /// The same for every task that is not archived. Archived ones hang in it only where a live
    /// task needs them, for what they cost or what waits for them.
    pub(super) fn live(conn: &Connection) -> Result<Self> {
        Self::around(conn, "archived_at IS NULL", &[])
    }

    pub(super) fn is_all(&self) -> bool {
        self.0.is_none()
    }

    fn around(conn: &Connection, seeds: &str, params: &[&dyn ToSql]) -> Result<Self> {
        let ids = pluck_strings(
            conn,
            &format!(
                "WITH RECURSIVE part(id) AS (
                   SELECT id FROM tasks WHERE {seeds}
                   UNION SELECT t.id FROM part p JOIN tasks t ON t.parent_id = p.id
                   UNION SELECT t.parent_id FROM part p JOIN tasks t ON t.id = p.id
                     WHERE t.parent_id IS NOT NULL
                   UNION SELECT d.blocker_id FROM part p JOIN task_deps d ON d.blocked_id = p.id
                   UNION SELECT d.blocked_id FROM part p JOIN task_deps d ON d.blocker_id = p.id
                 ) SELECT json_group_array(id) FROM part"
            ),
            params,
        )?;
        Ok(Self(Some(ids.into_iter().next().unwrap_or_default())))
    }

    /// ` AND <column> IN (the ids)`, for a query that takes [`Scope::params`] and no others.
    pub(super) fn and(&self, column: &str) -> String {
        if self.0.is_none() {
            return String::new();
        }
        format!(" AND {column} IN (SELECT value FROM json_each(?1))")
    }

    /// The same for runs, with every other run of the sessions those tasks' runs belong to.
    pub(super) fn and_sessions(&self) -> String {
        if self.0.is_none() {
            return String::new();
        }
        let ids = "(SELECT value FROM json_each(?1))";
        format!(
            " AND (task_id IN {ids}
                OR session_ref IN (SELECT session_ref FROM runs WHERE task_id IN {ids}))"
        )
    }

    pub(super) fn params(&self) -> Vec<&dyn ToSql> {
        self.0.iter().map(|ids| ids as &dyn ToSql).collect()
    }
}
