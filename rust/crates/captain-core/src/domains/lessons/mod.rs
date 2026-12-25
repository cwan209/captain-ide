//! What finished tasks taught, for later tasks in the same repository. What the
//! daemon notes is kept from the start and the person drops what they do not want (Luke 12/24);
//! until then it waited for them (`proposed`), and what waited still does. No agent may keep,
//! reword or drop one: a wrong lesson steers every later task.
//!
//! A dropped lesson leaves nothing behind: its row goes, and its events with it, as a deleted
//! task's do (§5.9).

mod record;
mod tidy;

pub use record::{FinishedTree, MAX_TRIES, TreeRecord};
pub use tidy::Removal;

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::domains::tasks::load_task;
use crate::error::{ErrorExt, OrInternal, forbidden, internal};
use crate::sql::{Obj, execute, object, query, resolve_id, select, select_one, to_obj};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

/// A lesson (wire `Lesson`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lesson {
    pub id: String,
    pub repo: String,
    /// `rule`, `pitfall`, `fact` or `script`.
    pub kind: String,
    pub title: String,
    pub body: String,
    pub evidence: String,
    /// `kept`, or later tasks do not get it: `proposed` waits for the person, `removed` was taken
    /// out by the weekly tidy-up.
    pub state: String,
    pub task_id: String,
    pub task_title: String,
    pub created_at: String,
    pub updated_at: String,
    /// The person kept, reworded or brought it back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_person: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewLesson {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub evidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposeParams {
    pub task_id: String,
    pub repo: String,
    /// When its record was taken: what happens to the tree after that is read another time.
    pub read_at: String,
    /// None is an answer too: the tree counts as read.
    pub lessons: Vec<NewLesson>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LessonListParams {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    /// Only those the agents of this task got.
    #[serde(default)]
    pub given_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeepParams {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LessonRef {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lessons {
    pub items: Vec<Lesson>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub lesson: Lesson,
}

const SELECT: &str = "SELECT id, repo, kind, title, body, evidence, state, task_id, task_title, \
                      created_at, updated_at, by_person, removed_why FROM lessons";

/// Insert or overwrite from the full row (commands and replay alike).
fn put(conn: &Connection, l: &Lesson) -> Result<()> {
    execute(
        conn,
        "INSERT INTO lessons (id, repo, kind, title, body, evidence, state, task_id, task_title,
                              created_at, updated_at, by_person, removed_why)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(id) DO UPDATE SET title = excluded.title, body = excluded.body,
           state = excluded.state, updated_at = excluded.updated_at,
           by_person = excluded.by_person, removed_why = excluded.removed_why",
        &[
            &l.id,
            &l.repo,
            &l.kind,
            &l.title,
            &l.body,
            &l.evidence,
            &l.state,
            &l.task_id,
            &l.task_title,
            &l.created_at,
            &l.updated_at,
            &l.by_person,
            &l.removed_why,
        ],
    )
    .map(drop)
}

fn write(tx: &mut Tx<'_>, event: &str, l: &Lesson) -> Result<()> {
    put(tx.conn, l)?;
    let payload = object(json!({ "lesson": to_obj(l)? }));
    tx.emit(event, "lesson", &l.id, payload).map(drop)
}

fn erase(tx: &mut Tx<'_>, id: &str) -> Result<()> {
    execute(
        tx.conn,
        "DELETE FROM events WHERE entity = 'lesson' AND entity_id = ?1",
        &[&id],
    )?;
    execute(
        tx.conn,
        "DELETE FROM lessons_given WHERE lesson_id = ?1",
        &[&id],
    )?;
    execute(tx.conn, "DELETE FROM lessons WHERE id = ?1", &[&id])?;
    tx.emit("lesson.dropped", "lesson", id, Obj::new())
        .map(drop)
}

/// A task subtree is being deleted: what the person has not kept goes with it, and what they kept
/// does when they say so. How many they had kept.
pub(crate) fn forget_tasks(tx: &mut Tx<'_>, tasks_json: &str, kept_too: bool) -> Result<i64> {
    let of: Vec<(String, bool)> = query(
        tx.conn,
        "SELECT id, state = 'kept' FROM lessons
         WHERE task_id IN (SELECT value FROM json_each(?1)) ORDER BY id",
        &[&tasks_json],
        |r| Ok((r.get(0).or_internal()?, r.get(1).or_internal()?)),
    )?;
    let mut kept = 0;
    for (id, is_kept) in of {
        kept += i64::from(is_kept);
        if kept_too || !is_kept {
            erase(tx, &id)?;
        }
    }
    for table in ["lesson_looks", "lessons_given"] {
        execute(
            tx.conn,
            &format!("DELETE FROM {table} WHERE task_id IN (SELECT value FROM json_each(?1))"),
            &[&tasks_json],
        )?;
    }
    Ok(kept)
}

/// Rebuild from one `lesson.*` event.
pub(crate) fn replay(conn: &Connection, kind: &str, id: &str, p: &Obj) -> Result<()> {
    match kind {
        "lesson.proposed" | "lesson.kept" | "lesson.removed" => {
            let row = p
                .get("lesson")
                .cloned()
                .ok_or_else(|| internal("event payload has no lesson"))?;
            put(conn, &serde_json::from_value(row).or_internal()?)
        }
        "lesson.dropped" => execute(conn, "DELETE FROM lessons WHERE id = ?1", &[&id]).map(drop),
        other => Err(internal(format!("no replay for {other}"))),
    }
}

fn only_the_person(ctx: &Ctx) -> Result<()> {
    if ctx.actor != "user" {
        return Err(
            forbidden("only the person decides which lessons later tasks get")
                .hint("they do it in the app's library, or with capi lesson keep"),
        );
    }
    Ok(())
}

impl Core {
    /// Those waiting for the person first, then the newest. What the tidy-up removed only when
    /// asked for: an older app would show it as kept.
    pub fn lesson_list(&self, p: &LessonListParams) -> Result<Lessons> {
        let given_to = p
            .given_to
            .as_deref()
            .map(|id| resolve_id(&self.conn, IdKind::Task, id))
            .transpose()?;
        let items = select(
            &self.conn,
            &format!(
                "{SELECT} WHERE state IS coalesce(?1, nullif(state, 'removed')) AND (?2 IS NULL OR repo = ?2)
                 AND (?3 IS NULL
                      OR id IN (SELECT lesson_id FROM lessons_given WHERE task_id = ?3))
                 ORDER BY state = 'kept', created_at DESC, id DESC"
            ),
            &[&p.state, &p.repo, &given_to],
        )?;
        Ok(Lessons { items })
    }

    pub fn lesson_propose(
        &mut self,
        ctx: &Ctx,
        p: &ProposeParams,
    ) -> Result<CommandOutput<Lessons>> {
        self.command("lesson.propose", ctx, p, |tx| {
            let task = load_task(tx.conn, &p.task_id)?;
            record::mark_read(tx.conn, &task.id, &p.read_at)?;
            let mut items = Vec::new();
            for new in &p.lessons {
                let l = Lesson {
                    id: tx.new_id(IdKind::Lesson)?,
                    repo: p.repo.clone(),
                    kind: new.kind.clone(),
                    title: new.title.clone(),
                    body: new.body.clone(),
                    evidence: new.evidence.clone(),
                    state: "kept".into(),
                    task_id: task.id.clone(),
                    task_title: task.title.clone(),
                    created_at: tx.now().to_owned(),
                    updated_at: tx.now().to_owned(),
                    by_person: false,
                    removed_why: None,
                };
                write(tx, "lesson.proposed", &l)?;
                items.push(l);
            }
            Ok(Lessons { items })
        })
    }

    /// The agents of a task are about to get these.
    pub fn lesson_give(
        &mut self,
        ctx: &Ctx,
        task_id: &str,
        lessons: &[String],
    ) -> Result<CommandOutput<()>> {
        self.command("lesson.give", ctx, &(task_id, lessons), |tx| {
            for id in lessons {
                execute(
                    tx.conn,
                    "INSERT OR IGNORE INTO lessons_given (task_id, lesson_id, given_at)
                     SELECT t.id, l.id, ?3 FROM tasks t, lessons l WHERE t.id = ?1 AND l.id = ?2",
                    &[&task_id, id, &tx.now()],
                )?;
            }
            Ok(())
        })
    }

    pub fn lesson_keep(&mut self, ctx: &Ctx, p: &KeepParams) -> Result<CommandOutput<Kept>> {
        only_the_person(ctx)?;
        self.command("lesson.keep", ctx, p, |tx| {
            let id = resolve_id(tx.conn, IdKind::Lesson, &p.id)?;
            let mut lesson: Lesson =
                select_one(tx.conn, &format!("{SELECT} WHERE id = ?1"), &[&id])?
                    .ok_or_else(|| internal("lesson row vanished"))?;
            let before = lesson.clone();
            "kept".clone_into(&mut lesson.state);
            lesson.by_person = true;
            lesson.removed_why = None;
            if let Some(t) = &p.title {
                t.trim().clone_into(&mut lesson.title);
            }
            if let Some(b) = &p.body {
                b.trim().clone_into(&mut lesson.body);
            }
            if lesson != before {
                tx.now().clone_into(&mut lesson.updated_at);
                write(tx, "lesson.kept", &lesson)?;
            }
            Ok(Kept { lesson })
        })
    }

    pub fn lesson_drop(&mut self, ctx: &Ctx, p: &LessonRef) -> Result<CommandOutput<LessonRef>> {
        only_the_person(ctx)?;
        self.command("lesson.drop", ctx, p, |tx| {
            let id = resolve_id(tx.conn, IdKind::Lesson, &p.id)?;
            erase(tx, &id)?;
            Ok(LessonRef { id })
        })
    }
}
