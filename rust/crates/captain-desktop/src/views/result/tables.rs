//! The tables a task made, drawn from the SQL files it added rather than from what its agent says
//! (Luke 12/25: "主要的就是6张表，用ERD画出来就好"). Platform-free.

use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::{Value, json};

use super::sql::{self, Table};
use crate::views::task::menu::calls::Call;

/// Each is one call; nobody reads a drawing of what more migrations make.
const MOST_FILES: usize = 20;
/// More boxes than this are no picture any more.
const MOST_TABLES: usize = 24;

/// Tables made only to test with, or that a file takes back.
const ASIDE: [&str; 8] = [
    "test", "tests", "fixtures", "testdata", "spec", "examples", "seed", "seeds",
];

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Diff {
    files: Vec<Changed>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Changed {
    path: String,
    status: String,
}

/// The SQL files `code.diff` says the task added, in the order they run.
#[must_use]
pub fn files(diff: &Value) -> Vec<String> {
    let diff: Diff = serde_json::from_value(diff.clone()).unwrap_or_default();
    let mut out: Vec<String> = diff
        .files
        .into_iter()
        .filter(|f| matches!(f.status.as_str(), "added" | "untracked"))
        .map(|f| f.path)
        .filter(|p| {
            let p = p.to_ascii_lowercase();
            p.rsplit_once('.').is_some_and(|(_, e)| e == "sql")
                && !p.ends_with("down.sql")
                && !p.split('/').any(|part| ASIDE.contains(&part))
        })
        .collect();
    out.sort();
    out.truncate(MOST_FILES);
    out
}

#[must_use]
pub fn read_call(task: &str, path: &str) -> Call {
    Call::new("code.read", json!({ "taskId": task, "path": path }), "")
}

/// What `code.read` gave; nothing for a file too big to be read by anyone.
#[must_use]
pub fn content(read: &Value) -> Option<&str> {
    read.get("content").and_then(Value::as_str)
}

/// The drawing, and how many tables are in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawn {
    pub count: usize,
    /// Mermaid's `erDiagram`.
    pub source: String,
}

#[must_use]
pub fn draw<'a>(files: impl IntoIterator<Item = &'a str>) -> Option<Drawn> {
    let tables = sql::tables(files);
    let count = tables.len();
    (1..=MOST_TABLES).contains(&count).then(|| Drawn {
        count,
        source: mermaid(&tables),
    })
}

fn mermaid(tables: &[Table]) -> String {
    let mut out = "erDiagram\n".to_owned();
    for t in tables {
        let _ = writeln!(out, "  \"{}\" {{", quotable(&t.name));
        for c in &t.columns {
            let keys = [(c.primary, "PK"), (c.to.is_some(), "FK"), (c.unique, "UK")];
            let keys: Vec<_> = keys.iter().filter(|k| k.0).map(|k| k.1).collect();
            let name = word(&c.name);
            let line = format!("    {} {name} {}", word(&c.kind), keys.join(", "));
            let _ = writeln!(out, "{}", line.trim_end());
        }
        out.push_str("  }\n");
    }
    for t in tables {
        for c in &t.columns {
            // A table of another task, or one that was there before, is not in the drawing.
            let to = c.to.as_deref();
            let Some(to) = tables
                .iter()
                .find(|x| to.is_some_and(|to| x.name.eq_ignore_ascii_case(to)))
            else {
                continue;
            };
            let one = if c.required { "||" } else { "|o" };
            let alone =
                c.unique || (c.primary && t.columns.iter().filter(|c| c.primary).count() == 1);
            let many = if alone { "o|" } else { "o{" };
            let (to, from) = (quotable(&to.name), quotable(&t.name));
            let _ = writeln!(out, "  \"{to}\" {one}--{many} \"{from}\"");
        }
    }
    out
}

/// A name between quotes: the drawing's text has no way to write one inside.
fn quotable(name: &str) -> String {
    name.replace(['"', '\n'], "_")
}

/// One word, which is all a column's name or type can be there.
fn word(s: &str) -> String {
    let ok = |c: char| c.is_alphanumeric() || c == '_';
    s.chars().map(|c| if ok(c) { c } else { '_' }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::diagram::erd;

    #[test]
    fn only_the_schema_the_task_added() {
        let f = |path: &str, status: &str| json!({"path": path, "status": status, "tasks": []});
        let diff = json!({"files": [f("db/2.sql", "added"), f("db/1.sql", "untracked"),
            f("db/0.sql", "modified"), f("tests/x.sql", "added"), f("db/1.down.sql", "added"),
            f("a.rs", "added")]});
        assert_eq!(files(&diff), ["db/1.sql", "db/2.sql"]);
        assert!(files(&Value::Null).is_empty());
    }

    #[test]
    fn the_drawing_can_be_read_and_says_who_points_where() {
        let sql = "CREATE TABLE students (id int PRIMARY KEY, \"full name\" double precision);
            CREATE TABLE \"my lessons\" (id int PRIMARY KEY,
                student_id int NOT NULL REFERENCES students(id), room int REFERENCES rooms(id));
            CREATE TABLE cards (student_id int PRIMARY KEY REFERENCES students(id));";
        let drawn = draw([sql]).unwrap();
        assert_eq!(drawn.count, 3);
        let erd = erd::parse(&drawn.source).unwrap();
        let names: Vec<_> = erd.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["students", "my lessons", "cards"]);
        assert_eq!(erd.tables[1].fields[1].keys, ["FK"]);
        assert_eq!(erd.tables[2].fields[0].keys, ["PK", "FK"]);
        let ends = erd.relations.iter().map(|r| (r.from, r.to, r.to_end.many));
        assert_eq!(ends.collect::<Vec<_>>(), [(0, 1, true), (0, 2, false)]);
    }

    #[test]
    fn no_tables_or_too_many_are_no_drawing() {
        assert_eq!(draw(["SELECT 1;"]), None);
        let one = |i| format!("CREATE TABLE t{i} (id int);");
        let many: Vec<String> = (0..=MOST_TABLES).map(one).collect();
        assert_eq!(draw(many.iter().map(String::as_str)), None);
    }
}
