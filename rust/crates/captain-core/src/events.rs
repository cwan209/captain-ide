//! Reading the event log (§5.1) and rebuilding state from it.

use captain_protocol::IdKind;
use rusqlite::Connection;
use rusqlite::types::Value as SqlValue;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{OrInternal, internal, validation};
use crate::sql::{Obj, execute, insert_row, query, resolve_id, to_columns, update_row};
use crate::tx::{Event, parse_payload};
use crate::{Core, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadEventsParams {
    /// Exclusive: events with seq > since.
    pub since: i64,
    /// Default 1000.
    pub limit: Option<i64>,
    pub actor: Option<String>,
    pub entity: Option<String>,
    pub entity_id: Option<String>,
}

/// `events.tail` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailResult {
    pub events: Vec<Event>,
    pub next_since: i64,
}

fn event_from_row(r: &rusqlite::Row<'_>) -> Result<Event> {
    let payload: String = r.get(6).or_internal()?;
    Ok(Event {
        seq: r.get(0).or_internal()?,
        ts: r.get(1).or_internal()?,
        actor: r.get(2).or_internal()?,
        kind: r.get(3).or_internal()?,
        entity: r.get(4).or_internal()?,
        entity_id: r.get(5).or_internal()?,
        payload: parse_payload(&payload)?,
        cmd_id: r.get(7).or_internal()?,
    })
}

pub(crate) fn read_events(conn: &Connection, p: &ReadEventsParams) -> Result<Vec<Event>> {
    let mut sql = String::from(
        "SELECT seq, ts, actor, type, entity, entity_id, payload, cmd_id FROM events WHERE seq > ?1",
    );
    if p.actor.is_some() {
        sql.push_str(" AND actor = ?3");
    }
    if p.entity.is_some() {
        sql.push_str(" AND entity = ?4");
    }
    if p.entity_id.is_some() {
        sql.push_str(" AND entity_id = ?5");
    }
    sql.push_str(" ORDER BY seq LIMIT ?2");
    let mut stmt = conn.prepare_cached(&sql).or_internal()?;
    // Unused numbered parameters still have to be bound: bind them all.
    let args = [
        SqlValue::Integer(p.since),
        SqlValue::Integer(p.limit.unwrap_or(1000)),
        p.actor.clone().map_or(SqlValue::Null, SqlValue::Text),
        p.entity.clone().map_or(SqlValue::Null, SqlValue::Text),
        p.entity_id.clone().map_or(SqlValue::Null, SqlValue::Text),
    ];
    let n = stmt.parameter_count();
    let mut rows = stmt
        .query(rusqlite::params_from_iter(args.iter().take(n)))
        .or_internal()?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().or_internal()? {
        out.push(event_from_row(row)?);
    }
    Ok(out)
}

/// The id kind an id's prefix names (protocol `kindOf`).
fn kind_of(id: &str) -> Option<IdKind> {
    let (p, _) = id.split_once('_')?;
    IdKind::ALL.into_iter().find(|k| k.prefix() == p)
}

impl Core {
    /// Oldest first. A client resumes by passing the last seq it saw.
    pub fn read_events(&self, p: &ReadEventsParams) -> Result<Vec<Event>> {
        read_events(&self.conn, p)
    }

    pub fn last_seq(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT coalesce(max(seq), 0) FROM events", [], |r| r.get(0))
            .or_internal()
    }

    /// `events.tail`. An entityId fragment is resolved through its prefix (t_, r_, a_).
    pub fn events_tail(&self, p: &TailParams) -> Result<TailResult> {
        let since = p.since.unwrap_or(0);
        let entity_id = match &p.entity_id {
            None => None,
            Some(id) => {
                let kind =
                    kind_of(id).ok_or_else(|| validation(format!("unknown id kind: {id}")))?;
                Some(resolve_id(&self.conn, kind, id)?)
            }
        };
        let events = read_events(
            &self.conn,
            &ReadEventsParams {
                since,
                limit: Some(p.limit.unwrap_or(200)),
                actor: p.actor.clone(),
                entity: p.entity.clone(),
                entity_id,
            },
        )?;
        let next_since = events.last().map_or(since, |e| e.seq);
        Ok(TailResult { events, next_since })
    }

    /// Who created an entity (its `*.created` event's actor); None when unknown.
    pub fn creator_of(&self, entity: &str, entity_id: &str) -> Result<Option<String>> {
        let v = crate::sql::scalar(
            &self.conn,
            "SELECT actor FROM events WHERE entity = ?1 AND entity_id = ?2 AND type = ?3 ORDER BY seq LIMIT 1",
            &[&entity, &entity_id, &format!("{entity}.created")],
        )?;
        Ok(v.as_str().map(str::to_owned))
    }

    /// How many events of a type an actor has written (agent limits, §10.4).
    pub fn count_events_by(&self, kind: &str, actor: &str) -> Result<i64> {
        self.conn
            .query_row(
                "SELECT count(*) FROM events WHERE type = ?1 AND actor = ?2",
                [kind, actor],
                |r| r.get(0),
            )
            .or_internal()
    }

    /// Whether a task went from draft to approved: a plan was approved for it. A top-level task
    /// created approved is a card the person runs; one approved as a plan runs on its own (§13).
    pub fn approved_from_draft(&self, task_id: &str) -> Result<bool> {
        let v = crate::sql::scalar(
            &self.conn,
            "SELECT 1 FROM events WHERE entity = 'task' AND entity_id = ?1 AND type = 'task.updated'
               AND json_extract(payload, '$.before.phase') = 'draft'
               AND json_extract(payload, '$.after.phase') = 'approved' LIMIT 1",
            &[&task_id],
        )?;
        Ok(!v.is_null())
    }

    /// Whether the task ever had an approved subtask, also one archived or moved away since: its
    /// work was given to subtasks, not to a worker of its own. A deleted one counts when it had
    /// run (the tombstone names the parent for its cost).
    pub fn had_approved_subtask(&self, task_id: &str) -> Result<bool> {
        let v = crate::sql::scalar(
            &self.conn,
            "SELECT 1 WHERE EXISTS (SELECT 1 FROM tasks WHERE parent_id = ?1 AND phase = 'approved')
               OR EXISTS (SELECT 1 FROM events WHERE type = 'task.deleted'
                   AND json_extract(payload, '$.costTaskId') = ?1)
               OR EXISTS (SELECT 1 FROM events k JOIN events p ON p.entity = 'task' AND p.entity_id = k.entity_id
                   WHERE k.entity = 'task'
                     AND (json_extract(k.payload, '$.task.parentId') = ?1
                          OR json_extract(k.payload, '$.after.parentId') = ?1)
                     AND (json_extract(p.payload, '$.task.phase') = 'approved'
                          OR json_extract(p.payload, '$.after.phase') = 'approved'))",
            &[&task_id],
        )?;
        Ok(!v.is_null())
    }

    /// Whether someone other than the daemon reopened a task (done or cancelled back to todo) or
    /// resumed it or an ancestor (blocked back to todo: a paused tree, #663), or took either out of
    /// the archive (its runs were stopped for that, D16), after the run was created. A task's agents start at most once (§13), so an ended run otherwise holds the task
    /// for good; a person reopening or resuming it is the person asking for the work again (#254).
    pub fn reopened_since_run(&self, task_id: &str, run_id: &str) -> Result<bool> {
        let v = crate::sql::scalar(
            &self.conn,
            "WITH RECURSIVE up(id) AS (
                 SELECT ?1
                 UNION SELECT t.parent_id FROM tasks t JOIN up ON t.id = up.id
                 WHERE t.parent_id IS NOT NULL)
             SELECT 1 FROM events WHERE entity = 'task' AND entity_id IN (SELECT id FROM up)
               AND actor <> 'system'
               AND (type = 'task.unarchived' OR
                    (type = 'task.updated'
                     AND json_extract(payload, '$.before.intent') IN ('done', 'cancelled', 'blocked')
                     AND json_extract(payload, '$.after.intent') = 'todo'))
               AND seq > coalesce((SELECT seq FROM events
                                   WHERE entity = 'run' AND entity_id = ?2 AND type = 'run.created'), 0)
             LIMIT 1",
            &[&task_id, &run_id],
        )?;
        Ok(!v.is_null() || self.sent_back_after_run(task_id, run_id)?)
    }

    /// Whether the person or an agent above took the task out of its check after the run had ended.
    /// Its leader had stopped the worker first, set all four tasks back to todo, and this one stood
    /// still while the finished three went on (real Claude, 12/25). Not its own agents: the daemon
    /// answers those. An agent the person stopped stays stopped.
    fn sent_back_after_run(&self, task_id: &str, run_id: &str) -> Result<bool> {
        let v = crate::sql::scalar(
            &self.conn,
            "SELECT 1 FROM events e WHERE e.entity = 'task' AND e.entity_id = ?1
               AND e.type = 'task.updated' AND e.actor <> 'system'
               AND json_extract(e.payload, '$.before.intent') = 'verify'
               AND json_extract(e.payload, '$.after.intent') = 'todo'
               AND e.seq > (SELECT max(seq) FROM events
                             WHERE entity = 'run' AND entity_id = ?2 AND type = 'run.ended')
               AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.task_id = ?1 AND e.actor = 'run:' || r.id)
               AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.id = ?2 AND r.last_signal = 'person:stop')
             LIMIT 1",
            &[&task_id, &run_id],
        )?;
        Ok(!v.is_null())
    }

    /// Whether a subtask was finished under the task, or the task came out of the archive, after
    /// its own last status change; or that change was someone resuming it (blocked back to todo:
    /// paused with every subtask done, a tree stood still for good, 12/23), or taking back that it
    /// was cancelled before it was done (in the middle of its check, C28). Or the subtask that opened
    /// the done task again was cancelled: its leader had ended with the task, and nobody had it
    /// checked (real Claude, 12/26). One that was finished elsewhere and moved in later doesn't
    /// count, nor does a tree the person took up again with nothing new done in it.
    pub fn news_since_last_status(&self, task_id: &str) -> Result<bool> {
        let v = crate::sql::scalar(
            &self.conn,
            "WITH ev AS (
                 SELECT seq, entity_id, type, actor,
                        coalesce(json_extract(payload, '$.before.intent'), '') AS was,
                        coalesce(json_extract(payload, '$.after.intent'), '') AS now
                 FROM events WHERE entity = 'task' AND
                   (entity_id = ?1 OR entity_id IN (SELECT id FROM tasks WHERE parent_id = ?1)))
             SELECT 1 FROM ev e
             WHERE ((e.entity_id = ?1 AND e.type = 'task.unarchived')
                    OR (e.entity_id = ?1 AND e.type = 'task.updated' AND e.actor <> 'system'
                        AND e.was = 'blocked' AND e.now = 'todo')
                    OR (e.entity_id = ?1 AND e.type = 'task.updated' AND e.actor <> 'system'
                        AND e.was = 'cancelled' AND e.now = 'todo'
                        AND (SELECT c.was FROM ev c WHERE c.entity_id = ?1 AND c.now = 'cancelled'
                               AND c.was <> 'cancelled' AND c.type = 'task.updated' AND c.seq < e.seq
                             ORDER BY c.seq DESC LIMIT 1) <> 'done')
                    OR (e.entity_id <> ?1 AND e.type = 'task.updated' AND e.now = 'done' AND e.was <> 'done'
                        AND NOT EXISTS (SELECT 1 FROM ev m WHERE m.entity_id = e.entity_id
                                        AND m.type = 'task.moved' AND m.seq > e.seq))
                    OR (e.entity_id <> ?1 AND e.type = 'task.updated' AND e.now = 'cancelled'
                        AND e.was NOT IN ('done', 'cancelled')
                        AND (SELECT o.was FROM ev o WHERE o.entity_id = ?1 AND o.type = 'task.updated'
                               AND o.was <> o.now ORDER BY o.seq DESC LIMIT 1) = 'done'))
               AND e.seq >= coalesce((SELECT max(seq) FROM ev o WHERE o.entity_id = ?1
                                     AND o.type = 'task.updated' AND o.was <> o.now), 0)
             LIMIT 1",
            &[&task_id],
        )?;
        Ok(!v.is_null())
    }

    /// Tasks an actor created since a time that started approved (Captain's limit, §10.4).
    pub fn count_approved_created_since(&self, actor: &str, since: &str) -> Result<i64> {
        self.conn
            .query_row(
                "SELECT count(*) FROM events WHERE type = 'task.created' AND actor = ?1 AND ts >= ?2
                   AND json_extract(payload, '$.task.phase') = 'approved'",
                [actor, since],
                |r| r.get(0),
            )
            .or_internal()
    }

    /// Tasks an actor created after a time, in any phase (a worker's or leader's limit, §10.4).
    pub fn count_created_since(&self, actor: &str, since: &str) -> Result<i64> {
        self.conn
            .query_row(
                "SELECT count(*) FROM events WHERE type = 'task.created' AND actor = ?1 AND ts >= ?2",
                [actor, since],
                |r| r.get(0),
            )
            .or_internal()
    }

    /// When the plan of the tree holding `task_id` was last approved; `None` for one that never
    /// was a draft.
    pub fn tree_approved_at(&self, task_id: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "WITH RECURSIVE up(id) AS (
                     SELECT ?1
                     UNION SELECT t.parent_id FROM tasks t JOIN up ON t.id = up.id
                     WHERE t.parent_id IS NOT NULL)
                 SELECT max(e.ts) FROM events e JOIN tasks t ON t.id = e.entity_id
                 WHERE e.entity = 'task' AND e.type = 'task.updated'
                   AND t.id IN (SELECT id FROM up) AND t.parent_id IS NULL
                   AND json_extract(e.payload, '$.before.phase') = 'draft'
                   AND json_extract(e.payload, '$.after.phase') = 'approved'",
                [task_id],
                |r| r.get(0),
            )
            .or_internal()
    }

    /// When the person last answered something `actor` asked, or, for Captain, last wrote to it.
    pub fn person_last_told(&self, actor: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT max(at) FROM (
                   SELECT max(answered_at) AS at FROM asks
                    WHERE state = 'answered' AND closed_by = 'user' AND author = ?1
                   UNION ALL
                   SELECT max(created_at) FROM captain_messages
                    WHERE origin = 'user' AND kind = 'user_text' AND ?1 = 'captain')",
                [actor],
                |r| r.get(0),
            )
            .or_internal()
    }

    /// Rebuild state tables from the event log (§5.1) into this empty, migrated database.
    ///
    /// Deliberately not rebuilt: run tokens (secrets never enter the log) and the liveness columns
    /// written by `run.touch`, which are not history; neither are crash counting in `meta` and the
    /// worktrees table.
    pub fn replay(&mut self, events: &[Event]) -> Result<()> {
        // A surviving row's early events can name rows a later task.delete removed. Only the end
        // state has to be consistent, so foreign keys are checked once at the end.
        self.conn
            .execute_batch("PRAGMA foreign_keys = OFF")
            .or_internal()?;
        let out = (|| {
            let tx = self.conn.transaction().or_internal()?;
            for e in events {
                apply(&tx, e)?;
            }
            let broken = query(&tx, "PRAGMA foreign_key_check", &[], |_| Ok(()))?;
            if !broken.is_empty() {
                return Err(internal(format!(
                    "replay left {} dangling reference(s)",
                    broken.len()
                )));
            }
            tx.commit().or_internal()
        })();
        self.conn
            .execute_batch("PRAGMA foreign_keys = ON")
            .or_internal()?;
        out
    }
}

fn obj<'a>(p: &'a Obj, key: &str) -> Result<&'a Obj> {
    p.get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| internal(format!("event payload has no object {key}")))
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn opt_text(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn json_text(v: Option<&Value>) -> String {
    v.cloned().unwrap_or(Value::Null).to_string()
}

use crate::domains::{asks, captain, comments, runs, tasks, verdicts};

#[allow(clippy::too_many_lines, clippy::match_same_arms)]
fn apply(conn: &Connection, e: &Event) -> Result<()> {
    let p = &e.payload;
    match e.kind.as_str() {
        "task.created" => insert_row(conn, "tasks", &tasks::columns(obj(p, "task")?)?),
        "task.updated" | "task.moved" => update_row(
            conn,
            "tasks",
            &e.entity_id,
            &tasks::columns(obj(p, "after")?)?,
        ),
        "task.deps_changed" => {
            let one = |key: &str| p.get(key).and_then(Value::as_object);
            let set = one("waits").or_else(|| one("merged")).or_else(|| one("handed"));
            let (added, dep) = match one("added").or(set) {
                Some(d) => (true, d),
                None => (false, obj(p, "removed")?),
            };
            let from = text(dep.get("blockerId"));
            let to = text(dep.get("blockedId"));
            if !added {
                let sql = "DELETE FROM task_deps WHERE blocker_id = ?1 AND blocked_id = ?2";
                return execute(conn, sql, &[&from, &to]).map(drop);
            }
            let until = dep.get("untilMerged").and_then(Value::as_bool);
            let handed = dep.get("handedOn").and_then(Value::as_bool);
            let sql = if set.is_some() {
                "UPDATE task_deps SET until_merged = ?3, handed_on = ?4
                   WHERE blocker_id = ?1 AND blocked_id = ?2"
            } else {
                "INSERT INTO task_deps (blocker_id, blocked_id, until_merged, handed_on)
                   VALUES (?1, ?2, ?3, ?4)"
            };
            execute(conn, sql, &[&from, &to, &until, &handed]).map(drop)
        }
        "task.archived" | "task.unarchived" => {
            let archived_at = if e.kind == "task.archived" {
                opt_text(p.get("archivedAt"))
            } else {
                None
            };
            let ids = p
                .get("ids")
                .and_then(Value::as_array)
                .ok_or_else(|| internal(format!("{}: ids is not a list", e.kind)))?;
            for id in ids {
                execute(
                    conn,
                    "UPDATE tasks SET archived_at = ?1, version = version + 1, updated_at = ?2 WHERE id = ?3",
                    &[&archived_at, &e.ts, &text(Some(id))],
                )?;
            }
            Ok(())
        }
        // A pick is recorded for history; the moves and archives it caused are their own events.
        // A delete is the tombstone: the subtree's own events were purged with it.
        "task.logged" | "plan.picked" | "task.deleted" | "source.observed"
        | "subscription.fired" => Ok(()),
        k if k.starts_with("trial.") => crate::domains::trials::replay(conn, k, p),
        k if k.starts_with("wiki.") || k.starts_with("artifact.") => {
            crate::domains::wiki::replay(conn, k, p)
        }
        k if k.starts_with("lesson.") => crate::domains::lessons::replay(conn, k, &e.entity_id, p),
        "plan.prose_set" => execute(
            conn,
            "INSERT INTO plans (task_id, prose, version, updated_at, parts, mockup)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(task_id) DO UPDATE SET prose = excluded.prose, version = excluded.version,
               updated_at = excluded.updated_at, parts = excluded.parts,
               mockup = excluded.mockup",
            &[
                &e.entity_id,
                &text(p.get("prose")),
                &p.get("version").and_then(Value::as_i64),
                &text(p.get("updatedAt")),
                &opt_text(p.get("parts")),
                &opt_text(p.get("mockup")),
            ],
        )
        .map(drop),
        "comment.added" => {
            insert_row(
                conn,
                "comment_threads",
                &comments::thread_columns(obj(p, "thread")?)?,
            )?;
            insert_row(
                conn,
                "comments",
                &to_columns(obj(p, "comment")?, comments::COMMENT_COLUMNS)?,
            )
        }
        "comment.replied" => {
            let c = obj(p, "comment")?;
            insert_row(conn, "comments", &to_columns(c, comments::COMMENT_COLUMNS)?)?;
            execute(
                conn,
                "UPDATE comment_threads SET updated_at = ?1 WHERE id = ?2",
                &[&text(c.get("createdAt")), &text(p.get("threadId"))],
            )
            .map(drop)
        }
        // A split or a merge carried it to another task.
        "comment.reopened" if p.get("thread").is_some() => update_row(
            conn,
            "comment_threads",
            &text(p.get("threadId")),
            &comments::thread_columns(obj(p, "thread")?)?,
        ),
        "comment.resolved" | "comment.reopened" => execute(
            conn,
            "UPDATE comment_threads SET state = ?1, updated_at = ?2 WHERE id = ?3",
            &[
                &text(p.get("state")),
                &text(p.get("updatedAt")),
                &text(p.get("threadId")),
            ],
        )
        .map(drop),
        "run.created" => {
            let mut cols = to_columns(obj(p, "run")?, runs::COLUMNS)?;
            cols.retain(|(c, _)| c != "run_token");
            cols.push(("run_token".into(), SqlValue::Text(String::new())));
            insert_row(conn, "runs", &cols)
        }
        "run.started" | "run.state_changed" | "run.updated" | "run.usage" | "run.ended" => {
            update_row(
                conn,
                "runs",
                &e.entity_id,
                &to_columns(obj(p, "after")?, runs::COLUMNS)?,
            )
        }
        "ask.created" => {
            let mut a = obj(p, "ask")?.clone();
            if let Some(Value::String(r)) = p.get("requestId") {
                a.insert("requestId".into(), Value::String(r.clone()));
            }
            // The column holds the list as JSON text, as `ask_create` writes it.
            if let Some(o) = a.remove("options") {
                a.insert("options".into(), Value::String(o.to_string()));
            }
            insert_row(conn, "asks", &to_columns(&a, asks::COLUMNS)?)
        }
        "ask.answered" | "ask.dismissed" | "ask.routed" => update_row(
            conn,
            "asks",
            &e.entity_id,
            &to_columns(obj(p, "after")?, asks::COLUMNS)?,
        ),
        "captain.message_added" => insert_row(
            conn,
            "captain_messages",
            &to_columns(obj(p, "message")?, captain::MESSAGE_COLUMNS)?,
        ),
        "task.verdict_recorded" => insert_row(
            conn,
            "verdicts",
            &to_columns(obj(p, "verdict")?, verdicts::COLUMNS)?,
        ),
        "captain.checkpointed" => insert_row(
            conn,
            "checkpoints",
            &to_columns(obj(p, "checkpoint")?, captain::CHECKPOINT_COLUMNS)?,
        ),
        "daemon.started" => execute(
            conn,
            "INSERT INTO meta (k, v) VALUES ('daemon_epoch', ?1) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            &[&text(p.get("epoch"))],
        )
        .map(drop),
        "source.added" => {
            let s = obj(p, "source")?;
            let watch = match s.get("watch") {
                None | Some(Value::Null) => None,
                w => Some(json_text(w)),
            };
            let config = s
                .get("config")
                .cloned()
                .unwrap_or_else(|| Value::Object(Obj::new()))
                .to_string();
            execute(
                conn,
                "INSERT INTO sources (id, name, kind, config, watch, interval_sec, enabled, state, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 'ok', ?7)",
                &[
                    &text(s.get("id")),
                    &text(s.get("name")),
                    &text(s.get("kind")),
                    &config,
                    &watch,
                    &s.get("intervalSec").and_then(Value::as_i64),
                    &text(s.get("createdAt")),
                ],
            )
            .map(drop)
        }
        "source.updated" => {
            let a = obj(p, "after")?;
            let mut set: Vec<(&str, SqlValue)> = Vec::new();
            if let Some(c) = a.get("config") {
                set.push(("config", SqlValue::Text(c.to_string())));
            }
            if let Some(v) = a.get("intervalSec") {
                set.push(("interval_sec", crate::sql::json_to_sql(v)?));
            }
            if let Some(v) = a.get("enabled") {
                set.push((
                    "enabled",
                    SqlValue::Integer(i64::from(v.as_bool() == Some(true))),
                ));
            }
            if let Some(v) = a.get("state") {
                set.push(("state", crate::sql::json_to_sql(v)?));
            }
            if let Some(v) = a.get("lastError") {
                set.push(("last_error", crate::sql::json_to_sql(v)?));
            }
            for (col, v) in set {
                execute(
                    conn,
                    &format!("UPDATE sources SET {col} = ?1 WHERE id = ?2"),
                    &[&v, &e.entity_id],
                )?;
            }
            Ok(())
        }
        "source.removed" => {
            for sql in [
                "DELETE FROM subscriptions WHERE source_id = ?1",
                "DELETE FROM watch_state WHERE source_id = ?1",
                "DELETE FROM sources WHERE id = ?1",
            ] {
                execute(conn, sql, &[&e.entity_id])?;
            }
            Ok(())
        }
        "subscription.added" => {
            let s = obj(p, "subscription")?;
            execute(
                conn,
                "INSERT INTO subscriptions (id, task_id, source_id, match, actions, created_by, until, paused, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
                &[
                    &text(s.get("id")),
                    &opt_text(s.get("taskId")),
                    &opt_text(s.get("sourceId")),
                    &json_text(s.get("match")),
                    &json_text(s.get("actions")),
                    &text(s.get("createdBy")),
                    &text(s.get("until")),
                    &text(s.get("createdAt")),
                ],
            )
            .map(drop)
        }
        "subscription.removed" => execute(
            conn,
            "DELETE FROM subscriptions WHERE id = ?1",
            &[&e.entity_id],
        )
        .map(drop),
        _ => Ok(()),
    }
}
