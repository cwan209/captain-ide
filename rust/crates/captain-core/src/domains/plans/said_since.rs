//! What the person said after they approved a plan: in the chat, where a task of it came from that or
//! was changed for it; in a comment on the plan; and to the agents that lead the tasks above, as a
//! message or as the answer to their question.
//! "Until 18:00, not 23:00" became a task whose brief spoke of a new decision and quoted nobody. Its
//! verifier held it against the plan, and a card asked the person what they had said four minutes
//! before (real Claude, 12/25). Said to the leader instead, or in a comment, it was held against the
//! plan just the same (exploratory HS168, 12/25).

use captain_protocol::only_go_on;

use crate::domains::wiki::as_asked;
use crate::error::OrInternal;
use crate::json::{js_len, js_prefix};
use crate::sql::query;
use crate::{Core, Result};

/// The newest of them; an older one is mostly built already.
const MOST: usize = 8;
const CHARS: usize = 400;

/// Starts the note on a task of what the person said straight to one of its agents.
pub const TYPED_MARK: &str = "the person typed in the terminal of";

/// The task and those above it.
const UP: &str = "WITH RECURSIVE up(id) AS (
     SELECT ?1
     UNION SELECT t.parent_id FROM tasks t JOIN up ON t.id = up.id
     WHERE t.parent_id IS NOT NULL
   )";

/// When, and the line about it.
type Said = (String, String);

impl Core {
    /// The person's words, oldest first, a line each. Those in the chat and in comments are for
    /// every task of the tree that holds `id`: the check of the whole reads the same plan. What was
    /// said to the agents of `id` itself its check reads anyway.
    pub fn plan_said_since(&self, id: &str) -> Result<Vec<String>> {
        let Some(approved) = self.tree_approved_at(id)? else {
            return Ok(Vec::new());
        };
        let mut said = self.in_the_chat(id, &approved)?;
        said.extend(self.in_comments(id, &approved)?);
        said.extend(self.to_leaders(id, &approved)?);
        said.extend(self.answers_to_leaders(id, &approved)?);
        said.sort();
        let older = said.len().saturating_sub(MOST);
        Ok(said.into_iter().skip(older).map(|(_, l)| l).collect())
    }

    /// The rows that name a task are the daemon's (`captain/service/made.rs`).
    fn in_the_chat(&self, id: &str, approved: &str) -> Result<Vec<Said>> {
        query(
            &self.conn,
            &format!(
                "{UP}, tree(id, title) AS (
                   SELECT t.id, t.title FROM tasks t JOIN up ON t.id = up.id
                   WHERE t.parent_id IS NULL
                   UNION SELECT t.id, t.title FROM tasks t JOIN tree ON t.parent_id = tree.id
                 )
                 SELECT m.created_at, m.body, min(tree.title), min(CASE
                          WHEN made.body LIKE '% created' THEN 0
                          WHEN made.body LIKE '% changed' THEN 1 ELSE 2 END)
                 FROM tree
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
                let body: String = r.get(1).or_internal()?;
                let title: String = r.get(2).or_internal()?;
                let how: i64 = r.get(3).or_internal()?;
                let how = match how {
                    0 => format!("the task “{title}” comes from this"),
                    1 => format!("the task “{title}” was told of this"),
                    // Read together with something else.
                    _ => format!("perhaps for the task “{title}”"),
                };
                Ok((r.get(0).or_internal()?, line(&body, &how)))
            },
        )
    }

    /// Comments on the plan's text or on a task of it. One on the code is for the agent that wrote it.
    fn in_comments(&self, id: &str, approved: &str) -> Result<Vec<Said>> {
        query(
            &self.conn,
            &format!(
                "{UP}
                 SELECT c.created_at, c.body, h.quote FROM comments c
                 JOIN comment_threads h ON h.id = c.thread_id
                 WHERE h.root_id IN (SELECT id FROM up) AND h.field <> 'code'
                   AND c.author = 'user' AND c.created_at > ?2
                 ORDER BY c.created_at DESC, c.id DESC LIMIT {MOST}"
            ),
            &[&id, &approved],
            |r| {
                let body: String = r.get(1).or_internal()?;
                let quote: String = r.get(2).or_internal()?;
                let how = if quote.trim().is_empty() {
                    "a comment on the plan".to_owned()
                } else {
                    format!("a comment on “{}” in the plan", short(&quote, 100))
                };
                Ok((r.get(0).or_internal()?, line(&body, &how)))
            },
        )
    }

    /// Messages to the agents that lead the tasks above, and what the person typed in their terminals.
    fn to_leaders(&self, id: &str, approved: &str) -> Result<Vec<Said>> {
        let rows = query(
            &self.conn,
            &format!(
                "{UP}
                 SELECT e.ts, json_extract(e.payload, '$.text'), t.title FROM events e
                 JOIN tasks t ON t.id = e.entity_id
                 WHERE e.type = 'task.logged' AND e.entity_id IN (SELECT id FROM up)
                   AND e.entity_id <> ?1 AND e.actor = 'user' AND e.ts > ?2
                   AND json_extract(e.payload, '$.text') LIKE ?3
                 ORDER BY e.seq DESC LIMIT {MOST}"
            ),
            &[&id, &approved, &format!("{TYPED_MARK} leader %")],
            |r| {
                let note: String = r.get(1).or_internal()?;
                let title: String = r.get(2).or_internal()?;
                let said = note.split_once("): ").map(|(_, said)| said.to_owned());
                let how = format!("said to the agent that leads “{title}”");
                Ok((r.get(0).or_internal()?, said, how))
            },
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|(at, said, how)| Some((at, said.filter(|s| !only_go_on(s))?, how)))
            .map(|(at, said, how)| (at, line(&said, &how)))
            .collect())
    }

    /// What the person answered when an agent that leads a task above asked.
    fn answers_to_leaders(&self, id: &str, approved: &str) -> Result<Vec<Said>> {
        query(
            &self.conn,
            &format!(
                "{UP}
                 SELECT a.answered_at, a.answer, a.body FROM asks a
                 WHERE a.task_id IN (SELECT id FROM up) AND a.task_id <> ?1
                   AND a.kind = 'question' AND a.state = 'answered' AND a.closed_by = 'user'
                   AND a.answered_at > ?2 AND trim(coalesce(a.answer, '')) <> ''
                 ORDER BY a.answered_at DESC, a.id DESC LIMIT {MOST}"
            ),
            &[&id, &approved],
            |r| {
                let answer: String = r.get(1).or_internal()?;
                let asked: String = r.get(2).or_internal()?;
                let how = format!(
                    "their answer when an agent asked: “{}”",
                    short(as_asked(&asked), CHARS)
                );
                Ok((r.get(0).or_internal()?, line(&answer, &how)))
            },
        )
    }
}

fn line(said: &str, how: &str) -> String {
    format!("- “{}” ({how})", short(said, CHARS))
}

fn short(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let more = if js_len(&text) > most { "…" } else { "" };
    format!("{}{more}", js_prefix(&text, most))
}
