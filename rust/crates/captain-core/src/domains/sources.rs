//! Polled sources, their item snapshots and the subscriptions on them (§14.3–14.4).

use std::collections::BTreeMap;

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::domains::tasks::load_task;
use crate::error::{ErrorExt, OrInternal, conflict, err, not_found};
use crate::model::{Source, SourceKindName, SourceState, Watch};
use crate::sql::{camel_row, diff, execute, object, parse, query, resolve_id, scalar, to_obj};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

/// Seen observation keys kept per item: enough to never repeat a recent one, bounded in size.
const SEEN_KEEP: usize = 200;

const SOURCE_SELECT: &str = "SELECT id, name, kind, config, watch, interval_sec, enabled, state, \
    last_error, last_polled_at, created_at FROM sources";
const WATCH_SELECT: &str = "SELECT id, task_id, source_id, match, actions, created_by, until, \
    paused, created_at FROM subscriptions";

/// Parse the JSON-text columns before the row becomes an entity.
fn with_json(mut o: Map<String, Value>, keys: &[&str]) -> Result<Map<String, Value>> {
    for k in keys {
        if let Some(Value::String(s)) = o.get(*k) {
            let v: Value = serde_json::from_str(s).or_internal()?;
            o.insert((*k).to_owned(), v);
        }
    }
    Ok(o)
}

fn sources_where(
    conn: &Connection,
    where_: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Source>> {
    query(conn, &format!("{SOURCE_SELECT} {where_}"), args, |r| {
        parse(with_json(camel_row(r)?, &["config", "watch"])?)
    })
}

pub(super) fn watches_where(
    conn: &Connection,
    where_: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Watch>> {
    query(conn, &format!("{WATCH_SELECT} {where_}"), args, |r| {
        parse(with_json(camel_row(r)?, &["match", "actions"])?)
    })
}

/// By name (`gh-mine`) or id / unique id fragment (`s_…`).
pub(crate) fn load_source(conn: &Connection, r: &str) -> Result<Source> {
    if let Some(s) = sources_where(conn, "WHERE name = ?1", &[&r])?
        .into_iter()
        .next()
    {
        return Ok(s);
    }
    let frag_ok = r.strip_prefix("s_").is_some_and(|h| {
        (4..=32).contains(&h.len()) && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    if frag_ok {
        let rows = sources_where(
            conn,
            "WHERE id LIKE ?1 OR id LIKE ?2 LIMIT 2",
            &[&format!("{r}%"), &format!("s_%{}", &r[2..])],
        )?;
        if rows.len() > 1 {
            return Err(err(
                captain_protocol::ErrorCode::AmbiguousId,
                format!("{r} matches more than one source"),
            ));
        }
        if let Some(s) = rows.into_iter().next() {
            return Ok(s);
        }
    }
    Err(not_found(format!("no source {r}")).hint("capi source list shows them"))
}

pub(crate) fn load_watch(conn: &Connection, id: &str) -> Result<Watch> {
    watches_where(conn, "WHERE id = ?1", &[&id])?
        .into_iter()
        .next()
        .ok_or_else(|| not_found(format!("no subscription {id}")))
}

pub(super) fn put_watch(tx: &mut Tx<'_>, sub: &Watch) -> Result<()> {
    execute(
         tx.conn,
         "INSERT INTO subscriptions (id, task_id, source_id, match, actions, created_by, until, paused, created_at)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
         &[
             &sub.id,
             &sub.task_id,
             &sub.source_id,
             &Value::Object(sub.matcher.clone()).to_string(),
             &Value::Array(sub.actions.clone()).to_string(),
             &sub.created_by,
             &sub.until,
             &sub.created_at,
         ],
     )?;
    tx.emit(
        "subscription.added",
        "subscription",
        &sub.id,
        object(json!({ "subscription": sub })),
    )?;
    Ok(())
}

/// The last snapshot of one item a source returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemState {
    pub snapshot: Value,
    pub version: Option<String>,
    pub seen_keys: Vec<String>,
    pub polled_at: String,
}

fn item_states(conn: &Connection, source_id: &str) -> Result<BTreeMap<String, ItemState>> {
    let rows = query(
        conn,
        "SELECT item_key, snapshot, version, seen_keys, polled_at FROM watch_state WHERE source_id = ?1",
        &[&source_id],
        |r| {
            let snapshot: String = r.get(1).or_internal()?;
            let seen: String = r.get(3).or_internal()?;
            let seen_keys = match serde_json::from_str::<Value>(&seen).or_internal()? {
                Value::Array(a) => a
                    .into_iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect(),
                _ => Vec::new(),
            };
            Ok((
                r.get::<_, String>(0).or_internal()?,
                ItemState {
                    snapshot: serde_json::from_str(&snapshot).or_internal()?,
                    version: r.get(2).or_internal()?,
                    seen_keys,
                    polled_at: r.get(4).or_internal()?,
                },
            ))
        },
    )?;
    Ok(rows.into_iter().collect())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddSourceParams {
    pub name: String,
    pub kind: SourceKindName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_sec: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceResult {
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSourceParams {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_sec: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollFailedParams {
    pub source: String,
    pub error: String,
    /// `error` or `backoff`.
    pub state: SourceState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRef {
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveSourceResult {
    pub removed: bool,
    pub subscriptions_removed: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedItem {
    pub key: String,
    pub snapshot: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// A typed change one poll found (§14.2); `change` follows protocol `ChangeSchema`
/// (`kind`, `observationKey`, `summary`, `data`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedChange {
    pub item_key: String,
    pub change: Value,
    /// It happened before the source knew the item: remembered as seen, not reported.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObserveParams {
    pub source: String,
    /// The full snapshot this poll returned. Items absent from it lose their state, but for `keep`.
    pub items: Vec<ObservedItem>,
    /// Changes the daemon computed against the previous snapshot.
    pub changes: Vec<ObservedChange>,
    /// Items this poll could learn nothing about: absent from `items`, and their state stays.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObserveResult {
    pub baseline: bool,
    pub fresh: Vec<ObservedChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddWatchParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(rename = "match")]
    pub matcher: Map<String, Value>,
    pub actions: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchResult {
    pub subscription: Watch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedResult {
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FiredParams {
    pub id: String,
    pub item_key: String,
    pub observation_key: String,
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ok {
    pub ok: bool,
}

/// `source.item`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceItem {
    pub source: String,
    pub key: String,
    pub polled_at: String,
    pub snapshot: Value,
}

fn write_source(tx: &mut Tx<'_>, before: &Source, after: &Source) -> Result<()> {
    let Some((b, a)) = diff(&to_obj(before)?, &to_obj(after)?) else {
        return Ok(());
    };
    execute(
        tx.conn,
        "UPDATE sources SET config = ?1, interval_sec = ?2, enabled = ?3, state = ?4, last_error = ?5,
         last_polled_at = ?6 WHERE id = ?7",
        &[
            &Value::Object(after.config.clone()).to_string(),
            &after.interval_sec,
            &i64::from(after.enabled),
            &after.state.as_str(),
            &after.last_error,
            &after.last_polled_at,
            &after.id,
        ],
    )?;
    // last_polled_at alone is bookkeeping, not history.
    if a.keys().any(|k| k != "lastPolledAt") {
        tx.emit(
            "source.updated",
            "source",
            &after.id,
            object(json!({ "before": b, "after": a })),
        )?;
    }
    Ok(())
}

/// JS `s.slice(0, 500)`.
fn cut500(s: &str) -> String {
    crate::json::js_prefix(s, 500).to_owned()
}

impl Core {
    pub fn source_add(
        &mut self,
        ctx: &Ctx,
        p: &AddSourceParams,
    ) -> Result<CommandOutput<SourceResult>> {
        self.command("source.add", ctx, p, |tx| {
            if !scalar(tx.conn, "SELECT 1 FROM sources WHERE name = ?1", &[&p.name])?.is_null() {
                return Err(conflict(format!("a source named {} exists", p.name)));
            }
            let source = Source {
                id: tx.new_id(IdKind::Source)?,
                name: p.name.clone(),
                kind: p.kind,
                config: p.config.clone().unwrap_or_default(),
                watch: p.watch.clone(),
                interval_sec: p.interval_sec.unwrap_or(300),
                enabled: true,
                state: SourceState::Ok,
                last_error: None,
                last_polled_at: None,
                created_at: tx.now().to_owned(),
            };
            let watch = source
                .watch
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .or_internal()?;
            execute(
                tx.conn,
                "INSERT INTO sources (id, name, kind, config, watch, interval_sec, enabled, state, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 'ok', ?7)",
                &[
                    &source.id,
                    &source.name,
                    &source.kind.as_str(),
                    &Value::Object(source.config.clone()).to_string(),
                    &watch,
                    &source.interval_sec,
                    &source.created_at,
                ],
            )?;
            tx.emit(
                "source.added",
                "source",
                &source.id,
                object(json!({ "source": source })),
            )?;
            Ok(SourceResult { source })
        })
    }

    pub fn source_set(
        &mut self,
        ctx: &Ctx,
        p: &SetSourceParams,
    ) -> Result<CommandOutput<SourceResult>> {
        self.command("source.set", ctx, p, |tx| {
            let before = load_source(tx.conn, &p.source)?;
            let mut after = before.clone();
            if let Some(v) = p.enabled {
                after.enabled = v;
            }
            if let Some(v) = p.interval_sec {
                after.interval_sec = v;
            }
            if let Some(v) = &p.config {
                after.config.clone_from(v);
            }
            write_source(tx, &before, &after)?;
            Ok(SourceResult { source: after })
        })
    }

    /// Poll outcome bookkeeping: an error state is written once, not on every failing retry.
    pub fn source_poll_failed(
        &mut self,
        ctx: &Ctx,
        p: &PollFailedParams,
    ) -> Result<CommandOutput<SourceResult>> {
        self.command("source.pollFailed", ctx, p, |tx| {
            let before = load_source(tx.conn, &p.source)?;
            let after = Source {
                state: p.state,
                last_error: Some(cut500(&p.error)),
                ..before.clone()
            };
            write_source(tx, &before, &after)?;
            Ok(SourceResult { source: after })
        })
    }

    pub fn source_remove(
        &mut self,
        ctx: &Ctx,
        p: &SourceRef,
    ) -> Result<CommandOutput<RemoveSourceResult>> {
        self.command("source.remove", ctx, p, |tx| {
            let s = load_source(tx.conn, &p.source)?;
            let subs = execute(
                tx.conn,
                "DELETE FROM subscriptions WHERE source_id = ?1",
                &[&s.id],
            )?;
            execute(
                tx.conn,
                "DELETE FROM watch_state WHERE source_id = ?1",
                &[&s.id],
            )?;
            execute(tx.conn, "DELETE FROM sources WHERE id = ?1", &[&s.id])?;
            let subs = i64::try_from(subs).unwrap_or(i64::MAX);
            tx.emit(
                "source.removed",
                "source",
                &s.id,
                object(json!({ "name": s.name, "subscriptionsRemoved": subs })),
            )?;
            Ok(RemoveSourceResult {
                removed: true,
                subscriptions_removed: subs,
            })
        })
    }

    /// Commit one poll (§14.3) in one transaction: new snapshots, and an event for every change
    /// whose observation key this item has never had. The first poll of a source is a baseline: it
    /// records keys and emits nothing, so adding a source does not replay its history.
    pub fn source_observe(
        &mut self,
        ctx: &Ctx,
        p: &ObserveParams,
    ) -> Result<CommandOutput<ObserveResult>> {
        self.command("source.observe", ctx, p, |tx| {
            let source = load_source(tx.conn, &p.source)?;
            let baseline = source.last_polled_at.is_none();
            let prev = item_states(tx.conn, &source.id)?;
            let prev_keys = |k: &str| prev.get(k).map(|s| s.seen_keys.clone()).unwrap_or_default();
            let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for it in &p.items {
                seen.insert(it.key.clone(), prev_keys(&it.key));
            }
            let mut fresh = Vec::new();
            let actor = format!("source:{}", source.id);
            for c in &p.changes {
                let key = c
                    .change
                    .get("observationKey")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let mut keys = seen
                    .get(&c.item_key)
                    .cloned()
                    .unwrap_or_else(|| prev_keys(&c.item_key));
                if keys.contains(&key) {
                    continue;
                }
                keys.push(key);
                seen.insert(c.item_key.clone(), keys);
                if baseline || c.old {
                    continue;
                }
                fresh.push(c.clone());
                tx.emit(
                    "source.observed",
                    "source",
                    &source.id,
                    object(json!({
                        "source": source.name,
                        "itemKey": c.item_key,
                        "change": c.change,
                        "actor": actor,
                    })),
                )?;
            }
            for key in prev.keys() {
                if !p.keep.contains(key) && !p.items.iter().any(|i| &i.key == key) {
                    execute(
                        tx.conn,
                        "DELETE FROM watch_state WHERE source_id = ?1 AND item_key = ?2",
                        &[&source.id, key],
                    )?;
                }
            }
            for it in &p.items {
                let keys = seen.get(&it.key).cloned().unwrap_or_default();
                let skip = keys.len().saturating_sub(SEEN_KEEP);
                execute(
                    tx.conn,
                    "INSERT INTO watch_state (source_id, item_key, snapshot, version, seen_keys, polled_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(source_id, item_key) DO UPDATE SET snapshot = excluded.snapshot,
                       version = excluded.version, seen_keys = excluded.seen_keys, polled_at = excluded.polled_at",
                    &[
                        &source.id,
                        &it.key,
                        &it.snapshot.to_string(),
                        &it.version,
                        &serde_json::to_string(&keys[skip..]).or_internal()?,
                        &tx.now(),
                    ],
                )?;
            }
            execute(
                tx.conn,
                "UPDATE sources SET last_polled_at = ?1, state = 'ok', last_error = NULL WHERE id = ?2",
                &[&tx.now(), &source.id],
            )?;
            if source.state != SourceState::Ok {
                tx.emit(
                    "source.updated",
                    "source",
                    &source.id,
                    object(json!({ "before": { "state": source.state }, "after": { "state": "ok" } })),
                )?;
            }
            Ok(ObserveResult { baseline, fresh })
        })
    }

    pub fn watch_add(
        &mut self,
        ctx: &Ctx,
        p: &AddWatchParams,
    ) -> Result<CommandOutput<WatchResult>> {
        self.command("watch.add", ctx, p, |tx| {
            let task_id = p
                .task_id
                .as_deref()
                .map(|r| {
                    Ok::<_, captain_protocol::CaptainError>(
                        load_task(tx.conn, &resolve_id(tx.conn, IdKind::Task, r)?)?.id,
                    )
                })
                .transpose()?;
            let source_id = p
                .source
                .as_deref()
                .map(|r| load_source(tx.conn, r).map(|s| s.id))
                .transpose()?;
            let until = p.until.clone().unwrap_or_else(|| {
                if task_id.is_none() {
                    "forever".into()
                } else {
                    "task_closed".into()
                }
            });
            let sub = Watch {
                id: tx.new_id(IdKind::Subscription)?,
                task_id,
                source_id,
                matcher: p.matcher.clone(),
                actions: p.actions.clone(),
                created_by: tx.actor().to_owned(),
                until,
                paused: false,
                created_at: tx.now().to_owned(),
            };
            put_watch(tx, &sub)?;
            Ok(WatchResult { subscription: sub })
        })
    }

    pub fn watch_remove(
        &mut self,
        ctx: &Ctx,
        p: &crate::domains::tasks::IdParams,
    ) -> Result<CommandOutput<RemovedResult>> {
        self.command("watch.remove", ctx, p, |tx| {
            let sub = load_watch(tx.conn, &resolve_id(tx.conn, IdKind::Subscription, &p.id)?)?;
            execute(
                tx.conn,
                "DELETE FROM subscriptions WHERE id = ?1",
                &[&sub.id],
            )?;
            tx.emit(
                "subscription.removed",
                "subscription",
                &sub.id,
                object(json!({ "taskId": sub.task_id })),
            )?;
            Ok(RemovedResult { removed: true })
        })
    }

    /// Audit record: what a matching change made happen (§14.4).
    pub fn subscription_fired(&mut self, ctx: &Ctx, p: &FiredParams) -> Result<CommandOutput<Ok>> {
        self.command("subscription.fired", ctx, p, |tx| {
            tx.emit(
                "subscription.fired",
                "subscription",
                &p.id,
                object(json!({
                    "itemKey": p.item_key,
                    "observationKey": p.observation_key,
                    "actions": p.actions,
                })),
            )?;
            Ok(Ok { ok: true })
        })
    }

    /// All sources, by name.
    pub fn source_list(&self) -> Result<Vec<Source>> {
        sources_where(&self.conn, "ORDER BY name", &[])
    }

    pub fn source_get(&self, r: &str) -> Result<Source> {
        load_source(&self.conn, r)
    }

    pub fn source_items(&self, r: &str) -> Result<BTreeMap<String, ItemState>> {
        item_states(&self.conn, &load_source(&self.conn, r)?.id)
    }

    pub fn source_item(&self, source: &str, key: &str) -> Result<SourceItem> {
        let s = load_source(&self.conn, source)?;
        let it = item_states(&self.conn, &s.id)?
            .remove(key)
            .ok_or_else(|| not_found(format!("{} has no item {key}", s.name)))?;
        Ok(SourceItem {
            source: s.name,
            key: key.to_owned(),
            polled_at: it.polled_at,
            snapshot: it.snapshot,
        })
    }

    /// Subscriptions, all or one task's, by id.
    pub fn watch_list(&self, task_id: Option<&str>) -> Result<Vec<Watch>> {
        match task_id {
            None => watches_where(&self.conn, "ORDER BY id", &[]),
            Some(t) => {
                let id = resolve_id(&self.conn, IdKind::Task, t)?;
                watches_where(&self.conn, "WHERE task_id = ?1 ORDER BY id", &[&id])
            }
        }
    }

    pub fn watch_get(&self, r: &str) -> Result<Watch> {
        load_watch(
            &self.conn,
            &resolve_id(&self.conn, IdKind::Subscription, r)?,
        )
    }
}
