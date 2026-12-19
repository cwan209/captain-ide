//! The database checks every black-box and chaos run ends with (TECH_DESIGN §17.5): `SQLite`'s own
//! `integrity_check`, and "replay = tables": the event log, replayed into a fresh database,
//! rebuilds the state tables (§5.1).

use std::collections::BTreeMap;

use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;

use crate::error::OrInternal;
use crate::events::ReadEventsParams;
use crate::sql::{Obj, pluck_strings, query, raw_row};
use crate::{Core, Result};

/// Tables the log deliberately does not rebuild, and why.
pub const NOT_REPLAYED: &[(&str, &str)] = &[
    ("events", "the log itself"),
    ("idempotency", "a cache of answers to retried requests"),
    (
        "cleanup_jobs",
        "file-removal bookkeeping after a delete; no events",
    ),
    ("worktrees", "git working copies on disk; no events"),
    ("task_commits", "observed from git branches; no events"),
    (
        "watch_state",
        "a source's poll cursor; source.observed replays as nothing",
    ),
];

/// Tables replay is meant to rebuild but does not in a known case: their differences are reported
/// apart (`StateCheck::known`) so the gap stays visible without failing every case that hits it.
const KNOWN_GAPS: &[(&str, &str)] = &[(
    "trial_results",
    "task.delete keeps the rows as stats history (§21.5) but purges the trial events that wrote them",
)];

/// Columns of replayed tables that change without an event (see `Core::replay`).
const VOLATILE_COLUMNS: &[(&str, &[&str])] = &[
    // Secrets never enter the log; liveness (run.touch) is not history.
    (
        "runs",
        &[
            "run_token",
            "last_signal",
            "last_signal_at",
            "last_output_at",
        ],
    ),
    // A successful poll stamps it with the same event-less write as the poll cursor.
    ("sources", &["last_polled_at"]),
];

/// Most differences listed per table: one broken event type tends to repeat for every row.
const MAX_DIFFS_PER_TABLE: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StateCheck {
    /// `PRAGMA integrity_check` lines other than "ok"; empty when the file is sound.
    pub integrity: Vec<String>,
    /// Where the replayed tables differ from the live ones; empty when they match.
    pub replay: Vec<String>,
    /// Differences in a [`KNOWN_GAPS`] table, each with the reason.
    pub known: Vec<String>,
    pub events: usize,
    /// The tables compared.
    pub tables: Vec<String>,
}

impl Core {
    /// Check the database file and that replaying its log rebuilds its state tables.
    pub fn check_state(&self) -> Result<StateCheck> {
        let integrity: Vec<String> = pluck_strings(&self.conn, "PRAGMA integrity_check", &[])?
            .into_iter()
            .filter(|l| l != "ok")
            .collect();
        let events = self.read_events(&ReadEventsParams {
            limit: Some(i64::MAX),
            ..ReadEventsParams::default()
        })?;
        // Full-text indexes (virtual tables and their `<name>_*` shadow tables) are rebuilt by
        // triggers from the tables they index, which are compared themselves; their blobs are not.
        let virtual_tables = pluck_strings(
            &self.conn,
            "SELECT name FROM sqlite_master WHERE type = 'table' AND sql LIKE 'CREATE VIRTUAL TABLE%'",
            &[],
        )?;
        let tables: Vec<String> = pluck_strings(
            &self.conn,
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            &[],
        )?
        .into_iter()
        .filter(|t| !NOT_REPLAYED.iter().any(|(n, _)| n == t))
        .filter(|t| {
            !virtual_tables
                .iter()
                .any(|v| t == v || t.strip_prefix(v.as_str()).is_some_and(|r| r.starts_with('_')))
        })
        .collect();
        let mut fresh = Core::open_in_memory()?;
        let mut replay = Vec::new();
        let mut known = Vec::new();
        match fresh.replay(&events) {
            Err(e) => replay.push(format!("replay failed: {}", e.body.message)),
            Ok(()) => {
                for t in &tables {
                    let diffs = diff_table(&self.conn, &fresh.conn, t)?;
                    match KNOWN_GAPS.iter().find(|(n, _)| n == t) {
                        Some((_, why)) if !diffs.is_empty() => {
                            known.push(format!("{t} ({why}): {}", diffs.join("; ")));
                        }
                        _ => replay.extend(diffs),
                    }
                }
            }
        }
        Ok(StateCheck {
            integrity,
            replay,
            known,
            events: events.len(),
            tables,
        })
    }
}

/// Rows keyed by primary key (all columns when there is none), volatile columns left out. Only
/// the daemon epoch in `meta` is history; the crash counters are not (§7.5).
fn rows(conn: &Connection, table: &str) -> Result<BTreeMap<String, Obj>> {
    let mut pk: Vec<(i64, String)> = query(
        conn,
        &format!("SELECT pk, name FROM pragma_table_info('{table}') WHERE pk > 0"),
        &[],
        |r| Ok((r.get(0).or_internal()?, r.get(1).or_internal()?)),
    )?;
    pk.sort();
    let skip: &[&str] = VOLATILE_COLUMNS
        .iter()
        .find(|(t, _)| *t == table)
        .map_or(&[], |(_, c)| c);
    let filter = if table == "meta" {
        " WHERE k = 'daemon_epoch'"
    } else {
        ""
    };
    let all = query(
        conn,
        &format!("SELECT * FROM \"{table}\"{filter}"),
        &[],
        raw_row,
    )?;
    let mut out = BTreeMap::new();
    for mut row in all {
        row.retain(|k, _| !skip.contains(&k.as_str()));
        let key = if pk.is_empty() {
            Value::Object(row.clone()).to_string()
        } else {
            pk.iter()
                .map(|(_, c)| row.get(c).map_or_else(String::new, value_text))
                .collect::<Vec<_>>()
                .join("/")
        };
        out.insert(key, row);
    }
    Ok(out)
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn diff_table(live: &Connection, replayed: &Connection, table: &str) -> Result<Vec<String>> {
    let a = rows(live, table)?;
    let b = rows(replayed, table)?;
    let mut out = Vec::new();
    for (key, row) in &a {
        match b.get(key) {
            None => out.push(format!(
                "{table} {key}: in the database, not rebuilt by replay"
            )),
            Some(other) if other != row => {
                let cols: Vec<String> = row
                    .iter()
                    .filter(|(c, v)| other.get(*c) != Some(*v))
                    .map(|(c, v)| {
                        let r = other.get(c).cloned().unwrap_or(Value::Null);
                        format!("{c} {v} ≠ replayed {r}")
                    })
                    .collect();
                out.push(format!("{table} {key}: {}", cols.join(", ")));
            }
            Some(_) => {}
        }
    }
    for key in b.keys().filter(|k| !a.contains_key(*k)) {
        out.push(format!(
            "{table} {key}: rebuilt by replay, not in the database"
        ));
    }
    let n = out.len();
    if n > MAX_DIFFS_PER_TABLE {
        out.truncate(MAX_DIFFS_PER_TABLE);
        out.push(format!("{table}: … and {} more", n - MAX_DIFFS_PER_TABLE));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_database_checks_clean() {
        let c = Core::open_in_memory().unwrap();
        let r = c.check_state().unwrap();
        assert!(r.integrity.is_empty(), "{:?}", r.integrity);
        assert!(r.replay.is_empty(), "{:?}", r.replay);
        assert!(r.tables.iter().any(|t| t == "tasks"));
        assert!(!r.tables.iter().any(|t| t == "events"));
    }

    #[test]
    fn a_write_that_skips_the_log_is_reported() {
        let mut c = Core::open_in_memory().unwrap();
        let ctx = crate::Ctx::new("user", "2026-12-19T00:00:00.000Z");
        let t = c
            .task_create(
                &ctx,
                &crate::TaskCreateParams {
                    title: "x".into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .result
            .task;
        assert!(c.check_state().unwrap().replay.is_empty());
        c.conn
            .execute("UPDATE tasks SET title = 'y' WHERE id = ?1", [&t.id])
            .unwrap();
        let r = c.check_state().unwrap();
        assert_eq!(r.replay.len(), 1, "{:?}", r.replay);
        assert!(
            r.replay[0].contains("title \"y\" ≠ replayed \"x\""),
            "{}",
            r.replay[0]
        );
    }
}
