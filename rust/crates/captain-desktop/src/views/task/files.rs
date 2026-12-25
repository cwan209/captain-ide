//! The files a task made, whether or not its agent registered them as artifacts (Luke 12/23: a
//! finished HTML report was hard to find). A task without a repository: everything in its folder
//! (`code.tree`). One in a repository: the documents it added (`code.diff`); its code is on the code
//! tab. The folder comes from `code.dir`; when each was written is read from the disk, since the app
//! runs on the machine the agents work on. Platform-free.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};

use super::menu::calls::Call;
use crate::store::model::ago;

/// This many show before 还有 N 个.
pub const SHOWN: usize = 3;
/// Reading more than this from the disk would not help anyone find one.
const MAX_READ: usize = 2000;

/// Folders tools fill by themselves.
const TOOL_DIRS: [&str; 5] = ["node_modules", "__pycache__", "target", "venv", "dist-info"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// From the task's folder.
    pub path: String,
    /// Seconds since 1970 it was last written.
    pub at: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Tree {
    files: Vec<String>,
}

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

/// Which files changed; the patch itself is not needed, so next to nothing of it is asked for.
#[must_use]
pub fn diff_call(task: &str) -> Call {
    Call::new("code.diff", json!({ "taskId": task, "maxBytes": 1 }), "")
}

#[must_use]
pub fn tree_call(task: &str) -> Call {
    Call::new("code.tree", json!({ "taskId": task }), "")
}

#[must_use]
pub fn dir_call(task: &str) -> Call {
    Call::new("code.dir", json!({ "taskId": task }), "")
}

/// `code.tree`'s files without hidden ones and what tools leave behind.
#[must_use]
pub fn names(tree: &Value) -> Vec<String> {
    let tree: Tree = serde_json::from_value(tree.clone()).unwrap_or_default();
    kept(tree.files)
}

/// The documents `code.diff` says a task added, committed or not.
#[must_use]
pub fn documents(diff: &Value) -> Vec<String> {
    let diff: Diff = serde_json::from_value(diff.clone()).unwrap_or_default();
    let added = |f: &Changed| matches!(f.status.as_str(), "added" | "untracked");
    let files = diff.files.into_iter().filter(added);
    kept(files.map(|f| f.path).filter(|p| rank(p) <= NOTES).collect())
}

/// Folders a repository keeps the pictures of its own product in.
const ASSET_DIRS: [&str; 7] = [
    "public",
    "assets",
    "static",
    "images",
    "img",
    "icons",
    "resources",
];

/// The pictures `code.diff` says a task added to show its work, not to ship them.
#[must_use]
pub fn pictures(diff: &Value) -> Vec<String> {
    let diff: Diff = serde_json::from_value(diff.clone()).unwrap_or_default();
    let added = |f: &Changed| matches!(f.status.as_str(), "added" | "untracked");
    let own = |p: &String| p.split('/').any(|part| ASSET_DIRS.contains(&part));
    let files = diff.files.into_iter().filter(added).map(|f| f.path);
    kept(files.filter(|p| is_picture(p) && !own(p)).collect())
}

/// One the app can draw small.
#[must_use]
pub fn is_picture(path: &str) -> bool {
    matches!(
        extension(path).as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp"
    )
}

fn kept(mut files: Vec<String>) -> Vec<String> {
    files.retain(|f| {
        !f.split('/')
            .any(|part| part.starts_with('.') || TOOL_DIRS.contains(&part))
    });
    // By name, a report written in Chinese is the last of thousands.
    files.sort_by_key(|f| rank(f));
    files.truncate(MAX_READ);
    files
}

/// Reads when each was written, best first. `since`: only files written after it, for a folder that
/// is the person's own and held files before the task.
#[must_use]
pub fn read(dir: &Path, names: Vec<String>, since: Option<i64>) -> Vec<File> {
    let mut files: Vec<File> = names
        .into_iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(dir.join(&path)).ok()?;
            let written = meta.modified().ok()?;
            // A copy keeps the old file's time: when it came to be here counts too.
            let at = meta.created().map_or(written, |c| c.max(written));
            let at = seconds(at);
            (meta.is_file() && since.is_none_or(|s| at >= s)).then_some(File { path, at })
        })
        .collect();
    files.sort_by(|a, b| (rank(&a.path), -a.at, &a.path).cmp(&(rank(&b.path), -b.at, &b.path)));
    files
}

fn seconds(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or_default()
}

/// [`rank`] of Markdown.
const NOTES: u8 = 1;

/// What a person opens to read comes before notes, then pictures and data, then scripts and logs.
fn rank(path: &str) -> u8 {
    match extension(path).as_str() {
        "html" | "htm" | "pdf" | "docx" | "pptx" | "xlsx" => 0,
        "md" => NOTES,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "csv" | "txt" => 2,
        _ => 3,
    }
}

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

impl File {
    /// `REPORT.html`, and the folder it is in, if any.
    #[must_use]
    pub fn name(&self) -> (&str, Option<&str>) {
        match self.path.rsplit_once('/') {
            Some((dir, name)) => (name, Some(dir)),
            None => (&self.path, None),
        }
    }

    /// `3 分钟前 · data/raw`.
    #[must_use]
    pub fn note(&self, now: i64) -> String {
        let when = ago(now - self.at);
        match self.name().1 {
            Some(dir) => format!("{when} · {dir}"),
            None => when,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(files: &[File]) -> Vec<&str> {
        files.iter().map(|f| f.path.as_str()).collect()
    }

    #[test]
    fn hidden_files_and_tool_folders_are_left_out() {
        let tree = json!({"files": [".DS_Store", ".venv/x.py", "REPORT.html", "a/b.csv",
            "node_modules/x/index.js", "src/__pycache__/m.pyc"]});
        assert_eq!(names(&tree), ["REPORT.html", "a/b.csv"]);
        assert!(names(&json!({})).is_empty());
        let mut many: Vec<_> = (0..MAX_READ).map(|i| format!("many/{i}.txt")).collect();
        many.push("报告/周报.md".into());
        let names = names(&json!({ "files": many }));
        assert_eq!((names.len(), names[0].as_str()), (MAX_READ, "报告/周报.md"));
    }

    #[test]
    fn in_a_repository_only_the_documents_a_task_added_count() {
        let f = |path: &str, status: &str| json!({"path": path, "status": status, "tasks": []});
        let diff = json!({"files": [f("REPORT.md", "added"), f("README.md", "modified"),
            f("src/lib.rs", "added"), f("out/page.html", "untracked"), f("old.md", "deleted")]});
        assert_eq!(documents(&diff), ["out/page.html", "REPORT.md"]);
    }

    #[test]
    fn pictures_of_the_work_are_not_those_of_the_product() {
        let f = |path: &str, status: &str| json!({"path": path, "status": status, "tasks": []});
        let diff = json!({"files": [f("docs/Home.PNG", "added"), f("public/logo.png", "added"),
            f("shots/a.jpg", "modified"), f("REPORT.md", "added"), f("app/icon.svg", "added")]});
        assert_eq!(pictures(&diff), ["docs/Home.PNG"]);
    }

    #[test]
    fn what_a_person_reads_comes_first_then_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        for name in ["a.py", "data.csv", "old.md", "REPORT.html"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let all = |since| {
            let names = ["a.py", "data.csv", "old.md", "REPORT.html", "gone.md"];
            read(dir.path(), names.map(str::to_owned).to_vec(), since)
        };
        assert_eq!(
            paths(&all(None)),
            ["REPORT.html", "old.md", "data.csv", "a.py"]
        );
        // Files that were in the person's folder before the task are not its work.
        assert_eq!(all(Some(seconds(old))).len(), 4);
        let later = seconds(SystemTime::now()) + 60;
        assert!(all(Some(later)).is_empty());
    }

    #[test]
    fn a_file_says_when_and_where() {
        let f = File {
            path: "data/raw/t.csv".into(),
            at: 1000,
        };
        assert_eq!(f.name(), ("t.csv", Some("data/raw")));
        assert_eq!(f.note(1180), "3 分钟前 · data/raw");
    }
}
