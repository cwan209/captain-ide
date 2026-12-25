//! What the person said in the chat after they approved a plan, where a task of it came from that
//! or was changed for it.
//! "Until 18:00, not 23:00" became a task whose brief spoke of a new decision and quoted nobody. Its
//! verifier held it against the plan, and a card asked the person what they had said four minutes
//! before (real Claude, 12/25).

use crate::error::OrInternal;
use crate::json::{js_len, js_prefix};
use crate::sql::query;
use crate::{Core, Result};

/// The newest of them; an older one is mostly built already.
const MOST: usize = 8;
const CHARS: usize = 400;

impl Core {
    /// The messages, oldest first, a line each, for every task of the tree that holds `id`: the
    /// check of the whole reads the same plan. The rows that name a task are the daemon's
    /// (`captain/service/made.rs`).
    pub fn plan_said_since(&self, id: &str) -> Result<Vec<String>> {
        let Some(approved) = self.tree_approved_at(id)? else {
            return Ok(Vec::new());
        };
        let mut said = query(
            &self.conn,
            &format!(
                "WITH RECURSIVE up(id) AS (
                   SELECT ?1
                   UNION SELECT t.parent_id FROM tasks t JOIN up ON t.id = up.id
                   WHERE t.parent_id IS NOT NULL
                 ), tree(id, title) AS (
                   SELECT t.id, t.title FROM tasks t JOIN up ON t.id = up.id
                   WHERE t.parent_id IS NULL
                   UNION SELECT t.id, t.title FROM tasks t JOIN tree ON t.parent_id = tree.id
                 )
                 SELECT m.body, min(tree.title), min(CASE
                          WHEN made.body LIKE '% created' THEN 0
                          WHEN made.body LIKE '% changed' THEN 1 ELSE 2 END) FROM tree
                 JOIN captain_messages made
                   ON made.kind = 'event' AND made.body IN
                     ('task ' || tree.id || ' created', 'task ' || tree.id || ' changed',
                      'task ' || tree.id || ' perhaps')
                 JOIN captain_messages m
                   ON m.turn_id = made.turn_id AND m.origin = 'user' AND m.kind = 'user_text'
                 WHERE m.created_at > ?2
                 GROUP BY m.id ORDER BY m.created_at DESC, m.id DESC LIMIT {MOST}"
            ),
            &[&id, &approved],
            |r| {
                let body: String = r.get(0).or_internal()?;
                let title: String = r.get(1).or_internal()?;
                let how: i64 = r.get(2).or_internal()?;
                Ok(line(&body, &title, how))
            },
        )?;
        said.reverse();
        Ok(said)
    }
}

fn line(body: &str, title: &str, how: i64) -> String {
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let more = if js_len(&body) > CHARS { "…" } else { "" };
    let what = match how {
        0 => format!("the task “{title}” comes from this"),
        1 => format!("the task “{title}” was told of this"),
        // Read together with something else.
        _ => format!("perhaps for the task “{title}”"),
    };
    format!("- “{}{more}” ({what})", js_prefix(&body, CHARS))
}
