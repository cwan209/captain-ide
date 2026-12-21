//! A variant's diff as the tab shows it: the file list from `trial.diff`, then each file's patch
//! read one by one (the most [`DIFF_FILES`]), drawn with gpui-kit's diff view like the code tab.

use crate::{t, tf};
use serde::Deserialize;
use serde_json::Value;

/// The most files whose patches are read; the rest are listed by name only.
pub const DIFF_FILES: usize = 20;

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary: bool,
    /// Filled when its own read comes back.
    #[serde(skip)]
    pub patch: Option<String>,
    #[serde(skip)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffView {
    /// `#1 对比基线`, `#1 ↔ #0 原来的`, `#1 ↔ #2`. `a` 0 is #0 ticked alone: nothing to read.
    pub title: String,
    pub a: u32,
    pub b: Option<u32>,
    pub files: Vec<DiffFile>,
    /// The daemon cut the list or a patch short.
    pub truncated: bool,
    /// Patch reads still out.
    pub pending: usize,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Answer {
    files: Vec<DiffFile>,
    patch: Option<String>,
    truncated: bool,
}

impl DiffView {
    #[must_use]
    pub fn title(a: u32, b: Option<u32>) -> String {
        match b {
            None => tf!("#{a} 对比基线", "#{a} vs baseline"),
            Some(0) => tf!("#{a} ↔ #0 原来的", "#{a} ↔ #0 original"),
            Some(b) => format!("#{a} ↔ #{b}"),
        }
    }

    /// The list answer; returns the paths whose patches to read next.
    pub fn listed(&mut self, v: &Value) -> Vec<String> {
        let ans = Answer::deserialize(v).unwrap_or_default();
        self.truncated = ans.truncated;
        self.files = ans.files;
        if let (Some(patch), [only]) = (ans.patch, self.files.as_mut_slice()) {
            only.patch = Some(patch);
            return Vec::new();
        }
        let want: Vec<String> = self
            .files
            .iter()
            .filter(|f| !f.binary)
            .take(DIFF_FILES)
            .map(|f| f.path.clone())
            .collect();
        self.pending = want.len();
        want
    }

    /// One file's answer.
    pub fn part(&mut self, path: &str, result: Result<&Value, String>) {
        let Some(f) = self.files.iter_mut().find(|f| f.path == path) else {
            return;
        };
        match result {
            Ok(v) => {
                f.patch = v.get("patch").and_then(Value::as_str).map(str::to_owned);
                if v.get("truncated").and_then(Value::as_bool) == Some(true) {
                    self.truncated = true;
                }
            }
            Err(e) => f.error = Some(e),
        }
        self.pending = self.pending.saturating_sub(1);
    }

    #[must_use]
    pub fn ready(&self) -> bool {
        self.pending == 0
    }

    /// Every patch read so far, as one unified diff for the diff view.
    #[must_use]
    pub fn patch(&self) -> String {
        let parts: Vec<&str> = self
            .files
            .iter()
            .filter_map(|f| f.patch.as_deref())
            .collect();
        parts.join("\n")
    }

    /// Files listed by name only: binary, unread past [`DIFF_FILES`], or failed.
    #[must_use]
    pub fn unshown(&self) -> Vec<(String, String)> {
        self.files
            .iter()
            .filter(|f| f.patch.is_none())
            .map(|f| {
                let why = if f.binary {
                    t!("二进制文件", "Binary file").to_owned()
                } else if let Some(e) = &f.error {
                    tf!("读不了：{e}", "Cannot read: {e}")
                } else {
                    t!("文件太多，没读", "Too many files, not read").to_owned()
                };
                (f.path.clone(), why)
            })
            .collect()
    }
}
