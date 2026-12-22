//! Comments on the diff (`comment.review`, protocol 1.42): the threads on a task, the comments the
//! person wrote and did not send yet, and where each sits in the diff as it is now. No GPUI here.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

/// One side's lines in a patch: (line number, text).
fn lines(patch: &str, side: Side) -> Vec<(u32, &str)> {
    let mut at: Option<(u32, u32)> = None;
    let mut out = Vec::new();
    for l in patch.lines() {
        if let Some(header) = l.strip_prefix("@@ ") {
            at = super::editor_line::hunk_starts(header);
            continue;
        }
        let Some((old, new)) = at.as_mut() else {
            continue;
        };
        let (in_old, in_new) = match l.chars().next() {
            Some(' ') => (true, true),
            Some('-') => (true, false),
            Some('+') => (false, true),
            _ => continue,
        };
        match side {
            Side::Old if in_old => out.push((*old, &l[1..])),
            Side::New if in_new => out.push((*new, &l[1..])),
            _ => {}
        }
        *old += u32::from(in_old);
        *new += u32::from(in_new);
    }
    out
}

/// The text of the lines a comment is on, to find them again.
#[must_use]
pub fn quote(patch: &str, at: &Spot) -> String {
    lines(patch, at.side)
        .into_iter()
        .filter(|(n, _)| (at.line..=at.end_line).contains(n))
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The last of the commented lines as the diff numbers them now: the same text on the same side,
/// nearest to where it was. `None` when the agent changed those lines or the diff no longer
/// shows them.
#[must_use]
pub fn place(patch: &str, at: &Spot, quote: &str) -> Option<u32> {
    let all = lines(patch, at.side);
    // Not `lines()`: a commented empty line is one line of text, not none.
    let want: Vec<&str> = quote.split('\n').map(str::trim_end).collect();
    all.windows(want.len())
        .filter(|w| w.windows(2).all(|p| p[0].0 + 1 == p[1].0))
        .filter(|w| w.iter().zip(&want).all(|((_, t), q)| t.trim_end() == *q))
        .map(|w| w[0].0)
        .min_by_key(|n| n.abs_diff(at.line))
        .map(|first| first + u32::try_from(want.len() - 1).unwrap_or(0))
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
                "endLine": d.at.end_line, "quote": clip(&d.quote), "body": d.body.trim()})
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
    #[must_use]
    pub fn load(file: PathBuf) -> Self {
        let by_task = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            by_task,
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
        self.save();
    }

    pub fn remove(&mut self, task: &str, ids: &[u64]) {
        if let Some(all) = self.by_task.get_mut(task) {
            all.retain(|d| !ids.contains(&d.id));
            if all.is_empty() {
                self.by_task.remove(task);
            }
            self.save();
        }
    }

    /// Best effort: a read-only home only costs the next start the drafts.
    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Ok(text) = serde_json::to_string(&self.by_task) {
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
