//! A variant's diff as the tab shows it: the file list from `trial.diff`, then each file's patch
//! read one by one (the most [`DIFF_FILES`]), handed to the shared diff view (line C's).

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
    /// `#1 对比基线`, `#1 ↔ #2`.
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
        b.map_or_else(|| format!("#{a} 对比基线"), |b| format!("#{a} ↔ #{b}"))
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
}
