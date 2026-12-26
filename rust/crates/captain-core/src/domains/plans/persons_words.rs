//! Everything the person said that a task rests on, in their own words, for what may only be done
//! when they asked for it.

use crate::error::OrInternal;
use crate::sql::query;
use crate::{Core, Result};

use super::said_since::TYPED_MARK;

const UP: &str = "WITH RECURSIVE up(id, parent_id) AS (
     SELECT id, parent_id FROM tasks WHERE id = ?1
     UNION SELECT t.id, t.parent_id FROM tasks t JOIN up ON t.id = up.parent_id
   ), tree(id) AS (
     SELECT id FROM up WHERE parent_id IS NULL
     UNION SELECT t.id FROM tasks t JOIN tree ON t.parent_id = tree.id
   )";

/// Words, and when they were said or approved.
fn when(r: &rusqlite::Row<'_>) -> Result<(String, String)> {
    Ok((
        r.get(0).or_internal()?,
        r.get::<_, Option<String>>(1)
            .or_internal()?
            .unwrap_or_default(),
    ))
}

impl Core {
    /// What the person wrote in the chat for a task of `id`'s tree, in comments on its plan, to its
    /// agents and as answers to them; and the text of the tasks from `id` up as the person approved
    /// or wrote it. A text an agent changed since is not theirs. Oldest first: they may change their
    /// mind.
    pub fn persons_words(&self, id: &str) -> Result<Vec<String>> {
        let mut words = query(
            &self.conn,
            &format!(
                "{UP}
                 SELECT m.body, m.created_at FROM captain_messages m
                  WHERE m.origin = 'user' AND m.kind = 'user_text' AND m.turn_id IN (
                    SELECT made.turn_id FROM captain_messages made JOIN tree
                      ON made.body IN ('task ' || tree.id || ' created',
                        'task ' || tree.id || ' changed', 'task ' || tree.id || ' perhaps')
                     WHERE made.kind = 'event')
                 UNION SELECT c.body, c.created_at FROM comments c JOIN comment_threads h ON h.id = c.thread_id
                  WHERE h.root_id IN (SELECT id FROM tree) AND c.author = 'user'
                 UNION SELECT a.answer, a.answered_at FROM asks a
                  WHERE a.task_id IN (SELECT id FROM tree) AND a.kind = 'question'
                    AND a.state = 'answered' AND a.closed_by = 'user' AND a.answer IS NOT NULL
                 UNION SELECT t.brief || char(10) || t.acceptance, max(
                     coalesce((SELECT max(e.ts) FROM events e JOIN up r ON r.id = e.entity_id
                       WHERE r.parent_id IS NULL AND e.type = 'task.updated' AND e.actor = 'user'
                         AND json_extract(e.payload, '$.before.phase') = 'draft'
                         AND json_extract(e.payload, '$.after.phase') = 'approved'), ''),
                     coalesce((SELECT e.ts FROM events e WHERE e.entity_id = t.id
                         AND e.type = 'task.created' AND e.actor = 'user'), '')
                    ) AS theirs
                  FROM tasks t JOIN up ON up.id = t.id
                  WHERE theirs >= (SELECT max(e.ts) FROM events e WHERE e.entity_id = t.id
                       AND (e.type = 'task.created' OR (e.type = 'task.updated' AND e.actor <> 'user'
                         AND (json_extract(e.payload, '$.after.brief') IS NOT NULL
                           OR json_extract(e.payload, '$.after.acceptance') IS NOT NULL))))"
            ),
            &[&id],
            when,
        )?;
        let typed = query(
            &self.conn,
            &format!(
                "{UP}
                 SELECT json_extract(e.payload, '$.text'), e.ts FROM events e
                  WHERE e.type = 'task.logged' AND e.actor = 'user'
                    AND e.entity_id IN (SELECT id FROM tree)
                    AND json_extract(e.payload, '$.text') LIKE ?2"
            ),
            &[&id, &format!("{TYPED_MARK} %")],
            when,
        )?;
        let said = typed
            .iter()
            .filter_map(|(t, at)| Some((t.split_once("): ")?.1.to_owned(), at.clone())));
        words.extend(said);
        words.sort_by(|a, b| a.1.cmp(&b.1));
        Ok(words.into_iter().map(|(said, _)| said).collect())
    }
}
