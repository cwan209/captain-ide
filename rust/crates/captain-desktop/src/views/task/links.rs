//! The workspace tab's right column: what the task's tree produced, grouped by type (PRs, plans and
//! reports, wiki, evidence), from `artifact.list {rootId}` plus the wiki pages the task uses
//! (`wiki.list {taskId}`), as the web UI's `task-detail/Artifacts.tsx` groups them. A PR row also
//! shows its last polled status (`source.pr`) and what the person can do with it.
//!
//! Results are external data: parsed leniently with serde, unknown fields ignored.

use serde::Deserialize;
use serde_json::{Value, json};

use super::menu::calls::Call;
use crate::ui::tone::Tone;

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Artifact {
    pub id: String,
    pub task_id: String,
    pub kind: String,
    #[serde(rename = "ref")]
    pub target: String,
    pub title: Option<String>,
    pub state: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct WikiPage {
    pub id: String,
    pub title: String,
    pub state: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Items<T> {
    items: Vec<T>,
}

/// `artifact.list`'s or `wiki.list`'s items; an unreadable result is no items.
#[must_use]
pub fn parse<T: for<'de> Deserialize<'de> + Default>(result: &Value) -> Vec<T> {
    serde_json::from_value::<Items<T>>(result.clone())
        .map(|x| x.items)
        .unwrap_or_default()
}

/// What clicking a link does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    /// In the person's browser.
    Url(String),
    /// The desktop's wiki page (C's view).
    Wiki(String),
    /// Another task's page in this app.
    Task(String),
    /// Nothing to open: shown as text.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The artifact id or wiki page id: `.id()` for the driver.
    pub id: String,
    pub label: String,
    pub open: Open,
    /// `草稿`, `用到`, or the subtask it came from.
    pub note: Option<String>,
    /// A PR: its URL, for `source.pr`.
    pub pr: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub title: &'static str,
    pub links: Vec<Link>,
}

const GROUPS: [(&str, &[&str]); 4] = [
    ("PR", &["pr"]),
    ("计划和报告", &["plan", "report"]),
    ("Wiki", &["wiki"]),
    ("证据", &["evidence"]),
];

fn is_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

/// The groups for `task`, in order, leaving out empty ones. `title_of` names the subtask an
/// artifact came from (a short name, never its id).
#[must_use]
pub fn groups(
    task: &str,
    made: &[Artifact],
    used: &[WikiPage],
    title_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<Group> {
    GROUPS
        .iter()
        .filter_map(|(title, kinds)| {
            let mut links: Vec<Link> = made
                .iter()
                .filter(|a| kinds.contains(&a.kind.as_str()))
                .map(|a| {
                    let open = if a.kind == "wiki" {
                        Open::Wiki(a.target.clone())
                    } else if is_url(&a.target) {
                        Open::Url(a.target.clone())
                    } else {
                        Open::None
                    };
                    let from = (a.task_id != task)
                        .then(|| title_of(&a.task_id).map(|t| format!("来自「{t}」")))
                        .flatten();
                    let draft = (a.state == "draft").then(|| "草稿".to_owned());
                    Link {
                        id: a.id.clone(),
                        label: a.title.clone().unwrap_or_else(|| a.target.clone()),
                        open,
                        note: match (draft, from) {
                            (Some(d), Some(f)) => Some(format!("{d} · {f}")),
                            (d, f) => d.or(f),
                        },
                        pr: (a.kind == "pr" && is_url(&a.target)).then(|| a.target.clone()),
                    }
                })
                .collect();
            if kinds.contains(&"wiki") {
                links.extend(
                    used.iter()
                        .filter(|p| !made.iter().any(|a| a.kind == "wiki" && a.target == p.id))
                        .map(|p| Link {
                            id: p.id.clone(),
                            label: p.title.clone(),
                            open: Open::Wiki(p.id.clone()),
                            note: Some(if p.state == "superseded" {
                                "用到 · 已被取代".to_owned()
                            } else {
                                "用到".to_owned()
                            }),
                            pr: None,
                        }),
                );
            }
            (!links.is_empty()).then_some(Group { title, links })
        })
        .collect()
}

/// The calls the column makes for `task`: what it produced in its tree, and the pages it uses.
#[must_use]
pub fn fetches(task: &str) -> [(&'static str, Value); 2] {
    [
        ("artifact.list", json!({"rootId": task})),
        ("wiki.list", json!({"taskId": task})),
    ]
}

/// A PR's last polled state, as `source.pr` gives it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct PrStatus {
    pub state: String,
    pub draft: bool,
    pub checks: Option<String>,
    pub review: Option<String>,
    pub mergeable: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PrLook {
    found: bool,
    status: Option<PrStatus>,
}

/// `source.pr {pr}` for a PR link: refreshes its status line.
#[must_use]
pub fn pr_fetch(url: &str) -> Call {
    Call::new("source.pr", json!({"pr": url}), "")
}

/// The status line under a PR and its tone: merged is green; failing CI, requested changes or a
/// merge conflict wait on someone, so red; everything else grey. None when no source watches it.
#[must_use]
pub fn pr_line(result: &Value) -> Option<(String, Tone)> {
    let look: PrLook = serde_json::from_value(result.clone()).ok()?;
    let s = look.status.filter(|_| look.found)?;
    match s.state.as_str() {
        "MERGED" => return Some(("已合并".into(), Tone::Success)),
        "CLOSED" => return Some(("已关闭，没合并".into(), Tone::Muted)),
        _ => {}
    }
    let mut parts = vec![if s.draft { "草稿" } else { "等 review" }.to_owned()];
    let mut stuck = false;
    match s.checks.as_deref() {
        Some("SUCCESS") => parts.push("CI 过了".into()),
        Some("FAILURE" | "ERROR") => {
            parts.push("CI 没过".into());
            stuck = true;
        }
        Some("PENDING" | "EXPECTED") => parts.push("CI 在跑".into()),
        Some(other) => parts.push(format!("CI {other}")),
        None => {}
    }
    match s.review.as_deref() {
        Some("APPROVED") => parts.push("已批准".into()),
        Some("CHANGES_REQUESTED") => {
            parts.push("要求修改".into());
            stuck = true;
        }
        _ => {}
    }
    if s.mergeable == "CONFLICTING" {
        parts.push("有合并冲突".into());
        stuck = true;
    }
    Some((
        parts.join(" · "),
        if stuck { Tone::NeedsYou } else { Tone::Muted },
    ))
}

#[cfg(test)]
mod tests;
