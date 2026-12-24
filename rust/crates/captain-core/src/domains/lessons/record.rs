//! What a finished tree left behind, as the text a model reads for lessons, and which trees wait to
//! be read. Only trees where something went wrong or the person said something are worth a model's
//! time: the rest is marked as read for free.

use rusqlite::Connection;
use serde::Deserialize;

use crate::domains::tasks::{load_task, subtree_ids};
use crate::error::OrInternal;
use crate::sql::{execute, query, select};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

/// The model reads about 25,000 tokens of record at most; the largest tree seen so far (26 tasks)
/// was cut there and its lessons were as good.
const MAX_RECORD: usize = 90_000;
/// Chat is kept from its end: the person's last word counts.
const MAX_CHAT: usize = 12_000;
/// A tree that cannot be read is given up after this many tries.
pub const MAX_TRIES: i64 = 3;

/// Notes about branches and pull requests: the task tool's own doings.
const NOISE: [&str; 7] = [
    "plan check started",
    "PR attached",
    "No PR for",
    "Pushed quoll/",
    "Pushed captain/",
    "The PR below",
    "Lessons:",
];

/// A finished top-level task nobody has read for lessons since it last changed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishedTree {
    pub id: String,
    pub title: String,
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRecord {
    pub text: String,
    /// When it was read before: what came since, out of `text`. The person has decided on the
    /// lessons of the rest, and nothing says which of them they dropped.
    pub fresh: Option<String>,
    /// Something happened, since it was last read, that a lesson could come from.
    pub telling: bool,
}

const UNREAD: &str = "t.parent_id IS NULL AND t.phase = 'approved'
    AND (t.intent = 'done' OR t.archived_at IS NOT NULL)
    AND (l.task_id IS NULL OR t.updated_at > l.looked_at)";

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", s.get(..at).unwrap_or(s)),
        None => s.to_owned(),
    }
}

/// Collects lines and notices what a lesson could come from.
struct Reader<'a> {
    conn: &'a Connection,
    since: &'a str,
    out: Vec<String>,
    fresh: Vec<String>,
    telling: bool,
}

type Row4 = (String, String, String, String);

impl Reader<'_> {
    fn rows(&self, sql: &str, id: &str) -> Result<Vec<Row4>> {
        query(self.conn, sql, &[&id], |r| {
            Ok((
                r.get(0).or_internal()?,
                r.get(1).or_internal()?,
                r.get(2).or_internal()?,
                r.get(3).or_internal()?,
            ))
        })
    }

    fn told(&mut self, at: &str, tells: bool) {
        self.telling |= tells && at > self.since;
    }

    fn add(&mut self, at: &str, line: String) {
        if at > self.since {
            self.fresh.push(line.clone());
        }
        self.out.push(line);
    }

    fn task(&mut self, id: &str) -> Result<()> {
        let t = load_task(self.conn, id)?;
        self.out.push(format!(
            "## TASK {}\nBrief: {}\nDone when: {}",
            t.title,
            clip(&t.brief, 900),
            clip(&t.acceptance, 900)
        ));
        self.log(id)?;
        self.checks(id)?;
        self.asks(id)?;
        self.comments(id)
    }

    fn log(&mut self, id: &str) -> Result<()> {
        for (at, actor, kind, text) in self.rows(
            "SELECT ts, actor, payload ->> '$.kind', payload ->> '$.text' FROM events
             WHERE type = 'task.logged' AND entity_id = ?1 ORDER BY seq",
            id,
        )? {
            if NOISE.iter().any(|n| text.starts_with(n)) || text.contains("browser screenshot") {
                continue;
            }
            let start: String = text.chars().take(90).collect();
            self.told(&at, start.contains("conflict"));
            let who = actor.split(':').next().unwrap_or_default();
            self.add(&at, format!("- LOG ({kind}, {who}): {}", clip(&text, 700)));
        }
        Ok(())
    }

    fn checks(&mut self, id: &str) -> Result<()> {
        for (at, result, count, summary) in self.rows(
            "SELECT created_at, result, coalesce(passed || '/' || total, ''), summary FROM verdicts
             WHERE task_id = ?1 AND result <> 'pass' ORDER BY created_at, id",
            id,
        )? {
            self.told(&at, true);
            let failed: Vec<&str> = summary
                .lines()
                .filter(|l| !l.starts_with("- [pass]"))
                .collect();
            let failed = clip(&failed.join("\n"), 800);
            self.add(&at, format!("- CHECK {result} {count}: {failed}"));
        }
        Ok(())
    }

    fn asks(&mut self, id: &str) -> Result<()> {
        for (at, what, body, answer) in self.rows(
            "SELECT coalesce(answered_at, created_at), kind || ' to ' || route_to, body,
                    coalesce(answer, close_reason, '')
             FROM asks WHERE task_id = ?1 ORDER BY created_at, id",
            id,
        )? {
            let answer = clip(&answer, 500);
            // The failed check itself is above.
            if what.starts_with("verify_fail") {
                self.add(&at, format!("- ANSWER TO THE FAILED CHECK: {answer}"));
                continue;
            }
            self.told(&at, what == "question to user" && !answer.is_empty());
            let what = what.split(':').next().unwrap_or_default();
            self.add(
                &at,
                format!("- ASK ({what}): {}\n  ANSWER: {answer}", clip(&body, 500)),
            );
        }
        Ok(())
    }

    fn comments(&mut self, id: &str) -> Result<()> {
        for (at, author, quote, body) in self.rows(
            "SELECT c.created_at, c.author, t.quote, c.body FROM comments c
             JOIN comment_threads t ON t.id = c.thread_id
             WHERE t.task_id = ?1 ORDER BY c.created_at, c.id",
            id,
        )? {
            let person = author == "user";
            self.told(&at, person);
            let who = if person { "the person" } else { "an agent" };
            let (quote, body) = (clip(&quote, 60), clip(&body, 350));
            self.add(&at, format!("- COMMENT by {who} on \"{quote}\": {body}"));
        }
        Ok(())
    }

    /// The person's words to Captain while the tree was worked on, the newest that fit, oldest
    /// first. They count for a tree read the first time: what comes later is mostly about others.
    fn chat(&mut self, root: &str) -> Result<String> {
        let said = self.rows(
            "SELECT m.created_at, m.body, '', '' FROM captain_messages m JOIN tasks t ON t.id = ?1
             WHERE m.origin = 'user' AND m.kind = 'user_text'
               AND m.created_at BETWEEN t.created_at AND t.updated_at
             ORDER BY m.created_at DESC, m.id DESC",
            root,
        )?;
        self.telling |= self.since.is_empty() && !said.is_empty();
        let mut left = MAX_CHAT;
        let mut lines = Vec::new();
        for (_, body, _, _) in said {
            let line = format!("- {}", clip(&body, 300));
            let Some(rest) = left.checked_sub(line.len()) else {
                break;
            };
            left = rest;
            lines.push(line);
        }
        lines.reverse();
        Ok(lines.join("\n"))
    }
}

/// `root` has been read, with what it held at `at`.
pub(super) fn mark_read(conn: &Connection, root: &str, at: &str) -> Result<()> {
    execute(
        conn,
        "INSERT INTO lesson_looks (task_id, looked_at) VALUES (?1, ?2)
         ON CONFLICT(task_id) DO UPDATE SET looked_at = excluded.looked_at, tries = 0",
        &[&root, &at],
    )
    .map(drop)
}

impl Core {
    /// Finished trees to read, oldest first, that have not changed since `settled`.
    pub fn lesson_unread(&self, settled: &str) -> Result<Vec<FinishedTree>> {
        select(
            &self.conn,
            &format!(
                "SELECT t.id, t.title, t.archived_at FROM tasks t
                 LEFT JOIN lesson_looks l ON l.task_id = t.id
                 WHERE {UNREAD} AND t.updated_at <= ?1 ORDER BY t.updated_at, t.id"
            ),
            &[&settled],
        )
    }

    pub fn lesson_record(&self, root: &str) -> Result<TreeRecord> {
        let since: Vec<String> = query(
            &self.conn,
            "SELECT looked_at FROM lesson_looks WHERE task_id = ?1",
            &[&root],
            |r| r.get(0).or_internal(),
        )?;
        let mut r = Reader {
            conn: &self.conn,
            since: since.first().map_or("", String::as_str),
            out: Vec::new(),
            fresh: Vec::new(),
            telling: false,
        };
        for id in subtree_ids(&self.conn, root)? {
            r.task(&id)?;
        }
        let chat = r.chat(root)?;
        let text = format!(
            "{}\n\n# What the person wrote in the chat meanwhile (may be about other tasks)\n{chat}",
            clip(&r.out.join("\n"), MAX_RECORD)
        );
        let again = !r.since.is_empty();
        Ok(TreeRecord {
            text,
            fresh: again.then(|| clip(&r.fresh.join("\n"), MAX_RECORD)),
            telling: r.telling,
        })
    }

    /// The model gave nothing usable. True once the tree is given up, and so counts as read.
    pub fn lesson_read_failed(&mut self, ctx: &Ctx, root: &str) -> Result<CommandOutput<bool>> {
        self.command("lesson.read_failed", ctx, &root, |tx| {
            // '' is before everything: still unread.
            execute(
                tx.conn,
                "INSERT INTO lesson_looks (task_id, looked_at, tries) VALUES (?1, '', 1)
                 ON CONFLICT(task_id) DO UPDATE SET tries = tries + 1",
                &[&root],
            )?;
            let over = query(
                tx.conn,
                "SELECT 1 FROM lesson_looks WHERE task_id = ?1 AND tries >= ?2",
                &[&root, &MAX_TRIES],
                |_| Ok(()),
            )?;
            if !over.is_empty() {
                mark_read(tx.conn, root, tx.now())?;
            }
            Ok(!over.is_empty())
        })
    }

    /// While lessons are off, what finishes counts as read: turning them on is about what comes
    /// after.
    pub fn lesson_pass_over(&mut self, ctx: &Ctx) -> Result<CommandOutput<()>> {
        self.command("lesson.pass_over", ctx, &(), |tx| {
            execute(
                tx.conn,
                &format!(
                    "INSERT INTO lesson_looks (task_id, looked_at)
                     SELECT t.id, ?1 FROM tasks t LEFT JOIN lesson_looks l ON l.task_id = t.id
                     WHERE {UNREAD}
                     ON CONFLICT(task_id) DO UPDATE SET looked_at = excluded.looked_at, tries = 0"
                ),
                &[&tx.now()],
            )
            .map(drop)
        })
    }
}
