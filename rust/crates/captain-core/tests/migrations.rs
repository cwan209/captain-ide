// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The Rust core opens the TS core's database: the same migrations make the same schema, and an
//! old database (v12, before run cost bases and run purposes) migrates to the same rows. Goldens
//! were recorded from the TS core before it was removed. They stop at v16, the TS daemon's last version: from
//! v17 (trials) the schema is Rust only.

use std::fs;
use std::path::Path;

use captain_core::{Core, MIGRATIONS, Migration, OpenOptions};
use rusqlite::Connection;
use serde_json::{Map, Value, json};

/// How many of [`MIGRATIONS`] the TS daemon also has.
const TS_LAST: usize = 16;

fn golden() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity/migrations.json");
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn schema(path: &Path) -> Value {
    let conn = Connection::open(path).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok(json!({
                "type": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "tbl_name": r.get::<_, String>(2)?,
                "sql": r.get::<_, Option<String>>(3)?,
            }))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    Value::Array(rows)
}

/// Numbers as f64 (JS has one number type).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

#[test]
fn fresh_database_has_the_ts_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let core = Core::open(
        &path,
        &OpenOptions {
            migrations: Some(&MIGRATIONS[..TS_LAST]),
            ..OpenOptions::default()
        },
    )
    .unwrap()
    .0;
    assert_eq!(core.schema_version().unwrap(), 16);
    drop(core);
    let got = schema(&path);
    let want = &golden()["schema"];
    assert!(
        same(&got, want),
        "schema differs from TS:\nTS   {want}\nRust {got}"
    );
}

#[test]
fn v12_database_migrates_like_ts() {
    let g = golden();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v12.db");
    let old = Core::open(
        &path,
        &OpenOptions {
            migrations: Some(&MIGRATIONS[..12]),
            ..OpenOptions::default()
        },
    )
    .unwrap()
    .0;
    assert_eq!(old.schema_version().unwrap(), 12);
    drop(old);
    let conn = Connection::open(&path).unwrap();
    for sql in g["seed"].as_array().unwrap() {
        conn.execute_batch(sql.as_str().unwrap()).unwrap();
    }
    drop(conn);

    let backups = dir.path().join("backups");
    let (core, backup) = Core::open(
        &path,
        &OpenOptions {
            backups_dir: Some(backups.clone()),
            now: Some("2026-12-18T00:00:00.000Z".into()),
            migrations: Some(&MIGRATIONS[..TS_LAST]),
        },
    )
    .unwrap();
    let backup = backup.expect("a premigrate backup");
    assert_eq!(backup.schema_version, Some(12));
    // In the file itself while it is open: `capi upgrade` reads it there.
    let header = fs::read(&path).unwrap();
    let latest = i32::try_from(TS_LAST).unwrap();
    assert_eq!(header[60..64], latest.to_be_bytes());
    assert!(backup.path.starts_with(&backups) && backup.path.exists());

    let tables = Value::Object(
        core.dump_tables()
            .unwrap()
            .into_iter()
            .map(|(k, rows)| {
                (
                    k,
                    Value::Array(rows.into_iter().map(Value::Object).collect()),
                )
            })
            .collect::<Map<_, _>>(),
    );
    assert!(
        same(&tables, &g["tables"]),
        "migrated rows differ from TS:\nTS   {}\nRust {tables}",
        g["tables"]
    );
}

#[test]
fn newer_database_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.db");
    drop(Core::open(&path, &OpenOptions::default()).unwrap());
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    let err = Core::open(&path, &OpenOptions::default()).unwrap_err();
    assert_eq!(err.body.code.as_str(), "version_mismatch", "{err:?}");

    // The daemon's way: the refusal itself must carry every restore step, naming all three files.
    let opts = OpenOptions {
        backups_dir: Some(dir.path().join("backups")),
        ..OpenOptions::default()
    };
    let err = Core::open(&path, &opts).unwrap_err();
    let hint = err.body.hint.unwrap();
    let db = fs::canonicalize(&path).unwrap();
    let db = db.to_str().unwrap();
    for part in [
        "capi daemon stop",
        &format!("\"{db}\", \"{db}-wal\" and \"{db}-shm\""),
        dir.path().join("backups").to_str().unwrap(),
        "capi daemon start",
    ] {
        assert!(hint.contains(part), "{part} not in: {hint}");
    }
    assert!(!hint.contains("docs/"), "{hint}");

    // Of several, the one to copy is named: the newest that this build can open.
    let backups = dir.path().join("backups");
    fs::create_dir_all(&backups).unwrap();
    for v in [
        "v3-premigrate-20261220",
        "v9-premigrate-20261221",
        "v98-premigrate-20261222",
    ] {
        fs::write(backups.join(format!("captain-{v}T030000Z.db")), b"x").unwrap();
    }
    let hint = Core::open(&path, &opts).unwrap_err().body.hint.unwrap();
    assert!(
        hint.contains("copy \"") && hint.contains("captain-v9-premigrate"),
        "{hint}"
    );
}

#[test]
fn closing_leaves_everything_in_the_database_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let wal = dir.path().join("captain.db-wal");
    let (core, _) = Core::open(&path, &OpenOptions::default()).unwrap();
    // A second connection (the online backup, a read-only tool) keeps SQLite from tidying up on
    // close by itself.
    let other = Connection::open(&path).unwrap();
    other.execute_batch("CREATE TABLE newest (x)").unwrap();
    assert!(fs::metadata(&wal).unwrap().len() > 0);
    core.close().unwrap();
    assert_eq!(fs::metadata(&wal).unwrap().len(), 0);
    let alone = dir.path().join("alone.db");
    fs::copy(&path, &alone).unwrap();
    assert!(schema(&alone).to_string().contains("newest"));
    drop(other);

    let (core, _) = Core::open(&path, &OpenOptions::default()).unwrap();
    core.close().unwrap();
    assert!(!wal.exists());
}

#[test]
fn retried_failing_migrations_keep_the_older_backups() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let backups = dir.path().join("backups");
    // Up to 0021, which adds one column; later migrations must not change what this test does.
    let upto = |n: usize| Some(&MIGRATIONS[..n]);
    let before = OpenOptions {
        migrations: upto(20),
        ..OpenOptions::default()
    };
    Core::open(&path, &before).unwrap().0.close().unwrap();
    // 0021 adds this column: it fails until the column is gone.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("ALTER TABLE tasks ADD COLUMN pr_per_subtask INTEGER")
        .unwrap();
    fs::create_dir(&backups).unwrap();
    let old = [15, 16, 17].map(|v| format!("captain-v{v}-premigrate-20261201T0000{v}Z.db"));
    for name in &old {
        fs::write(backups.join(name), b"an older copy").unwrap();
    }
    let list = || {
        let mut names: Vec<String> = fs::read_dir(&backups)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let at = |second: u32| OpenOptions {
        backups_dir: Some(backups.clone()),
        now: Some(format!("2026-12-22T00:00:{second:02}.000Z")),
        migrations: upto(21),
    };
    for second in 0..4 {
        let e = Core::open(&path, &at(second)).unwrap_err();
        assert!(e.body.message.contains("to v21 failed"), "{e:?}");
        assert!(e.body.hint.unwrap().contains("unchanged"));
        assert_eq!(list(), old);
    }
    conn.execute_batch("ALTER TABLE tasks DROP COLUMN pr_per_subtask")
        .unwrap();
    Core::open(&path, &at(5)).unwrap();
    let names = list();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(!names.contains(&old[0]), "{names:?}");
}

#[test]
fn a_lost_database_with_backups_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let backups = dir.path().join("backups");
    let opts = OpenOptions {
        backups_dir: Some(backups.clone()),
        ..OpenOptions::default()
    };
    // A new install: nothing there at all.
    let (core, _) = Core::open(&path, &opts).unwrap();
    let (backup, _) = core
        .backup(&backups, "2026-12-22T00:00:00.000Z", None)
        .unwrap();
    core.close().unwrap();

    let refused = || {
        let e = Core::open(&path, &opts).unwrap_err();
        let hint = e.body.hint.unwrap();
        assert!(hint.contains(backup.path.to_str().unwrap()), "{hint}");
        assert!(hint.contains("captain.db-wal"), "{hint}");
    };
    fs::remove_file(&path).unwrap();
    refused();
    assert!(!path.exists());
    fs::write(&path, b"").unwrap();
    refused();

    fs::copy(&backup.path, &path).unwrap();
    Core::open(&path, &opts).unwrap();
}

#[test]
fn database_files_are_private() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    fs::write(&path, b"").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let (_core, _) = Core::open(&path, &OpenOptions::default()).unwrap();
    for name in ["captain.db", "captain.db-wal", "captain.db-shm"] {
        let mode = fs::metadata(dir.path().join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}

#[test]
fn rust_only_migrations_add_only_their_tables() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    drop(Core::open(&path, &OpenOptions::default()).unwrap());
    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|o| o["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let got = names(&schema(&path));
    let mut ts = names(&golden()["schema"]);
    ts.extend(
        [
            "trial_results",
            "trial_results_created",
            "trial_variants",
            "trials",
            "trials_task",
            // v18: the wiki and artifacts.
            "artifacts",
            "artifacts_task",
            "links",
            "links_dst",
            "wiki_fts",
            "wiki_fts_config",
            "wiki_fts_content",
            "wiki_fts_data",
            "wiki_fts_delete",
            "wiki_fts_docsize",
            "wiki_fts_idx",
            "wiki_fts_insert",
            "wiki_fts_update",
            "wiki_pages",
            "wiki_pages_updated",
            // v24
            "events_type",
            // v26
            "lesson_looks",
            // v30
            "lesson_tidies",
            "lessons",
            // v29
            "lessons_given",
            "lessons_repo",
            "lessons_task",
        ]
        .map(String::from),
    );
    ts.sort();
    let mut got_sorted = got.clone();
    got_sorted.sort();
    assert_eq!(got_sorted, ts);
    let conn = Connection::open(&path).unwrap();
    let cols: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('runs')")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        cols.ends_with(&[
            "trial_id".to_owned(),
            "variant".to_owned(),
            // v19: OSC 7501 program status.
            "agent_status".to_owned(),
            "agent_status_kind".to_owned(),
        ]),
        "{cols:?}"
    );
}

#[test]
fn a_damaged_database_says_so_and_names_the_backup() {
    let dir = tempfile::tempdir().unwrap();
    let (path, backups) = (dir.path().join("captain.db"), dir.path().join("backups"));
    let opts = OpenOptions {
        backups_dir: Some(backups.clone()),
        ..OpenOptions::default()
    };
    let (core, _) = Core::open(&path, &opts).unwrap();
    core.close().unwrap();
    let good = std::fs::read(&path).unwrap();
    let mut no_header = good.clone();
    no_header[..16].fill(b'x');
    let mut holes = good.clone();
    for byte in holes.iter_mut().skip(4096).step_by(997) {
        *byte ^= 0xff;
    }
    let refused = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        let e = Core::open(&path, &opts).err().unwrap().body;
        assert!(
            e.message.contains("captain.db\" is damaged: "),
            "{}",
            e.message
        );
        // The file is all there is: it is left as it was.
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        e.hint.unwrap()
    };
    assert!(refused(&no_header).starts_with("there is no backup in "));

    std::fs::write(&path, &good).unwrap();
    let (core, _) = Core::open(&path, &opts).unwrap();
    let copy = core
        .backup(&backups, "2026-12-22T00:00:00.000Z", None)
        .unwrap()
        .0;
    core.close().unwrap();
    for bytes in [&no_header[..], &good[..good.len() / 2], &holes[..]] {
        let hint = refused(bytes);
        assert!(hint.starts_with("restore the newest one"), "{hint}");
        assert!(hint.contains(&copy.path.display().to_string()), "{hint}");
    }
}

#[test]
fn an_upgrade_that_cannot_copy_the_database_first_says_what_it_needs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let old = OpenOptions {
        migrations: Some(&MIGRATIONS[..12]),
        ..OpenOptions::default()
    };
    drop(Core::open(&path, &old).unwrap());
    let backups = dir.path().join("backups");
    // Stands for a full disk: a folder where the copy would be written.
    fs::create_dir_all(backups.join(".captain-v12-premigrate-20261223T000000Z.db.tmp")).unwrap();
    let e = Core::open(
        &path,
        &OpenOptions {
            backups_dir: Some(backups),
            now: Some("2026-12-23T00:00:00.000Z".into()),
            migrations: None,
        },
    )
    .unwrap_err();
    assert!(e.body.message.contains("(v12) was not upgraded"), "{e}");
    let hint = e.body.hint.unwrap();
    assert!(hint.contains("about 1 MB"), "{hint}");
    let conn = Connection::open(&path).unwrap();
    let v: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 12, "still the old one");
}

#[test]
fn an_upgrade_the_disk_was_too_full_for_asks_for_room_not_for_the_older_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let open = |migrations: &'static [Migration]| {
        let opts = OpenOptions {
            backups_dir: Some(dir.path().join("backups")),
            now: Some("2026-12-25T00:00:00.000Z".into()),
            migrations: Some(migrations),
        };
        Core::open(&path, &opts).map(drop)
    };
    open(&MIGRATIONS[..12]).unwrap();
    let full = |version| Migration {
        version,
        name: "full",
        sql: "PRAGMA max_page_count = 1; CREATE TABLE big AS SELECT zeroblob(5000000) AS x;",
    };
    // At its first step, and after one that went through.
    for (kept, done) in [("is unchanged (v12)", 12), ("before is in", 13)] {
        let mut steps = MIGRATIONS[..done].to_vec();
        steps.push(full(i64::try_from(done).unwrap() + 1));
        let e = open(steps.leak()).unwrap_err();
        assert!(e.body.message.contains("disk is full"), "{e}");
        let hint = e.body.hint.unwrap();
        assert!(hint.contains(kept), "{hint}");
        assert!(hint.contains("start Quoll again"), "{hint}");
        assert!(!hint.contains("--allow-downgrade"), "{hint}");
    }
    open(MIGRATIONS).unwrap();
}
