//! Opening the database and bringing its schema up to date (§5, §7.2).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::backup::{BackupInfo, backup_before_migrate, list_backups, prune_premigrate, size_mb};
use crate::error::{ErrorExt, OrInternal, err, internal};
use crate::sql::Obj;
use crate::{Core, Result};
use captain_protocol::{CaptainError, ErrorCode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

macro_rules! migration {
    ($v:literal, $name:literal, $file:literal) => {
        Migration {
            version: $v,
            name: $name,
            sql: include_str!(concat!("../migrations/", $file)),
        }
    };
}

/// Append only. Never edit a migration that has shipped: add the next one. 0001–0016 are the TS
/// daemon's, byte for byte (tests/migrations.rs checks), so both daemons agree on those versions.
pub const MIGRATIONS: &[Migration] = &[
    migration!(1, "init", "0001_init.sql"),
    migration!(2, "cleanup_jobs", "0002_cleanup_jobs.sql"),
    migration!(3, "ask_request_id", "0003_ask_request_id.sql"),
    migration!(4, "worktrees", "0004_worktrees.sql"),
    migration!(5, "captain_messages", "0005_captain_messages.sql"),
    migration!(6, "sources", "0006_sources.sql"),
    migration!(7, "checkpoints", "0007_checkpoints.sql"),
    migration!(8, "verdicts", "0008_verdicts.sql"),
    migration!(9, "task_commits", "0009_task_commits.sql"),
    migration!(10, "task_repo", "0010_task_repo.sql"),
    migration!(11, "ask_close", "0011_ask_close.sql"),
    migration!(12, "plan_options", "0012_plan_options.sql"),
    migration!(13, "task_no_repo", "0013_task_no_repo.sql"),
    migration!(14, "plans_comments", "0014_plans_comments.sql"),
    migration!(15, "run_cost_base", "0015_run_cost_base.sql"),
    migration!(16, "run_purpose", "0016_run_purpose.sql"),
    // Rust only from here: the TS daemon refuses v17+ (rollback = restore the pre-switch backup).
    migration!(17, "trials", "0017_trials.sql"),
    migration!(18, "wiki", "0018_wiki.sql"),
    migration!(19, "run_agent_status", "0019_run_agent_status.sql"),
    migration!(20, "ask_options", "0020_ask_options.sql"),
    migration!(21, "task_pr_per_subtask", "0021_task_pr_per_subtask.sql"),
    migration!(22, "code_comments", "0022_code_comments.sql"),
    migration!(23, "plan_parts", "0023_plan_parts.sql"),
    migration!(24, "events_by_type", "0024_events_by_type.sql"),
    migration!(25, "ask_reason", "0025_ask_reason.sql"),
    migration!(26, "lessons", "0026_lessons.sql"),
    migration!(27, "until_merged", "0027_until_merged.sql"),
    migration!(28, "lessons_by_default", "0028_lessons_by_default.sql"),
    migration!(29, "lessons_given", "0029_lessons_given.sql"),
    migration!(30, "lessons_tidied", "0030_lessons_tidied.sql"),
    migration!(31, "ask_goes_on_with", "0031_ask_goes_on_with.sql"),
    migration!(32, "plan_mockup", "0032_plan_mockup.sql"),
    migration!(33, "mockup_comments", "0033_mockup_comments.sql"),
    migration!(34, "task_verify", "0034_task_verify.sql"),
    migration!(35, "lesson_scripts", "0035_lesson_scripts.sql"),
    migration!(36, "task_reshaped", "0036_task_reshaped.sql"),
    migration!(37, "handed_on", "0037_handed_on.sql"),
];

/// How [`Core::open`] treats an existing file.
#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    /// Where to copy an existing database before migrations change it (§7.2 step 1). Without it no
    /// copy is made (tests, `:memory:`). A missing or empty database is refused when there are
    /// backups in it.
    pub backups_dir: Option<PathBuf>,
    /// The time to stamp that copy with (ISO-8601 UTC); now when absent.
    pub now: Option<String>,
    /// The migrations to apply; [`MIGRATIONS`] when absent. Tests pass a prefix.
    pub migrations: Option<&'static [Migration]>,
}

pub(crate) fn schema_version(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .or_internal()
}

/// Apply pending migrations, each in its own transaction together with the version bump, so a
/// crash leaves the schema at a whole version. A database newer than this build is refused rather
/// than guessed at: an old daemon writing to a newer schema could corrupt it.
pub(crate) fn migrate(conn: &mut Connection, migrations: &[Migration]) -> Result<(i64, i64)> {
    let from = schema_version(conn)?;
    let latest = migrations.last().map_or(0, |m| m.version);
    if from > latest {
        return Err(err(
            ErrorCode::VersionMismatch,
            format!("database schema is v{from}, this build knows up to v{latest}"),
        )
        .hint("upgrade captain, or restore a backup made by this version"));
    }
    for m in migrations.iter().filter(|m| m.version > from) {
        let tx = conn.transaction().or_internal()?;
        tx.execute_batch(m.sql).or_internal()?;
        tx.pragma_update(None, "user_version", m.version)
            .or_internal()?;
        tx.commit().or_internal()?;
    }
    Ok((from, from.max(latest)))
}

/// Every step of a restore of `backup`, for a person whose daemon does not start: an install ships
/// no design doc to point to. The -wal belongs to the old captain.db: left behind it is applied to the
/// restored copy (no effect, or a malformed database); deleted, the replaced database loses its
/// newest changes.
fn restore_steps(db: &str, backup: &str) -> String {
    format!(
        "1. quit the Quoll app (it would start the daemon again), then capi daemon stop; \
         2. move \"{db}\", \"{db}-wal\" and \"{db}-shm\" (those that exist) together into a new folder, \
         leaving and deleting none of them; \
         3. copy {backup} to \"{db}\"; \
         4. capi daemon start"
    )
}

/// The newest backup this build can open, for the steps above. A daily one does not say its schema.
fn backup_for(dir: &Path, latest: i64) -> String {
    list_backups(dir)
        .iter()
        .find(|b| b.schema_version.is_some_and(|v| v <= latest))
        .map_or_else(
            || format!("a backup this version made from \"{}\"", dir.display()),
            |b| format!("\"{}\"", b.path.display()),
        )
}

/// A missing or empty database beside backups of one is an accident (a cleanup tool, a half-done
/// restore), not a new install. Started empty, the daemon shows no tasks and says nothing, and
/// after a week its daily backups of the empty database have replaced every good one.
fn refuse_lost_database(path: &Path, backups: &Path) -> Result<()> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 0) {
        return Ok(());
    }
    let Some(newest) = list_backups(backups).into_iter().next() else {
        return Ok(());
    };
    let db = path.display();
    Err(err(
        ErrorCode::NotFound,
        format!("the database \"{db}\" is missing or empty, but there are backups of it"),
    )
    .hint(format!(
        "{}. To start empty on purpose, move \"{}\" away",
        restore_newest(path, &newest),
        backups.display()
    )))
}

/// Every step back to the backup `newest` of the database at `path`.
#[must_use]
pub fn restore_newest(path: &Path, newest: &BackupInfo) -> String {
    format!(
        "restore the newest one (everything after {} is lost): {}",
        newest.at,
        restore_steps(
            &path.display().to_string(),
            &format!("\"{}\"", newest.path.display())
        )
    )
}

/// What `SQLite` finds wrong with the file, if it is damaged rather than busy or unreadable.
fn damage(path: &Path) -> Option<String> {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    match conn.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0)) {
        Ok(said) => (said != "ok").then_some(said),
        Err(e) => {
            let damaged = matches!(e.sqlite_error_code(), Some(NotADatabase | DatabaseCorrupt));
            damaged.then(|| e.to_string())
        }
    }
}

/// `e` as it is, unless the file is damaged: "file is not a database" named neither the file nor
/// the backups beside it (exploratory I65, 12/23).
#[must_use]
pub fn damaged(e: CaptainError, path: &Path, backups: &Path) -> CaptainError {
    let Some(what) = damage(path) else {
        return e;
    };
    let said = format!("the database \"{}\" is damaged: {what}", path.display());
    match list_backups(backups).into_iter().next() {
        Some(newest) => err(ErrorCode::Internal, format!("{said}; there are backups of it"))
            .hint(restore_newest(path, &newest)),
        None => err(ErrorCode::Internal, said).hint(format!(
            "there is no backup in \"{}\"; keep the file and any copy of it, for example from Time Machine",
            backups.display()
        )),
    }
}

/// The daemon is restarted after this error and would copy the database again each time, so the
/// copy just taken goes when it holds nothing the database itself does not: the failed migration
/// was rolled back. One that got part of the way keeps its copy, the only one of the old schema.
fn migration_failed(
    conn: &Connection,
    copy: &BackupInfo,
    from: i64,
    to: i64,
    e: &CaptainError,
) -> CaptainError {
    let now = schema_version(conn).ok();
    let kept = if now == Some(from) {
        let _ = std::fs::remove_file(&copy.path);
        format!("the database is unchanged (v{from})")
    } else {
        format!("the database from before is in \"{}\"", copy.path.display())
    };
    // The older version would not open a database that got part of the way, and need not: with room
    // on the disk the next start goes on from there (exploratory test, 12/25).
    let next = if e.body.message.contains("disk is full") {
        let mb = 2 * size_mb(conn);
        format!("free about {mb} MB on this disk, then start Quoll again: it goes on from here")
    } else {
        "install the version you had before with capi upgrade --version <tag> --allow-downgrade"
            .to_owned()
    };
    err(
        e.code(),
        format!(
            "upgrading the database from v{from} to v{to} failed: {}",
            e.body.message
        ),
    )
    .hint(format!("{kept}; {next}"))
}

/// Only the user reads the database: it holds every task, message and secret reference.
fn private_file(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).or_internal()
}

impl Core {
    /// Open (or create) the database and bring its schema up to date. The daemon is the only
    /// process that opens the file (§3), so WAL plus a short busy timeout is enough; the timeout
    /// only covers the online backup and external read-only tools.
    ///
    /// Returns the copy taken before migrating, if one was.
    pub fn open(path: &Path, opts: &OpenOptions) -> Result<(Self, Option<BackupInfo>)> {
        if let Some(backups) = &opts.backups_dir {
            refuse_lost_database(path, backups)?;
        }
        let conn = Connection::open(path).or_internal()?;
        // Before anything is written: SQLite gives the -wal and -shm files the database's mode.
        private_file(path)?;
        let opened = Self::init(conn, opts).map_err(|e| match &opts.backups_dir {
            Some(backups) => damaged(e, path, backups),
            None => e,
        })?;
        // Files left by an older build that made them 0644.
        for suffix in ["-wal", "-shm"] {
            let mut side = path.as_os_str().to_owned();
            side.push(suffix);
            let side = PathBuf::from(side);
            if side.exists() {
                private_file(&side)?;
            }
        }
        Ok(opened)
    }

    /// A fresh in-memory database with every migration applied. For tests.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().or_internal()?;
        Self::init(conn, &OpenOptions::default()).map(|(c, _)| c)
    }

    fn init(mut conn: Connection, opts: &OpenOptions) -> Result<(Self, Option<BackupInfo>)> {
        // journal_mode answers with a row, so it is read rather than set with pragma_update.
        let _: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
            .or_internal()?;
        conn.execute_batch(
            "PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 2000;",
        )
        .or_internal()?;
        // A transaction that begins by reading may not wait when it comes to writing: SQLite answers
        // "database is locked" at once, whatever the timeout. Commands therefore begin as writers.
        conn.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
        let migrations = opts.migrations.unwrap_or(MIGRATIONS);
        let from = schema_version(&conn)?;
        let latest = migrations.last().map_or(0, |m| m.version);
        let mut backup = None;
        // Version 0 is a new file: nothing to lose. A newer schema is refused by migrate below.
        if let Some(dir) = &opts.backups_dir
            && from > 0
            && from < latest
        {
            let now = opts.now.clone().unwrap_or_else(crate::now_iso);
            backup = Some(backup_before_migrate(&conn, dir, from, &now)?);
        }
        if let Err(e) = migrate(&mut conn, migrations) {
            if e.code() == ErrorCode::VersionMismatch
                && let Some(dir) = &opts.backups_dir
            {
                return Err(err(ErrorCode::VersionMismatch, e.body.message)
                    .hint(format!(
                        "upgrade captain, or restore a backup made by this version (everything after it is lost): {}",
                        restore_steps(
                            conn.path().unwrap_or("captain.db"),
                            &backup_for(dir, latest)
                        )
                    )));
            }
            if let Some(b) = &backup {
                return Err(migration_failed(&conn, b, from, latest, &e));
            }
            return Err(e);
        }
        if let (Some(dir), Some(_)) = (&opts.backups_dir, &backup) {
            prune_premigrate(dir);
        }
        if from < latest {
            // `capi upgrade` reads the schema version from the file itself, which has it only once
            // the -wal is written back. A busy reader is no reason not to start.
            let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        }
        Ok((Self::with_conn(conn), backup))
    }

    /// Move everything from the -wal into the database file and close it, so that `captain.db`
    /// alone is complete once the daemon has stopped and no old -wal can meet a restored backup.
    pub fn close(self) -> Result<()> {
        // Closing checkpoints too, but only as the last connection and without reporting a failure.
        let busy: bool = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .or_internal()?;
        self.conn.close().map_err(|(_, e)| internal(e))?;
        if busy {
            return Err(internal(
                "another program has the database open: captain.db-wal still holds changes",
            ));
        }
        Ok(())
    }

    /// The schema version of the open database (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<i64> {
        schema_version(&self.conn)
    }
}

impl Core {
    /// Every row of every table, in insertion order, with columns as stored. For diagnostics
    /// (`capi db dump`) and the parity tests against the TS core; nothing reads it to decide.
    pub fn dump_tables(&self) -> Result<BTreeMap<String, Vec<Obj>>> {
        let names = crate::sql::pluck_strings(
            &self.conn,
            // Plain tables only: the wiki's FTS index and its shadow tables are derived data.
            "SELECT name FROM pragma_table_list WHERE schema = 'main' AND type = 'table'
             AND name NOT LIKE 'sqlite_%' ORDER BY name",
            &[],
        )?;
        let mut out = BTreeMap::new();
        for name in names {
            let mut stmt = self
                .conn
                .prepare(&format!("SELECT * FROM \"{name}\" ORDER BY rowid"))
                .or_internal()?;
            let mut rows = stmt.query([]).or_internal()?;
            let mut list = Vec::new();
            while let Some(row) = rows.next().or_internal()? {
                list.push(crate::sql::raw_row(row)?);
            }
            out.insert(name, list);
        }
        Ok(out)
    }
}
