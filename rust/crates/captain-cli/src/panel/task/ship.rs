//! What shipping a finished tree did (#266): the daemon pushes the root's branch and opens a PR,
//! and records the outcome only as a note in the task's history. The tree detail reads that
//! note back and says it in Chinese, so a person can tell from the TUI whether a PR was opened,
//! skipped, or failed.

use std::collections::HashMap;

use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Effect;

/// History pages are oldest first; a busy root may need a few.
const PAGE: u32 = 500;

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Page {
    items: Vec<Item>,
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct Item {
    #[serde(rename = "type")]
    kind: String,
    actor: String,
    text: Option<String>,
}

/// The outcome of a ship note in the person's words, with whether it went wrong. `None` for any
/// other note. The texts are `git/ship.rs`'s.
#[must_use]
pub fn describe(note: &str) -> Option<(String, bool)> {
    // History shows a log entry as `<kind>: <text>`.
    let note = note.strip_prefix("note: ").unwrap_or(note);
    let after = |p: &str| note.strip_prefix(p).map(str::trim);
    if let Some(rest) = after("PR attached (opened by Captain, draft):") {
        return Some((format!("已开草稿 PR：{rest}"), false));
    }
    if let Some(rest) = after("PR attached (opened by Captain):") {
        return Some((format!("已开 PR：{rest}"), false));
    }
    if let Some(rest) = after("Pushed ") {
        if let Some((branch, url)) = rest.split_once("; it already has a PR:") {
            return Some((
                format!("已推送 {branch}，PR 早就有了：{}", url.trim()),
                false,
            ));
        }
        if let Some(branch) = rest.strip_suffix(" to origin, a local repository: no PR to open.") {
            return Some((
                format!("已推送 {branch} 到 origin（本地仓库，不开 PR）"),
                false,
            ));
        }
        if let Some((branch, _)) = rest.split_once(", but gh could not open a PR:") {
            return Some((
                format!("已推送 {branch}，但开 PR 失败（详情见「等你」）"),
                true,
            ));
        }
    }
    if let Some(rest) = after("Could not push ") {
        let branch = rest.split(' ').next().unwrap_or(rest);
        return Some((format!("推送 {branch} 失败（详情见「等你」）"), true));
    }
    if let Some(rest) = after("Nothing to open a PR for:") {
        let branch = rest.split(' ').next().unwrap_or(rest);
        return Some((format!("没开 PR：{branch} 没有新提交"), false));
    }
    None
}

/// Per root: the last ship outcome, and the task event count it was read at.
/// A link the history names: a PR (its URL, shown whole so the terminal can open it) or an
/// evidence entry a worker logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Pr(String),
    Evidence(String),
}

/// PR URLs in a history text, and the text itself when it is an evidence entry.
#[must_use]
pub fn links_in(kind: &str, text: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("https://github.com/") {
        let url: String = rest[at..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "/._-:#".contains(*c))
            .collect();
        let pr = url.split_once("/pull/").is_some_and(|(_, n)| {
            !n.is_empty() && n.chars().take_while(char::is_ascii_digit).count() > 0
        });
        if pr {
            let end = url.find("/pull/").map_or(url.len(), |i| {
                i + 6
                    + url[i + 6..]
                        .chars()
                        .take_while(char::is_ascii_digit)
                        .count()
            });
            out.push(Link::Pr(url[..end].to_owned()));
        }
        rest = &rest[at + url.len().max(1)..];
    }
    if kind == "task.logged"
        && let Some(e) = text
            .strip_prefix("evidence:")
            .or_else(|| text.strip_prefix("evidence "))
    {
        out.push(Link::Evidence(e.trim().to_owned()));
    }
    out
}

#[derive(Debug, Default)]
struct Reading {
    outcome: Option<(String, bool)>,
    links: Vec<Link>,
}

#[derive(Debug, Default)]
pub struct Shipped {
    outcome: HashMap<String, (String, bool)>,
    links: HashMap<String, Vec<Link>>,
    asked: HashMap<String, u64>,
    reading: HashMap<String, Reading>,
}

impl Shipped {
    #[must_use]
    pub fn of(&self, root: &str) -> Option<&(String, bool)> {
        self.outcome.get(root)
    }

    /// The PRs and evidence a task's history names, oldest first.
    #[must_use]
    pub fn links(&self, id: &str) -> &[Link] {
        self.links.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn changed(&mut self, id: &str, task_events: u64) -> Effect {
        if self.asked.get(id) == Some(&task_events) || self.reading.contains_key(id) {
            return Effect::None;
        }
        self.asked.insert(id.to_owned(), task_events);
        self.reading.insert(id.to_owned(), Reading::default());
        fetch(id, None)
    }

    pub fn reply(&mut self, tag: &str, r: Result<Value, CaptainError>) -> Option<Effect> {
        let id = tag.strip_prefix("ship:")?;
        let Ok(page) = r.and_then(|v| {
            serde_json::from_value::<Page>(v).map_err(|e| {
                CaptainError::new(captain_protocol::ErrorCode::Internal, e.to_string())
            })
        }) else {
            self.reading.remove(id);
            return Some(Effect::None);
        };
        let found = page
            .items
            .iter()
            .rev()
            .filter(|i| i.kind == "task.logged" && i.actor == "system")
            .find_map(|i| i.text.as_deref().and_then(describe));
        let seen = self.reading.entry(id.to_owned()).or_default();
        if found.is_some() {
            seen.outcome = found;
        }
        for i in &page.items {
            let text = i.text.as_deref().unwrap_or("");
            let text = text.strip_prefix("note: ").unwrap_or(text);
            for l in links_in(&i.kind, text) {
                if !seen.links.contains(&l) {
                    seen.links.push(l);
                }
            }
        }
        if let Some(c) = page.next_cursor {
            return Some(fetch(id, Some(&c)));
        }
        if let Some(done) = self.reading.remove(id) {
            if let Some(o) = done.outcome {
                self.outcome.insert(id.to_owned(), o);
            }
            self.links.insert(id.to_owned(), done.links);
        }
        Some(Effect::None)
    }
}

fn fetch(root: &str, cursor: Option<&str>) -> Effect {
    let mut params = json!({"id": root, "limit": PAGE});
    if let Some(c) = cursor {
        params["cursor"] = json!(c);
    }
    Effect::Fetch {
        tag: format!("ship:{root}"),
        method: "task.history",
        params,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_urls_and_evidence_entries_become_links() {
        assert_eq!(
            links_in(
                "task.logged",
                "PR attached (opened by Captain): https://github.com/a/b/pull/12."
            ),
            [Link::Pr("https://github.com/a/b/pull/12".into())]
        );
        assert_eq!(
            links_in("task.logged", "evidence: cargo test 42 passed"),
            [Link::Evidence("cargo test 42 passed".into())]
        );
        assert!(links_in("task.logged", "see https://github.com/a/b/issues/3").is_empty());
        assert!(links_in("run.ended", "evidence: x").is_empty());
    }

    #[test]
    fn every_ship_note_reads_in_chinese() {
        let b = "captain/t_01a2";
        for (note, want, bad) in [
            (
                format!("Pushed {b} to origin, a local repository: no PR to open."),
                format!("已推送 {b} 到 origin（本地仓库，不开 PR）"),
                false,
            ),
            (
                "PR attached (opened by Captain, draft): https://x/pull/3".to_owned(),
                "已开草稿 PR：https://x/pull/3".to_owned(),
                false,
            ),
            (
                "PR attached (opened by Captain): https://x/pull/4".to_owned(),
                "已开 PR：https://x/pull/4".to_owned(),
                false,
            ),
            (
                format!("Pushed {b}; it already has a PR: https://x/pull/5"),
                format!("已推送 {b}，PR 早就有了：https://x/pull/5"),
                false,
            ),
            (
                format!("Pushed {b}, but gh could not open a PR: auth"),
                format!("已推送 {b}，但开 PR 失败（详情见「等你」）"),
                true,
            ),
            (
                format!("Could not push {b} to origin: denied"),
                format!("推送 {b} 失败（详情见「等你」）"),
                true,
            ),
            (
                format!("Nothing to open a PR for: {b} has no commits beyond main."),
                format!("没开 PR：{b} 没有新提交"),
                false,
            ),
        ] {
            assert_eq!(describe(&note), Some((want, bad)), "{note}");
        }
        assert_eq!(describe("PR attached (its branch captain/x): u"), None);
        assert_eq!(
            describe("note: PR attached (opened by Captain): u").map(|d| d.0),
            Some("已开 PR：u".to_owned())
        );
    }

    #[test]
    fn reads_every_page_and_keeps_the_newest_outcome() {
        let mut s = Shipped::default();
        let Effect::Fetch { tag, .. } = s.changed("t_1", 3) else {
            panic!("fetch")
        };
        assert!(matches!(s.changed("t_1", 3), Effect::None));
        let note = |t: &str| json!({"type": "task.logged", "actor": "system", "text": t, "seq": 1, "ts": "x"});
        let first = json!({"items": [note("Nothing to open a PR for: captain/t_1 has no commits beyond main.")], "nextCursor": "1"});
        let Some(Effect::Fetch { params, .. }) = s.reply(&tag, Ok(first)) else {
            panic!("next page")
        };
        assert_eq!(params["cursor"], "1");
        let last = json!({"items": [note("PR attached (opened by Captain): https://x/pull/9")], "nextCursor": null});
        s.reply(&tag, Ok(last));
        assert_eq!(
            s.of("t_1").map(|o| o.0.as_str()),
            Some("已开 PR：https://x/pull/9")
        );
        // Nothing changed: no new read.
        assert!(matches!(s.changed("t_1", 3), Effect::None));
        assert!(matches!(s.changed("t_1", 4), Effect::Fetch { .. }));
    }
}
