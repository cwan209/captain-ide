//! Comments on the diff (`comment.review`, protocol 1.42): the threads on a task, the comments the
//! person wrote and did not send yet, and where each sits in the diff as it is now. No GPUI here.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::place::Near;
use crate::views::Call;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Old,
    #[default]
    New,
}

/// Lines of one side of a file's diff; `end_line` is inclusive.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct Spot {
    pub path: String,
    pub side: Side,
    pub line: u32,
    pub end_line: u32,
}

/// A comment not sent yet.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Draft {
    pub id: u64,
    #[serde(flatten)]
    pub at: Spot,
    pub quote: String,
    #[serde(flatten)]
    pub near: Near,
    pub body: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Comment {
    pub author: String,
    pub body: String,
}

/// A sent comment with its answers.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Thread {
    pub id: String,
    pub state: String,
    pub quote: String,
    #[serde(flatten)]
    pub near: Near,
    pub code: Option<Spot>,
    pub comments: Vec<Comment>,
}

impl Thread {
    #[must_use]
    pub fn resolved(&self) -> bool {
        self.state == "resolved"
    }
}

/// The threads on the diff in a `comment.list` reply; the plan's are the plan tab's.
#[must_use]
pub fn threads(reply: &Value) -> Vec<Thread> {
    reply["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Thread::deserialize(t).ok())
        .filter(|t| t.code.is_some())
        .collect()
}

/// How many comments a file has, sent or not; resolved ones are done with.
#[must_use]
pub fn counts(threads: &[Thread], drafts: &[Draft]) -> HashMap<String, usize> {
    let open = threads
        .iter()
        .filter(|t| !t.resolved())
        .filter_map(|t| t.code.as_ref());
    let mut out = HashMap::new();
    for at in open.chain(drafts.iter().map(|d| &d.at)) {
        *out.entry(at.path.clone()).or_default() += 1;
    }
    out
}

/// Files with comments that the diff no longer lists, in name order.
#[must_use]
pub fn gone(threads: &[Thread], drafts: &[Draft], listed: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = counts(threads, drafts)
        .into_keys()
        .filter(|p| !listed.contains(&p.as_str()))
        .collect();
    out.sort();
    out
}

#[must_use]
pub fn send_call(task: &str, drafts: &[Draft]) -> Call {
    let comments: Vec<Value> = drafts
        .iter()
        .map(|d| {
            json!({"path": d.at.path, "side": d.at.side, "line": d.at.line,
                "endLine": d.at.end_line, "quote": clip(&d.quote),
                "prefix": d.near.prefix, "suffix": d.near.suffix, "body": d.body.trim()})
        })
        .collect();
    Call::new(
        "comment.review",
        json!({"taskId": task, "comments": comments}),
    )
}

/// The daemon takes 4000 UTF-16 units of quoted code; whole lines, so the start is still found.
fn clip(quote: &str) -> String {
    let mut out = String::new();
    for l in quote.lines() {
        if out.encode_utf16().count() + l.encode_utf16().count() >= 4000 {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(l);
    }
    out
}

/// What the person wrote and did not send, per task, kept on disk: a restart must not lose it.
#[derive(Debug, Default)]
pub struct Drafts {
    by_task: BTreeMap<String, Vec<Draft>>,
    file: Option<PathBuf>,
}

impl Drafts {
    #[must_use]
    pub fn path(captain_home: &Path) -> PathBuf {
        captain_home.join("desktop-code-comments.json")
    }

    /// A missing or unreadable file means none.
    fn read(file: &Path) -> BTreeMap<String, Vec<Draft>> {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn load(file: PathBuf) -> Self {
        Self {
            by_task: Self::read(&file),
            file: Some(file),
        }
    }

    #[must_use]
    pub fn of(&self, task: &str) -> &[Draft] {
        self.by_task.get(task).map_or(&[], Vec::as_slice)
    }

    /// Adds a comment, or puts new words in the one with its id.
    pub fn put(&mut self, task: &str, mut d: Draft) {
        let all = self.by_task.entry(task.to_owned()).or_default();
        if let Some(old) = all.iter_mut().find(|x| x.id == d.id && d.id != 0) {
            *old = d;
        } else {
            d.id = all.iter().map(|x| x.id).max().unwrap_or(0) + 1;
            all.push(d);
        }
        self.save(task);
    }

    pub fn remove(&mut self, task: &str, ids: &[u64]) {
        if let Some(all) = self.by_task.get_mut(task) {
            all.retain(|d| !ids.contains(&d.id));
            if all.is_empty() {
                self.by_task.remove(task);
            }
            self.save(task);
        }
    }

    /// Best effort: a read-only home only costs the next start the drafts. Only `task`'s are
    /// written: a second app open on this home may have saved others since.
    fn save(&self, task: &str) {
        let Some(file) = &self.file else { return };
        let mut all = Self::read(file);
        match self.by_task.get(task) {
            Some(mine) => all.insert(task.to_owned(), mine.clone()),
            None => all.remove(task),
        };
        if let Ok(text) = serde_json::to_string(&all) {
            let tmp = file.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, file);
            }
        }
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl gpui_kit::Global for Drafts {}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
