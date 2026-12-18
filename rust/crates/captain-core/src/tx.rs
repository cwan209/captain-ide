//! The only write path (§4.6): one synchronous transaction holds the state change, its events and
//! the idempotency record, so a client can never see one without the others.

use captain_protocol::{ErrorCode, IdKind};
use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{ErrorExt, OrInternal, err, internal};
use crate::sql::{Obj, execute, query_one, sql_to_json};
use crate::{Core, Result};

/// Per-call context. `now` comes from the caller so tests and replays control the clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ctx {
    /// `user`, `captain`, `system`, `external`, `run:<id>`, `token:<id>` or `source:<id>`.
    pub actor: String,
    /// ISO-8601 UTC, as [`crate::now_iso`] writes it.
    pub now: String,
    pub dry_run: bool,
    pub idempotency_key: Option<String>,
}

impl Ctx {
    #[must_use]
    pub fn new(actor: impl Into<String>, now: impl Into<String>) -> Self {
        Self {
            actor: actor.into(),
            now: now.into(),
            dry_run: false,
            idempotency_key: None,
        }
    }
}

/// One row of the append-only log, as it goes on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub seq: i64,
    pub ts: String,
    pub actor: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub entity: String,
    pub entity_id: String,
    pub payload: Obj,
    pub cmd_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommandOutput<R> {
    pub result: R,
    /// Events written (or, for a dry run, that would have been written). Empty on an idempotent
    /// replay.
    pub events: Vec<Event>,
    /// The idempotency key matched an earlier call and its stored result was returned.
    pub replayed: bool,
}

/// What a command body gets: the open transaction, the caller, and the way to record events.
pub(crate) struct Tx<'a> {
    pub(crate) conn: &'a Connection,
    pub(crate) ctx: &'a Ctx,
    new_id: &'a mut (dyn FnMut(IdKind) -> String + Send),
    cmd_id: String,
    events: Vec<Event>,
}

impl Tx<'_> {
    pub(crate) fn new_id(&mut self, kind: IdKind) -> Result<String> {
        crate::sql::check_id(&(self.new_id)(kind), kind)
    }

    pub(crate) fn now(&self) -> &str {
        &self.ctx.now
    }

    pub(crate) fn actor(&self) -> &str {
        &self.ctx.actor
    }

    /// Append one event to the log and return its sequence number.
    pub(crate) fn emit(
        &mut self,
        kind: &str,
        entity: &str,
        entity_id: &str,
        payload: Obj,
    ) -> Result<i64> {
        let text = Value::Object(payload).to_string();
        let seq = query_one(
            self.conn,
            "INSERT INTO events (ts, actor, type, entity, entity_id, payload, cmd_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING seq",
            &[
                &self.ctx.now,
                &self.ctx.actor,
                &kind,
                &entity,
                &entity_id,
                &text,
                &self.cmd_id,
            ],
            |r| r.get::<_, i64>(0).or_internal(),
        )?
        .ok_or_else(|| internal("events insert returned no seq"))?;
        self.events.push(Event {
            seq,
            ts: self.ctx.now.clone(),
            actor: self.ctx.actor.clone(),
            kind: kind.to_owned(),
            entity: entity.to_owned(),
            entity_id: entity_id.to_owned(),
            // Round-trip so the returned payload is exactly what a reader of the log will get.
            payload: parse_payload(&text)?,
            cmd_id: Some(self.cmd_id.clone()),
        });
        Ok(seq)
    }
}

pub(crate) fn parse_payload(text: &str) -> Result<Obj> {
    match serde_json::from_str::<Value>(text).or_internal()? {
        Value::Object(o) => Ok(o),
        _ => Err(internal("event payload is not an object")),
    }
}

impl Core {
    /// Run `body` as command `name` (§4.6):
    /// - idempotency hit → the stored result, nothing written; same key with other params →
    ///   conflict;
    /// - dry run → the body runs for real and is rolled back, so the result and events are exact.
    pub(crate) fn command<P, R>(
        &mut self,
        name: &str,
        ctx: &Ctx,
        params: &P,
        body: impl FnOnce(&mut Tx<'_>) -> Result<R>,
    ) -> Result<CommandOutput<R>>
    where
        P: Serialize,
        R: Serialize + DeserializeOwned,
    {
        let hash = match &ctx.idempotency_key {
            Some(_) => hash_params(name, &serde_json::to_value(params).or_internal()?),
            None => String::new(),
        };
        let tx = self.conn.transaction().or_internal()?;
        if let (Some(key), false) = (&ctx.idempotency_key, ctx.dry_run)
            && let Some(hit) = lookup_idempotency(&tx, &ctx.actor, key, name, &hash)?
        {
            let result: R = serde_json::from_value(hit).or_internal()?;
            return Ok(CommandOutput {
                result,
                events: Vec::new(),
                replayed: true,
            });
        }
        let cmd_id = (self.new_cmd_id)();
        let mut t = Tx {
            conn: &tx,
            ctx,
            new_id: &mut *self.new_id,
            cmd_id,
            events: Vec::new(),
        };
        let result = body(&mut t)?;
        let events = t.events;
        if ctx.dry_run {
            tx.rollback().or_internal()?;
        } else {
            if let Some(key) = &ctx.idempotency_key {
                let stored = serde_json::to_string(&result).or_internal()?;
                execute(
                    &tx,
                    "INSERT INTO idempotency (actor, key, method, params_hash, result, ts)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    &[&ctx.actor, key, &name, &hash, &stored, &ctx.now],
                )?;
            }
            tx.commit().or_internal()?;
        }
        Ok(CommandOutput {
            result,
            events,
            replayed: false,
        })
    }
}

fn lookup_idempotency(
    conn: &Connection,
    actor: &str,
    key: &str,
    method: &str,
    params_hash: &str,
) -> Result<Option<Value>> {
    let row = query_one(
        conn,
        "SELECT method, params_hash, result FROM idempotency WHERE actor = ?1 AND key = ?2",
        &[&actor, &key],
        |r| {
            Ok((
                sql_to_json(r.get_ref(0).or_internal()?)?,
                sql_to_json(r.get_ref(1).or_internal()?)?,
                sql_to_json(r.get_ref(2).or_internal()?)?,
            ))
        },
    )?;
    let Some((m, h, result)) = row else {
        return Ok(None);
    };
    if m.as_str() != Some(method) || h.as_str() != Some(params_hash) {
        return Err(err(
            ErrorCode::Conflict,
            format!("idempotency key \"{key}\" was already used for a different call"),
        )
        .hint("use a new key for a new request")
        .data(serde_json::json!({ "method": m })));
    }
    let text = result
        .as_str()
        .ok_or_else(|| internal("idempotency result is not text"))?;
    serde_json::from_str(text).or_internal().map(Some)
}

fn hash_params(method: &str, params: &Value) -> String {
    let mut h = Sha256::new();
    h.update(method.as_bytes());
    h.update([0u8]);
    h.update(stable_stringify(params).as_bytes());
    h.finalize()
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            use std::fmt::Write;
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// JSON with sorted keys, as TS `stableStringify`: the idempotency hash of the same call is the
/// same whichever daemon computed it.
#[must_use]
pub fn stable_stringify(v: &Value) -> String {
    crate::json::stable_stringify(v)
}
