//! DB backups (§5.7, §7.2), as `db/backup.ts`. Two kinds share `~/.captain/backups` with other
//! files (`claude.json.<time>`, §8.2), so everything here works only on names it made itself:
//!
//! - daily: `captain-<stamp>.db`, the online backup the daemon takes once a day (or on request);
//! - premigrate: `captain-v<from>-premigrate-<stamp>.db`, taken before migrations change the schema.
//!
//! `<stamp>` is UTC `YYYYMMDDTHHMMSSZ`, so names sort by time. Each finished file is a plain
//! rollback-journal database: restoring is copying it over captain.db with the daemon stopped.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::backup::Backup;
use serde::Serialize;

use crate::error::{ErrorExt, OrInternal, internal};
use crate::{CaptainError, Core, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupKind {
    Daily,
    Premigrate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    pub path: PathBuf,
    pub kind: BackupKind,
    /// When it was taken (from its name), ISO-8601 UTC.
    pub at: String,
    pub bytes: u64,
    /// Schema version the copy holds; only premigrate names record it.
    pub schema_version: Option<i64>,
}

pub const DEFAULT_DAILY_KEEP: usize = 7;
pub const DEFAULT_PREMIGRATE_KEEP: usize = 3;

/// `2026-12-18T07:50:00.123Z` → `20261218T075000Z`.
fn stamp(at: &str) -> Result<String> {
    let b = at.as_bytes();
    let ok = b.len() >= 19
        && [4, 7].iter().all(|&i| b[i] == b'-')
        && b[10] == b'T'
        && [13, 16].iter().all(|&i| b[i] == b':');
    if !ok {
        return Err(internal(format!("not an ISO timestamp: {at}")));
    }
    Ok(format!(
        "{}{}{}T{}{}{}Z",
        &at[0..4],
        &at[5..7],
        &at[8..10],
        &at[11..13],
        &at[14..16],
        &at[17..19]
    ))
}

fn stamp_to_iso(s: &str) -> String {
    format!(
        "{}-{}-{}T{}:{}:{}.000Z",
        &s[0..4],
        &s[4..6],
        &s[6..8],
        &s[9..11],
        &s[11..13],
        &s[13..15]
    )
}

fn is_stamp(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 16
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'T'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && b[15] == b'Z'
}

/// The backup a file name describes, or None for files that are not ours:
/// `(kind, at, schema_version)`.
#[must_use]
pub fn parse_backup_name(name: &str) -> Option<(BackupKind, String, Option<i64>)> {
    let rest = name.strip_prefix("captain-")?.strip_suffix(".db")?;
    if is_stamp(rest) {
        return Some((BackupKind::Daily, stamp_to_iso(rest), None));
    }
    let (v, s) = rest.strip_prefix('v')?.split_once("-premigrate-")?;
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) || !is_stamp(s) {
        return None;
    }
    Some((BackupKind::Premigrate, stamp_to_iso(s), v.parse().ok()))
}

/// Our own unfinished copies: a crash mid-backup leaves one, the next backup removes it.
fn is_temp(name: &str) -> bool {
    name.starts_with(".captain-") && name.ends_with(".db.tmp")
}

/// Our backups in `dir`, newest first. A missing directory has none.
#[must_use]
pub fn list_backups(dir: &Path) -> Vec<BackupInfo> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<BackupInfo> = entries
        .filter_map(std::result::Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let (kind, at, schema_version) = parse_backup_name(&name)?;
            // Pruned between readdir and stat: skipped.
            let bytes = e.metadata().ok()?.len();
            Some(BackupInfo {
                path: dir.join(name),
                kind,
                at,
                bytes,
                schema_version,
            })
        })
        .collect();
    // Same second: the name breaks the tie so the order is stable.
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.path.cmp(&a.path)));
    out
}

/// Delete all but the newest `keep` backups of one kind; returns the deleted paths.
#[must_use]
pub fn prune_backups(dir: &Path, kind: BackupKind, keep: usize) -> Vec<PathBuf> {
    let old: Vec<PathBuf> = list_backups(dir)
        .into_iter()
        .filter(|b| b.kind == kind)
        .skip(keep)
        .map(|b| b.path)
        .collect();
    for p in &old {
        let _ = fs::remove_file(p);
    }
    old
}

fn prepare_dir(dir: &Path) -> Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir).or_internal()?;
    for e in fs::read_dir(dir).or_internal()?.flatten() {
        if e.file_name().to_str().is_some_and(is_temp) {
            let _ = fs::remove_file(e.path());
        }
    }
    Ok(())
}

/// Make the copy a standalone file and prove it is a sound database before it gets its real name.
/// The online backup copies the WAL flag along; DELETE mode leaves no -wal/-shm beside the file.
fn verify_copy(path: &Path) -> Result<()> {
    let copy = Connection::open(path).or_internal()?;
    let _: String = copy
        .query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))
        .or_internal()?;
    let result: String = copy
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .or_internal()?;
    if result != "ok" {
        return Err(internal(format!("backup failed integrity_check: {result}")));
    }
    copy.close().map_err(|(_, e)| internal(e))
}

fn finish(
    tmp: &Path,
    path: &Path,
    kind: BackupKind,
    at: &str,
    v: Option<i64>,
) -> Result<BackupInfo> {
    verify_copy(tmp)?;
    // The copy holds everything the DB does; nobody else on the machine needs to read it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp, fs::Permissions::from_mode(0o600)).or_internal()?;
    }
    fs::rename(tmp, path).or_internal()?;
    Ok(BackupInfo {
        path: path.to_owned(),
        kind,
        at: stamp_to_iso(&stamp(at)?),
        bytes: fs::metadata(path).or_internal()?.len(),
        schema_version: v,
    })
}

/// Removes the temporary copy however the backup ends.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Copy taken just before migrations touch an existing database (§7.2 step 1). Nothing else runs
/// yet, so a blocking `VACUUM INTO` is fine here (and gives a compact, consistent file). Older
/// copies stay until [`prune_premigrate`]: a migration that fails is retried at every start, and
/// each retry would push out a copy the person may need.
pub(crate) fn backup_before_migrate(
    conn: &Connection,
    dir: &Path,
    from_version: i64,
    now: &str,
) -> Result<BackupInfo> {
    prepare_dir(dir)?;
    let name = format!("captain-v{from_version}-premigrate-{}.db", stamp(now)?);
    let tmp = TempFile(dir.join(format!(".{name}.tmp")));
    let target = tmp.0.to_string_lossy().into_owned();
    conn.execute("VACUUM INTO ?1", [&target])
        .map_err(|e| not_copied(conn, dir, from_version, &e))?;
    finish(
        &tmp.0,
        &dir.join(&name),
        BackupKind::Premigrate,
        now,
        Some(from_version),
    )
}

/// How large the database is, rounded up.
pub(crate) fn size_mb(conn: &Connection) -> i64 {
    let bytes = conn
        .query_row(
            "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0);
    bytes / 1_000_000 + 1
}

/// Most likely the disk has no room for a second copy: only "database or disk is full" was said, and
/// not that it was about an upgrade, nor how much it needs (exploratory test, 12/23).
fn not_copied(conn: &Connection, dir: &Path, from: i64, e: &rusqlite::Error) -> CaptainError {
    let mb = size_mb(conn);
    internal(format!(
        "the database (v{from}) was not upgraded: copying it first failed: {e}"
    ))
    .hint(format!(
        "nothing was changed; the copy needs about {mb} MB in \"{}\": free some space, then start Quoll again",
        dir.display()
    ))
}

/// After a migration went through: all but the newest copies go.
pub(crate) fn prune_premigrate(dir: &Path) {
    let _ = prune_backups(dir, BackupKind::Premigrate, DEFAULT_PREMIGRATE_KEEP);
}

impl Core {
    /// Online backup of the live database (§5.7), `pages_per_step` pages at a time. The file
    /// appears under its final name only once it opens and passes `integrity_check`; then all but
    /// the newest `keep` daily backups are deleted. Returns the backup and the pruned paths.
    pub fn backup(
        &self,
        dir: &Path,
        now: &str,
        keep: Option<usize>,
    ) -> Result<(BackupInfo, Vec<PathBuf>)> {
        prepare_dir(dir)?;
        let name = format!("captain-{}.db", stamp(now)?);
        let tmp = TempFile(dir.join(format!(".{name}.tmp")));
        {
            let mut dst = Connection::open(&tmp.0).or_internal()?;
            let b = Backup::new(&self.conn, &mut dst).or_internal()?;
            b.run_to_completion(256, Duration::ZERO, None)
                .or_internal()?;
        }
        let info = finish(&tmp.0, &dir.join(&name), BackupKind::Daily, now, None)?;
        let pruned = prune_backups(dir, BackupKind::Daily, keep.unwrap_or(DEFAULT_DAILY_KEEP));
        Ok((info, pruned))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        assert_eq!(
            stamp("2026-12-18T07:50:00.123Z").unwrap(),
            "20261218T075000Z"
        );
        assert_eq!(
            parse_backup_name("captain-20261218T075000Z.db"),
            Some((BackupKind::Daily, "2026-12-18T07:50:00.000Z".into(), None))
        );
        assert_eq!(
            parse_backup_name("captain-v12-premigrate-20261218T075000Z.db"),
            Some((
                BackupKind::Premigrate,
                "2026-12-18T07:50:00.000Z".into(),
                Some(12)
            ))
        );
        assert_eq!(parse_backup_name("claude.json.20261218"), None);
        assert_eq!(
            parse_backup_name("captain-v-premigrate-20261218T075000Z.db"),
            None
        );
        assert!(is_temp(".captain-20261218T075000Z.db.tmp"));
    }
}
