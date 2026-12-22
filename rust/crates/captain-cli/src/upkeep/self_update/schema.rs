//! Whether the build about to be installed can open this home's database. A daemon refuses a schema
//! newer than its own, so going back across a migration used to report success and leave Captain
//! unable to start.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use captain_protocol::{CaptainError, ErrorCode};

use super::releases::parse_version;
use crate::upkeep::layout::{CLI_NAME, SCHEMA_FILE, read_build_file};

/// `PRAGMA user_version` from the file's header (big-endian at byte 60 of the `SQLite` format). The
/// daemon writes it back from the -wal right after migrating, so it is right while it runs too.
#[must_use]
pub fn database_schema(db: &Path) -> Option<i64> {
    let mut header = [0u8; 64];
    std::fs::File::open(db).ok()?.read_exact(&mut header).ok()?;
    let version = header[60..].try_into().ok()?;
    header
        .starts_with(b"SQLite format 3\0")
        .then(|| i64::from(i32::from_be_bytes(version)))
}

/// The newest schema a build opens: its `SCHEMA` file, or what is known of the releases from before
/// that file. `None`: unknown (a main or local build of that time), so nothing is refused.
#[must_use]
pub fn build_schema(build: &Path, version: Option<&str>) -> Option<i64> {
    if let Some(s) = read_build_file(build, SCHEMA_FILE) {
        return s.parse().ok();
    }
    let v = parse_version(version?)?;
    if !v.pre.is_empty() {
        return None;
    }
    match (v.major, v.minor, v.patch) {
        (0, 2, 0) => Some(18),
        (0, 3, 0 | 1) => Some(20),
        (0, 3, 2) => Some(21),
        _ => None,
    }
}

/// The newest copy a migration left that a build knowing up to `schema` opens.
fn backup_for(backups: &Path, schema: i64) -> Option<PathBuf> {
    std::fs::read_dir(backups)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let (v, stamp) = name
                .strip_prefix("captain-v")?
                .strip_suffix(".db")?
                .split_once("-premigrate-")?;
            let v: i64 = v.parse().ok()?;
            (v <= schema).then(|| (stamp.to_owned(), e.path()))
        })
        .max()
        .map(|(_, path)| path)
}

/// Refuse a build that knows only up to `build` when the database in `home` is newer.
pub fn check(home: &Path, build: Option<i64>) -> Result<(), CaptainError> {
    let path = home.join("captain.db");
    let (Some(build), Some(have)) = (build, database_schema(&path)) else {
        return Ok(());
    };
    if have <= build {
        return Ok(());
    }
    let db = path.display();
    let backups = home.join("backups");
    let copy = backup_for(&backups, build).map_or_else(
        || {
            format!(
                "copy a database of that version to \"{db}\" (none was found in \"{}\")",
                backups.display()
            )
        },
        |b| format!("copy \"{}\" to \"{db}\"", b.display()),
    );
    Err(CaptainError::new(
        ErrorCode::Conflict,
        format!(
            "that version cannot open this database (schema v{have}, it knows up to v{build}): nothing was changed"
        ),
    )
    .with_hint(format!(
        "to go back, an older database has to go in first, and everything done since is lost: \
         1. quit the Captain app, then {CLI_NAME} daemon stop; \
         2. move \"{db}\", \"{db}-wal\" and \"{db}-shm\" (those that exist) together into a new folder; \
         3. {copy}; \
         4. run this command again"
    )))
}
