//! The Captain dock's messages and checkpoints (§11).

use captain_protocol::IdKind;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::domains::runs::{is_full_id, load_run, select_runs};
use crate::error::validation;
use crate::model::{CaptainMessage, CaptainMessageKind, Checkpoint, Origin, Run, RunRole};
use crate::sql::{
    camel_row, insert_row, object, parse, query, resolve_id, scalar, select_one, to_columns, to_obj,
};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

pub(crate) const MESSAGE_COLUMNS: &[&str] = &[
    "id",
    "run_id",
    "turn_id",
    "origin",
    "kind",
    "body",
    "ok",
    "created_at",
];

pub(crate) const CHECKPOINT_COLUMNS: &[&str] =
    &["id", "created_at", "run_id", "note", "digest", "rotate"];

const MESSAGE_SELECT: &str =
    "SELECT id, run_id, turn_id, origin, kind, body, ok, created_at FROM captain_messages";
const CHECKPOINT_SELECT: &str =
    "SELECT id, created_at, run_id, note, digest, rotate FROM checkpoints";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddMessageParams {
    pub run_id: String,
    pub turn_id: String,
    pub origin: Origin,
    pub kind: CaptainMessageKind,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageResult {
    pub message: CaptainMessage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointParams {
    pub run_id: Option<String>,
    pub note: String,
    pub digest: String,
    pub rotate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointResult {
    pub checkpoint: Checkpoint,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptainHistoryParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

/// A page of items with the cursor to the next one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

/// `ok` is a nullable boolean: the shared bool mapping would turn NULL into false.
fn message_from_row(r: &rusqlite::Row<'_>) -> Result<CaptainMessage> {
    let mut o = camel_row(r)?;
    let ok = match o.get("ok") {
        Some(serde_json::Value::Number(n)) => json!(n.as_i64() == Some(1)),
        _ => serde_json::Value::Null,
    };
    o.insert("ok".into(), ok);
    parse(o)
}

impl Core {
    /// One dock row. Turn assembly is the daemon's job.
    pub fn captain_add_message(
        &mut self,
        ctx: &Ctx,
        p: &AddMessageParams,
    ) -> Result<CommandOutput<MessageResult>> {
        self.command("captain.addMessage", ctx, p, |tx| {
            let run = load_run(tx.conn, &resolve_id(tx.conn, IdKind::Run, &p.run_id)?)?;
            if run.run.role != RunRole::Captain {
                return Err(validation(format!(
                    "run {} is not a Captain run",
                    run.run.id
                )));
            }
            let message = CaptainMessage {
                id: tx.new_id(IdKind::CaptainMessage)?,
                run_id: run.run.id,
                turn_id: p.turn_id.clone(),
                origin: p.origin,
                kind: p.kind,
                body: p.body.clone(),
                ok: p.ok,
                created_at: tx.now().to_owned(),
            };
            insert_row(
                tx.conn,
                "captain_messages",
                &to_columns(&to_obj(&message)?, MESSAGE_COLUMNS)?,
            )?;
            tx.emit(
                "captain.message_added",
                "captain",
                &message.id,
                object(json!({ "message": message })),
            )?;
            Ok(MessageResult { message })
        })
    }

    /// One checkpoint (§11). The digest is built by the daemon; core only keeps it.
    pub fn captain_checkpoint(
        &mut self,
        ctx: &Ctx,
        p: &CheckpointParams,
    ) -> Result<CommandOutput<CheckpointResult>> {
        self.command("captain.checkpoint", ctx, p, |tx| {
            let run_id = match &p.run_id {
                None => None,
                Some(r) => Some(
                    load_run(tx.conn, &resolve_id(tx.conn, IdKind::Run, r)?)?
                        .run
                        .id,
                ),
            };
            let checkpoint = Checkpoint {
                id: tx.new_id(IdKind::Checkpoint)?,
                created_at: tx.now().to_owned(),
                run_id,
                note: p.note.clone(),
                digest: p.digest.clone(),
                rotate: p.rotate,
            };
            insert_row(
                tx.conn,
                "checkpoints",
                &to_columns(&to_obj(&checkpoint)?, CHECKPOINT_COLUMNS)?,
            )?;
            tx.emit(
                "captain.checkpointed",
                "captain",
                &checkpoint.id,
                object(json!({ "checkpoint": checkpoint })),
            )?;
            Ok(CheckpointResult { checkpoint })
        })
    }

    /// The latest page, oldest first, as a chat reads. `next_cursor` points at older messages.
    pub fn captain_history(&self, p: &CaptainHistoryParams) -> Result<Page<CaptainMessage>> {
        let limit = p.limit.unwrap_or(200);
        let lim = limit.saturating_add(1);
        let mut rows = match &p.cursor {
            Some(c) => {
                if !is_full_id(c, "m") {
                    return Err(validation("bad cursor"));
                }
                query(
                    &self.conn,
                    &format!("{MESSAGE_SELECT} WHERE id < ?1 ORDER BY id DESC LIMIT ?2"),
                    &[c, &lim],
                    message_from_row,
                )?
            }
            None => query(
                &self.conn,
                &format!("{MESSAGE_SELECT} ORDER BY id DESC LIMIT ?1"),
                &[&lim],
                message_from_row,
            )?,
        };
        let n = usize::try_from(limit).unwrap_or(0).min(rows.len());
        let more = rows.len() > n;
        rows.truncate(n);
        let next_cursor = if more {
            rows.last().map(|m| m.id.clone())
        } else {
            None
        };
        rows.reverse();
        Ok(Page {
            items: rows,
            next_cursor,
        })
    }

    /// The newest Captain run, live or not: the one to resume after a restart.
    pub fn captain_latest_run(&self) -> Result<Option<Run>> {
        Ok(select_runs(
            &self.conn,
            "WHERE role = 'captain' ORDER BY id DESC LIMIT 1",
            &[],
        )?
        .into_iter()
        .next()
        .map(|r| r.run))
    }

    /// The newest ended Captain run whose session Claude has kept, so `--resume` can open it.
    /// Claude keeps a session only once it has had a message.
    pub fn captain_resumable_run(&self) -> Result<Option<Run>> {
        Ok(select_runs(
            &self.conn,
            "WHERE role = 'captain' AND session_ref IN (
               SELECT r.session_ref FROM runs r JOIN captain_messages m ON m.run_id = r.id
               WHERE m.kind = 'user_text' AND r.session_ref IS NOT NULL
                 AND r.started_at IS NOT NULL)
             ORDER BY id DESC",
            &[],
        )?
        .into_iter()
        .find(|r| r.run.state.is_terminal())
        .map(|r| r.run))
    }

    /// Whether [`Self::captain_resumable_run`] would find `session` once its run has ended: the
    /// person has spoken in it.
    pub fn captain_session_resumes(&self, session: &str) -> Result<bool> {
        let said = scalar(
            &self.conn,
            "SELECT COUNT(*) FROM runs r JOIN captain_messages m ON m.run_id = r.id
             WHERE m.kind = 'user_text' AND r.session_ref = ?1 AND r.started_at IS NOT NULL",
            &[&session],
        )?;
        Ok(said.as_i64().unwrap_or(0) > 0)
    }

    /// What a run was doing when it exited or the daemon that ran it went away; `None` if neither
    /// happened. Its row only says `exited` or `interrupted` afterwards.
    pub fn run_state_before_its_end(&self, run_id: &str) -> Result<Option<String>> {
        let state = scalar(
            &self.conn,
            "SELECT json_extract(payload, '$.before.state') FROM events
             WHERE entity = 'run' AND entity_id = ?1
               AND json_extract(payload, '$.after.state') IN ('interrupted', 'exited')
               AND json_extract(payload, '$.before.state') NOT IN ('interrupted', 'exited')
             ORDER BY seq DESC LIMIT 1",
            &[&run_id],
        )?;
        Ok(state.as_str().map(str::to_owned))
    }

    pub fn captain_latest_checkpoint(&self) -> Result<Option<Checkpoint>> {
        select_one(
            &self.conn,
            &format!("{CHECKPOINT_SELECT} ORDER BY id DESC LIMIT 1"),
            &[],
        )
    }
}
