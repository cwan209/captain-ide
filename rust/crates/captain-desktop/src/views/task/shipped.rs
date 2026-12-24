//! What shipping a finished tree did, read back from the root's history (`task.history`): the
//! daemon records it only as a system note (`git/ship.rs`, `git/land.rs`). A repo with no PR host
//! gets its tree fast-forwarded onto the default branch instead of a PR (#347), and before this
//! the page showed nothing at all for it; PRs opened before the daemon recorded them as artifacts
//! are found here too.
//!
//! Results are external data: parsed leniently with serde, unknown fields ignored.

use captain_protocol::renamed;
use serde::Deserialize;
use serde_json::{Value, json};

use super::links::{Artifact, Group, Link, Open};
use super::menu::calls::Call;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// History pages are oldest first; a busy root may need a few.
const PAGE: u32 = 500;
/// More pages than any real root has: a broken cursor must not loop forever.
pub const MAX_PAGES: usize = 20;

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Item {
    #[serde(rename = "type")]
    pub kind: String,
    pub actor: String,
    pub text: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Page {
    items: Vec<Item>,
    next_cursor: Option<String>,
}

/// `task.history` for `root`, from `cursor`.
#[must_use]
pub fn history_call(root: &str, cursor: Option<&str>) -> Call {
    let mut params = json!({"id": root, "limit": PAGE});
    if let Some(c) = cursor {
        params["cursor"] = json!(c);
    }
    Call::new("task.history", params, "")
}

/// One page's items and the cursor of the next; an unreadable page is the end.
#[must_use]
pub fn read_page(result: &Value) -> (Vec<Item>, Option<String>) {
    serde_json::from_value::<Page>(result.clone())
        .map(|p| (p.items, p.next_cursor))
        .unwrap_or_default()
}

/// A PR named by a ship or attach note, and whether Captain opened it as a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotedPr {
    pub url: String,
    pub draft: bool,
}

/// What the history says about shipping.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shipped {
    /// The last outcome that was not a PR (a PR has its own row): what it says, its tone and
    /// the branch it was about.
    pub outcome: Option<(String, Tone, Option<String>)>,
    /// The task was reopened after that outcome (Y25): it says what an earlier round did.
    pub outcome_old: bool,
    pub prs: Vec<NotedPr>,
}

/// A reopening: the task left done or cancelled (`task.history` writes `intent: done → todo`).
#[must_use]
pub fn reopened(i: &Item) -> bool {
    i.kind == "task.updated"
        && i.text.split("; ").any(|f| {
            f.strip_prefix("intent: done → ")
                .or_else(|| f.strip_prefix("intent: cancelled → "))
                .is_some_and(|to| !matches!(to, "done" | "cancelled"))
        })
}

/// Whether the task was reopened after its newest verdict (Y25): the verdict is then an earlier
/// round's, not this one's.
#[must_use]
pub fn verdict_is_old(items: &[Item]) -> bool {
    let last = |f: &dyn Fn(&Item) -> bool| items.iter().rposition(f);
    match (
        last(&|i| i.kind == "task.verdict_recorded"),
        last(&reopened),
    ) {
        (Some(v), Some(r)) => r > v,
        _ => false,
    }
}

/// The text after `note: `, as history shows a log entry.
fn note_text(i: &Item) -> Option<&str> {
    (i.kind == "task.logged" && i.actor == "system")
        .then(|| i.text.strip_prefix("note: "))
        .flatten()
}

fn first_url(s: &str) -> Option<String> {
    let at = s.find("https://").or_else(|| s.find("http://"))?;
    let url: String = s[at..].chars().take_while(|c| !c.is_whitespace()).collect();
    let url = url.trim_end_matches(['.', ',', ')']);
    url.contains("/pull/").then(|| url.to_owned())
}

/// The outcome of one ship note that is not a PR, in the person's words. `None` for any other
/// note. The texts are the daemon's (`git/ship.rs`, `git/land.rs`).
fn outcome(note: &str) -> Option<(String, Tone, Option<String>)> {
    if let Some(rest) = note.strip_prefix("No PR host: merged ") {
        // `{branch} into {base} by fast-forward, {old} → {new}. Previous …`
        let (branch, rest) = rest.split_once(" into ")?;
        let (base, rest) = rest.split_once(" by fast-forward, ")?;
        let (old, rest) = rest.split_once(" → ")?;
        let new = rest.split(['.', ' ']).next().unwrap_or(rest);
        return Some((
            tf!(
                "没有 PR：仓库没有 PR 托管，已直接合入 {base}（{old} → {new}）",
                "No PR: the repo has no PR host, so it landed on {base} ({old} → {new})"
            ),
            Tone::Success,
            Some(branch.to_owned()),
        ));
    }
    if let Some(rest) = note.strip_prefix("Merged by hand: ") {
        let (branch, rest) = rest.split_once(" is on ")?;
        let base = rest.strip_suffix(" now.")?;
        return Some((
            tf!("你已手动合入 {base}", "You merged it into {base} by hand"),
            Tone::Success,
            Some(branch.to_owned()),
        ));
    }
    if renamed(note).starts_with("There is no PR host, so Quoll") {
        return Some((
            t!(
                "没有 PR 托管，Quoll 没能自己合入（详情见「等你处理」）",
                "No PR host, and Quoll could not land it itself (see Needs you)"
            )
            .to_owned(),
            Tone::NeedsYou,
            None,
        ));
    }
    if let Some(rest) = note.strip_prefix("Pushed ") {
        if let Some(branch) = rest.strip_suffix(" to origin, a local repository: no PR to open.") {
            return Some((
                t!(
                    "已推送到 origin（本地仓库，不开 PR）",
                    "Pushed to origin (a local repository: no PR)"
                )
                .to_owned(),
                Tone::Muted,
                Some(branch.to_owned()),
            ));
        }
        if let Some((branch, _)) = rest.split_once(", but gh could not open a PR:") {
            return Some((
                t!(
                    "已推送，但开 PR 失败（详情见「等你处理」）",
                    "Pushed, but opening the PR failed (see Needs you)"
                )
                .to_owned(),
                Tone::NeedsYou,
                Some(branch.to_owned()),
            ));
        }
    }
    if let Some(rest) = note.strip_prefix("Could not push ") {
        let branch = rest.split(' ').next().unwrap_or(rest);
        return Some((
            t!(
                "推送失败（详情见「等你处理」）",
                "Push failed (see Needs you)"
            )
            .to_owned(),
            Tone::NeedsYou,
            Some(branch.to_owned()),
        ));
    }
    if let Some(rest) = note.strip_prefix("Not delivered, git.pullRequest is off: ") {
        let branch = rest.split(' ').next().unwrap_or(rest);
        return Some((
            t!(
                "设置里关了自动 PR：成果只在任务的分支上",
                "PRs are off in the settings: the work is only on the task's branch"
            )
            .to_owned(),
            Tone::Muted,
            Some(branch.to_owned()),
        ));
    }
    if let Some(rest) = note.strip_prefix("Nothing to open a PR for: ") {
        let branch = rest.split(' ').next().unwrap_or(rest);
        return Some((
            t!(
                "没开 PR：分支没有新提交",
                "No PR: the branch has no new commits"
            )
            .to_owned(),
            Tone::Muted,
            Some(branch.to_owned()),
        ));
    }
    None
}

/// Reads a root's whole history, oldest first.
#[must_use]
pub fn read(items: &[Item]) -> Shipped {
    let mut out = Shipped::default();
    for i in items {
        // Compared with the newest outcome: a tree that lands again gets a second note.
        if reopened(i) {
            out.outcome_old = out.outcome.is_some();
        }
        let Some(note) = note_text(i) else {
            continue;
        };
        if let Some(o) = outcome(note) {
            out.outcome = Some(o);
            out.outcome_old = false;
            continue;
        }
        let named = note.starts_with("PR attached (") || note.contains("it already has a PR:");
        if let Some(url) = first_url(note).filter(|_| named)
            && !out.prs.iter().any(|p| p.url == url)
        {
            out.prs.push(NotedPr {
                url,
                draft: renamed(note).starts_with("PR attached (opened by Quoll, draft)")
                    || note.starts_with("PR attached (opened by its worker, draft)"),
            });
        }
    }
    out
}

/// `groups` with the history's PRs added (those the artifacts don't have yet) and, first, a
/// 交付 group saying what shipping did when it made no PR.
#[must_use]
pub fn merge(mut groups: Vec<Group>, shipped: &Shipped) -> Vec<Group> {
    let known: Vec<String> = groups
        .iter()
        .flat_map(|g| g.links.iter().filter_map(|l| l.pr.clone()))
        .collect();
    let extra: Vec<Link> = shipped
        .prs
        .iter()
        .filter(|p| !known.contains(&p.url))
        .enumerate()
        .map(|(n, p)| Link {
            id: format!("noted-pr-{n}"),
            label: p.url.clone(),
            open: Open::Url(p.url.clone()),
            note: p.draft.then(|| t!("草稿", "draft").to_owned()),
            pr: Some(p.url.clone()),
            tone: None,
        })
        .collect();
    if !extra.is_empty() {
        if let Some(g) = groups.iter_mut().find(|g| g.title == "PR") {
            g.links.extend(extra);
        } else {
            groups.insert(
                0,
                Group {
                    title: "PR",
                    links: extra,
                },
            );
        }
    }
    let has_pr = groups.iter().any(|g| g.title == "PR");
    if let Some((text, tone, branch)) = shipped.outcome.clone().filter(|_| !has_pr) {
        let (text, tone) = if shipped.outcome_old {
            (
                tf!(
                    "上一轮：{text}（之后重新打开了）",
                    "Last round: {text} (reopened since)"
                ),
                Tone::Muted,
            )
        } else {
            (text, tone)
        };
        groups.insert(
            0,
            Group {
                title: t!("交付", "Shipped"),
                links: vec![Link {
                    id: "shipped".into(),
                    label: text,
                    open: Open::None,
                    note: branch.map(|b| tf!("分支 {b}", "branch {b}")),
                    pr: None,
                    tone: Some(tone),
                }],
            },
        );
    }
    groups
}

/// `groups` without the PRs the task's artifacts name: the PR strip shows those, with their state.
/// What stays are PRs of before the daemon recorded them, which only the history knows.
#[must_use]
pub fn without_known_prs(mut groups: Vec<Group>, made: &[Artifact]) -> Vec<Group> {
    for g in &mut groups {
        g.links
            .retain(|l| !made.iter().any(|a| Some(&a.target) == l.pr.as_ref()));
    }
    groups.retain(|g| !g.links.is_empty());
    groups
}

#[cfg(test)]
mod tests;
