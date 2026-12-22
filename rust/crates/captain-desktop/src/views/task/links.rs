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
use crate::{t, tf};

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
    /// A file on this machine, in the person's editor.
    File(String),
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
    /// A row that is a statement rather than a link (what shipping did) says it in this tone.
    pub tone: Option<Tone>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub title: &'static str,
    pub links: Vec<Link>,
}

/// A function, not a const: the names follow the app's language.
fn group_names() -> [(&'static str, &'static [&'static str]); 4] {
    [
        ("PR", &["pr"]),
        (
            t!("计划、报告和文件", "Plans, reports and files"),
            &["plan", "report"],
        ),
        ("Wiki", &["wiki"]),
        (t!("证据", "Evidence"), &["evidence"]),
    ]
}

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
    group_names()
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
                    } else if a.target.starts_with('/') {
                        Open::File(a.target.clone())
                    } else {
                        Open::None
                    };
                    let from = (a.task_id != task)
                        .then(|| title_of(&a.task_id).map(|t| tf!("来自「{t}」", "from “{t}”")))
                        .flatten();
                    let draft = (a.state == "draft").then(|| t!("草稿", "draft").to_owned());
                    Link {
                        id: a.id.clone(),
                        label: a.title.clone().unwrap_or_else(|| a.target.clone()),
                        open,
                        note: match (draft, from) {
                            (Some(d), Some(f)) => Some(format!("{d} · {f}")),
                            (d, f) => d.or(f),
                        },
                        pr: (a.kind == "pr" && is_url(&a.target)).then(|| a.target.clone()),
                        tone: None,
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
                                t!("用到 · 已被取代", "uses · superseded").to_owned()
                            } else {
                                t!("用到", "uses").to_owned()
                            }),
                            pr: None,
                            tone: None,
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
/// merge conflict wait on someone, so red; everything else grey. A PR no source watches says how
/// to get its status: silence there read as broken (Mac mini 12/21).
#[must_use]
pub fn pr_line(result: &Value) -> Option<(String, Tone)> {
    let look: PrLook = serde_json::from_value(result.clone()).ok()?;
    if !look.found {
        return Some((
            t!(
                "还没读到这个 PR 的状态：点「刷新状态」去 GitHub 读",
                "No status for this PR yet: Refresh status reads it from GitHub"
            )
            .into(),
            Tone::Muted,
        ));
    }
    let s = look.status?;
    match s.state.as_str() {
        "MERGED" => return Some((t!("已合并", "merged").into(), Tone::Success)),
        "CLOSED" => {
            return Some((
                t!("已关闭，没合并", "closed, not merged").into(),
                Tone::Muted,
            ));
        }
        _ => {}
    }
    let mut parts = vec![
        if s.draft {
            t!("草稿", "draft")
        } else {
            t!("等 review", "awaiting review")
        }
        .to_owned(),
    ];
    let mut stuck = false;
    match s.checks.as_deref() {
        Some("SUCCESS") => parts.push(t!("CI 过了", "CI passed").into()),
        Some("FAILURE" | "ERROR") => {
            parts.push(t!("CI 没过", "CI failed").into());
            stuck = true;
        }
        Some("PENDING" | "EXPECTED") => parts.push(t!("CI 在跑", "CI running").into()),
        Some(other) => parts.push(format!("CI {other}")),
        None => {}
    }
    match s.review.as_deref() {
        Some("APPROVED") => parts.push(t!("已批准", "approved").into()),
        Some("CHANGES_REQUESTED") => {
            parts.push(t!("要求修改", "changes requested").into());
            stuck = true;
        }
        _ => {}
    }
    if s.mergeable == "CONFLICTING" {
        parts.push(t!("有合并冲突", "merge conflicts").into());
        stuck = true;
    }
    Some((
        parts.join(" · "),
        if stuck { Tone::NeedsYou } else { Tone::Muted },
    ))
}

#[cfg(test)]
mod tests;
