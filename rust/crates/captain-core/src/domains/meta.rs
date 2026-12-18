//! Daemon epochs, crash counting and housekeeping (§5.3, §7.2).

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::sql::{execute, object, scalar};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonStart {
    pub epoch: i64,
    pub after_crash: bool,
    pub recent_crashes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionParams {
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpochParams {
    pub epoch: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Empty {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneParams {
    pub older_than: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    pub removed: i64,
}

fn get_meta(conn: &Connection, k: &str) -> Result<Option<String>> {
    Ok(scalar(conn, "SELECT v FROM meta WHERE k = ?1", &[&k])?
        .as_str()
        .map(str::to_owned))
}

fn set_meta(conn: &Connection, k: &str, v: &str) -> Result<()> {
    execute(
        conn,
        "INSERT INTO meta (k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        &[&k, &v],
    )
    .map(drop)
}

/// JS `Number.parseInt(text, 10)`: leading digits, else NaN (here 0 as `?? '0'` would).
fn parse_int(text: &str) -> i64 {
    let t = text.trim_start();
    let (sign, digits) = match t.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse::<i64>().map_or(0, |n| sign * n)
}

impl Core {
    /// Each daemon start gets the next epoch (§5.3): the reconciler tells this start's processes
    /// from the ones a previous daemon left behind by it. Crash counting lives here, not in
    /// memory (§7.2 step 2): the previous daemon either recorded a clean exit or it crashed.
    pub fn daemon_start(&mut self, ctx: &Ctx, version: &str) -> Result<CommandOutput<DaemonStart>> {
        let p = VersionParams {
            version: version.to_owned(),
        };
        self.command("daemon.start", ctx, &p, |tx| {
            let prev = parse_int(&get_meta(tx.conn, "daemon_epoch")?.unwrap_or_else(|| "0".into()));
            let epoch = prev + 1;
            set_meta(tx.conn, "daemon_epoch", &epoch.to_string())?;
            let after_crash = prev > 0
                && get_meta(tx.conn, "clean_exit_epoch")?.as_deref()
                    != Some(prev.to_string().as_str());
            let before: Vec<String> = get_meta(tx.conn, "crash_times")?
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v.as_array().cloned())
                .map(|a| {
                    a.into_iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let recent_crashes: Vec<String> = if after_crash {
                let mut all = before;
                all.push(tx.now().to_owned());
                let skip = all.len().saturating_sub(10);
                all.split_off(skip)
            } else {
                before
            };
            set_meta(
                tx.conn,
                "crash_times",
                &serde_json::Value::from(recent_crashes.clone()).to_string(),
            )?;
            tx.emit(
                "daemon.started",
                "daemon",
                "daemon",
                object(json!({ "epoch": epoch, "version": p.version })),
            )?;
            Ok(DaemonStart {
                epoch,
                after_crash,
                recent_crashes,
            })
        })
    }

    /// Shutdown finished cleanly: the next start is not counted as a crash.
    pub fn daemon_clean_exit(&mut self, ctx: &Ctx, epoch: i64) -> Result<CommandOutput<Empty>> {
        self.command("daemon.cleanExit", ctx, &EpochParams { epoch }, |tx| {
            set_meta(tx.conn, "clean_exit_epoch", &epoch.to_string())?;
            Ok(Empty {})
        })
    }

    /// Idempotency records are kept 7 days (§5.1). Housekeeping, so no event.
    pub fn prune_idempotency(
        &mut self,
        ctx: &Ctx,
        older_than: &str,
    ) -> Result<CommandOutput<Removed>> {
        let p = PruneParams {
            older_than: older_than.to_owned(),
        };
        self.command("meta.pruneIdempotency", ctx, &p, |tx| {
            let n = execute(
                tx.conn,
                "DELETE FROM idempotency WHERE ts < ?1",
                &[&p.older_than],
            )?;
            Ok(Removed {
                removed: i64::try_from(n).unwrap_or(i64::MAX),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parse_int_like_js() {
        assert_eq!(super::parse_int("12"), 12);
        assert_eq!(super::parse_int("7abc"), 7);
        assert_eq!(super::parse_int("x"), 0);
    }
}
