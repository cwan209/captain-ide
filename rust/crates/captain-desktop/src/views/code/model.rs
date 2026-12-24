//! `code.diff` / `code.tree` / `code.read` results, parsed and turned into the rows the code tab
//! shows. No GPUI here: the view only draws these rows.

use std::collections::HashSet;

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::views::Call;
use crate::{t, tf};

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FileStatus {
    Added,
    #[default]
    Modified,
    Deleted,
    Renamed,
    Copied,
    Typechange,
    Untracked,
    /// A status a newer daemon added.
    #[serde(other)]
    Other,
}

impl FileStatus {
    /// The one-letter mark git users know; the view puts it in a fixed-width column.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::Typechange => 'T',
            Self::Untracked => 'U',
            Self::Other => '?',
        }
    }
}

/// Which tree the diff was taken from. `None` = the task works in a plain directory (§15.2).
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DiffView {
    Worktree,
    Branch,
    Merged,
    #[default]
    Tree,
    None,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary: bool,
    pub tasks: Vec<String>,
}

/// A subtask whose change is not merged into this node yet.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Pending {
    pub task_id: String,
    pub title: String,
    pub files: Vec<ChangedFile>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Overlap {
    pub path: String,
    pub task_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffResult {
    pub task_id: String,
    pub view: DiffView,
    /// What the files were compared from and to: a patch kept for a file is stale once these move.
    pub base: Option<String>,
    pub head: Option<String>,
    pub files: Vec<ChangedFile>,
    pub pending: Vec<Pending>,
    pub overlaps: Vec<Overlap>,
    pub patch: Option<String>,
    pub truncated: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct TreeResult {
    pub files: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ReadResult {
    pub path: String,
    pub size: u64,
    pub binary: bool,
    pub too_large: bool,
    pub content: Option<String>,
}

/// What the file viewer shows for a `code.read` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Text(String),
    /// Binary or too large: a sentence instead of the bytes.
    Note(String),
}

impl ReadResult {
    #[must_use]
    pub fn body(&self) -> Body {
        match &self.content {
            _ if self.binary => {
                Body::Note(t!("二进制文件，不显示内容", "Binary file, content not shown").into())
            }
            _ if self.too_large => Body::Note(tf!(
                "文件太大（{}），不显示内容",
                "File too large ({}), content not shown",
                size(self.size)
            )),
            Some(text) => Body::Text(text.clone()),
            None => Body::Note(t!("读不到这个文件", "Cannot read this file").into()),
        }
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", to_f64(b) / f64::from(1 << 20)),
        b if b >= 1 << 10 => format!("{:.1} KB", to_f64(b) / f64::from(1 << 10)),
        b => format!("{b} B"),
    }
}

#[allow(clippy::cast_precision_loss)] // a display size: rounding is fine
fn to_f64(b: u64) -> f64 {
    b as f64
}

/// One row of the changed-file list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    File {
        task_id: String,
        path: String,
        /// `old → new` for a rename, else the path.
        label: String,
        /// The path before a rename.
        old: Option<String>,
        status: FileStatus,
        /// `+3 −1`, or 二进制.
        counts: String,
        /// Two subtasks touched it: they may conflict at merge.
        overlap: bool,
    },
    /// An unmerged subtask: selecting it moves the page to that node.
    Pending {
        task_id: String,
        title: String,
        files: usize,
    },
}

fn counts(f: &ChangedFile) -> String {
    if f.binary {
        return t!("二进制", "binary").into();
    }
    format!(
        "+{} −{}",
        f.additions.unwrap_or(0),
        f.deletions.unwrap_or(0)
    )
}

/// The list for a node: its files (renames as `old → new`), then the subtasks not merged yet.
#[must_use]
pub fn rows(d: &DiffResult) -> Vec<Row> {
    let overlap: HashSet<&str> = d.overlaps.iter().map(|o| o.path.as_str()).collect();
    let files = d.files.iter().map(|f| Row::File {
        task_id: d.task_id.clone(),
        path: f.path.clone(),
        label: match &f.old_path {
            Some(old) if old != &f.path => format!("{old} → {}", f.path),
            _ => f.path.clone(),
        },
        old: f.old_path.clone().filter(|old| old != &f.path),
        status: f.status,
        counts: counts(f),
        overlap: overlap.contains(f.path.as_str()),
    });
    let pending = d.pending.iter().map(|p| Row::Pending {
        task_id: p.task_id.clone(),
        title: p.title.clone(),
        files: p.files.len(),
    });
    files.chain(pending).collect()
}

/// The whole node's diff, or one file's patch.
#[must_use]
pub fn diff_call(task_id: &str, path: Option<&str>) -> Call {
    let params = match path {
        Some(p) => json!({"taskId": task_id, "path": p}),
        None => json!({"taskId": task_id}),
    };
    Call::new("code.diff", params)
}

#[must_use]
pub fn tree_call(task_id: &str) -> Call {
    Call::new("code.tree", json!({"taskId": task_id}))
}

#[must_use]
pub fn read_call(task_id: &str, path: &str) -> Call {
    Call::new("code.read", json!({"taskId": task_id, "path": path}))
}

/// A daemon result is external data: parse it, and say what was wrong if it doesn't fit.
pub fn parse<T: DeserializeOwned>(method: &str, v: Value) -> Result<T, CaptainError> {
    serde_json::from_value(v).map_err(|e| {
        CaptainError::new(
            ErrorCode::Validation,
            tf!(
                "{method} 的结果读不懂：{e}",
                "Could not read the {method} result: {e}"
            ),
        )
    })
}
