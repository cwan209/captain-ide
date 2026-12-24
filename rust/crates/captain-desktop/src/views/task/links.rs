//! The workspace tab's right column: what the task's tree produced, grouped by type (PRs, plans and
//! reports, wiki, evidence), from `artifact.list {rootId}` plus the wiki pages the task uses
//! (`wiki.list {taskId}`), as the web UI's `task-detail/Artifacts.tsx` groups them. PRs the
//! daemon recorded are shown by [`super::prs`] instead.
//!
//! Results are external data: parsed leniently with serde, unknown fields ignored.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::ui::paths::Made;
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
    File(Made),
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
                    } else {
                        Made::of(&a.kind, &a.target, &a.task_id).map_or(Open::None, Open::File)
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

/// A PR's last polled state, as `task.prs` gives it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct PrStatus {
    pub state: String,
    pub draft: bool,
    pub checks: Option<String>,
    pub review: Option<String>,
    pub mergeable: String,
    pub head_sha: Option<String>,
}

#[cfg(test)]
mod tests;
