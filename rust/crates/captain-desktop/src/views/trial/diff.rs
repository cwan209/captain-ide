//! Comparing versions of a task's work: which cards are ticked, and one file at a time from each
//! side. Side by side, each column is what that version changed since the eval began, so the same
//! file reads as two answers to one brief; the other way shows only where the two differ. Patches
//! are read when their file is opened, never all at once.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::Value;

use crate::{t, tf};

/// What one read of the daemon compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Of {
    /// #0: the task's own work, as its 代码 tab shows it (`trial.diff` has no such side alone).
    Own,
    /// A variant since the trial's start.
    Variant(u32),
    /// Two versions against each other, the lower number first; 0 is the task's own work.
    Between(u32, u32),
}

impl Of {
    fn version(n: u32) -> Self {
        if n == 0 { Self::Own } else { Self::Variant(n) }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// Each version's own changes, side by side.
    #[default]
    Each,
    /// Only where the two differ.
    Between,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffFile {
    pub path: String,
    pub old_path: Option<String>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary: bool,
}

/// One file's patch, as far as it is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Patch {
    Asked,
    Read { text: String, truncated: bool },
    Failed(String),
}

/// What is known of one [`Of`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Side {
    /// None until the list is read.
    pub files: Option<Vec<DiffFile>>,
    pub error: Option<String>,
    pub patches: BTreeMap<String, Patch>,
}

/// What a column has to say about the open file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane<'a> {
    Loading,
    Failed(&'a str),
    /// This version changed nothing at all.
    Empty,
    /// It changed other files, not this one.
    Untouched,
    Binary,
    Patch {
        text: &'a str,
        truncated: bool,
    },
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Answer {
    files: Vec<DiffFile>,
    patch: Option<String>,
    truncated: bool,
}

/// The ticked cards and what was read for them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compare {
    /// In the order they were ticked, two at most.
    ticks: Vec<u32>,
    mode: Mode,
    /// The file the person opened, if any.
    opened: Option<String>,
    sides: BTreeMap<Of, Side>,
}

/// `#0 原来的`, or `#2`.
#[must_use]
pub fn name(n: u32) -> String {
    if n == 0 {
        t!("#0 原来的", "#0 original").into()
    } else {
        format!("#{n}")
    }
}

impl Compare {
    #[must_use]
    pub fn ticks(&self) -> &[u32] {
        &self.ticks
    }

    #[must_use]
    pub fn mode(&self) -> Mode {
        if self.pair().is_some() {
            self.mode
        } else {
            Mode::Each
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// Ticks or unticks a card; a third tick replaces the older of two.
    pub fn tick(&mut self, n: u32) {
        // What could not be read is tried again when the comparison changes.
        self.sides.retain(|_, s| {
            s.patches.retain(|_, p| !matches!(p, Patch::Failed(_)));
            s.error.is_none()
        });
        if let Some(at) = self.ticks.iter().position(|v| *v == n) {
            self.ticks.remove(at);
            return;
        }
        if self.ticks.len() == 2 {
            self.ticks.remove(0);
        }
        self.ticks.push(n);
    }

    pub fn close(&mut self) {
        self.ticks.clear();
        self.opened = None;
    }

    /// The two versions compared, the lower number first.
    #[must_use]
    pub fn pair(&self) -> Option<(u32, u32)> {
        match *self.ticks.as_slice() {
            [a, b] => Some((a.min(b), a.max(b))),
            _ => None,
        }
    }

    /// The columns on screen, left to right.
    #[must_use]
    pub fn columns(&self) -> Vec<Of> {
        match (self.pair(), self.mode) {
            (Some((a, b)), Mode::Between) => vec![Of::Between(a, b)],
            (Some((a, b)), Mode::Each) => vec![Of::version(a), Of::version(b)],
            (None, _) => self.ticks.iter().map(|n| Of::version(*n)).collect(),
        }
    }

    #[must_use]
    pub fn side(&self, of: Of) -> Option<&Side> {
        self.sides.get(&of)
    }

    /// Every file any column changed, by name.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        let all: BTreeSet<&str> = self
            .columns()
            .iter()
            .filter_map(|of| self.sides.get(of)?.files.as_ref())
            .flatten()
            .map(|f| f.path.as_str())
            .collect();
        all.into_iter().map(str::to_owned).collect()
    }

    /// The open file: the one chosen while a column still has it, else the first that every
    /// column changed (there is something to compare in it), else the first.
    #[must_use]
    pub fn path(&self) -> Option<String> {
        let all = self.paths();
        if let Some(p) = self.opened.as_ref().filter(|p| all.contains(p)) {
            return Some(p.clone());
        }
        let columns = self.columns();
        let everywhere = |p: &&String| {
            columns.iter().all(|of| {
                let files = self.sides.get(of).and_then(|s| s.files.as_ref());
                files.is_some_and(|l| l.iter().any(|f| f.path == **p))
            })
        };
        all.iter().find(everywhere).or(all.first()).cloned()
    }

    pub fn open(&mut self, path: &str) {
        self.opened = Some(path.to_owned());
    }

    /// What to read next, each thing once: the columns' file lists, then, once every list is in
    /// (the first file depends on all of them), the open file's patches.
    pub fn wants(&mut self) -> Vec<(Of, Option<String>)> {
        let columns = self.columns();
        let mut out = Vec::new();
        for of in &columns {
            if !self.sides.contains_key(of) {
                self.sides.insert(*of, Side::default());
                out.push((*of, None));
            }
        }
        let listed = |s: &Side| s.files.is_some() || s.error.is_some();
        if !columns
            .iter()
            .all(|of| self.sides.get(of).is_some_and(listed))
        {
            return out;
        }
        let Some(path) = self.path() else {
            return out;
        };
        for of in columns {
            let Some(side) = self.sides.get_mut(&of) else {
                continue;
            };
            let text = side
                .files
                .iter()
                .flatten()
                .any(|f| f.path == path && !f.binary);
            if text && !side.patches.contains_key(&path) {
                side.patches.insert(path.clone(), Patch::Asked);
                out.push((of, Some(path.clone())));
            }
        }
        out
    }

    /// The daemon's answer to one read.
    pub fn answered(&mut self, of: Of, path: Option<&str>, result: Result<&Value, String>) {
        let Some(side) = self.sides.get_mut(&of) else {
            return;
        };
        let answer = result.and_then(|v| Answer::deserialize(v).map_err(|e| e.to_string()));
        match (path, answer) {
            (None, Ok(a)) => {
                if let (Some(text), [only]) = (a.patch, a.files.as_slice()) {
                    let truncated = a.truncated;
                    side.patches
                        .insert(only.path.clone(), Patch::Read { text, truncated });
                }
                side.files = Some(a.files);
            }
            (None, Err(e)) => side.error = Some(e),
            (Some(p), Ok(a)) => {
                let text = a.patch.unwrap_or_default();
                let truncated = a.truncated;
                side.patches
                    .insert(p.to_owned(), Patch::Read { text, truncated });
            }
            (Some(p), Err(e)) => {
                side.patches.insert(p.to_owned(), Patch::Failed(e));
            }
        }
    }

    /// What `of`'s column shows for the open file.
    #[must_use]
    pub fn pane(&self, of: Of) -> Pane<'_> {
        let Some(side) = self.sides.get(&of) else {
            return Pane::Loading;
        };
        if let Some(e) = &side.error {
            return Pane::Failed(e);
        }
        let Some(files) = &side.files else {
            return Pane::Loading;
        };
        if files.is_empty() {
            return Pane::Empty;
        }
        let path = self.path().unwrap_or_default();
        let Some(file) = files.iter().find(|f| f.path == path) else {
            return Pane::Untouched;
        };
        if file.binary {
            return Pane::Binary;
        }
        match side.patches.get(&path) {
            None | Some(Patch::Asked) => Pane::Loading,
            Some(Patch::Failed(e)) => Pane::Failed(e),
            Some(Patch::Read { text, truncated }) => Pane::Patch {
                text,
                truncated: *truncated,
            },
        }
    }

    /// `+12 −3` of the open file in one column, for its heading.
    #[must_use]
    pub fn counts(&self, of: Of) -> Option<String> {
        let path = self.path()?;
        let files = self.sides.get(&of)?.files.as_ref()?;
        let f = files.iter().find(|f| f.path == path)?;
        Some(format!("+{} −{}", f.additions?, f.deletions?))
    }
}

/// A column's words when it has no patch to draw.
#[must_use]
pub fn pane_text(of: Of, pane: Pane<'_>) -> Option<String> {
    Some(match pane {
        Pane::Loading => t!("读取中…", "Loading…").into(),
        Pane::Failed(e) => tf!("读不了：{e}", "Cannot read: {e}"),
        Pane::Empty if matches!(of, Of::Between(..)) => {
            t!("这两份一模一样", "The two are the same").into()
        }
        Pane::Empty => t!("没有改动", "No changes").into(),
        Pane::Untouched => t!("没改这个文件", "Did not change this file").into(),
        Pane::Binary => t!("二进制文件，看不了内容", "Binary file, nothing to show").into(),
        // A rename or a mode change alone has no lines.
        Pane::Patch { text, .. } if text.trim().is_empty() => {
            t!("内容没变", "Its content did not change").into()
        }
        Pane::Patch { .. } => return None,
    })
}
