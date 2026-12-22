//! `artifact.list` (+ the wiki pages a task uses) turned into grouped rows with an open target.

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ui::paths::Made;
use crate::views::Call;
use crate::views::wiki::model::Summary;
use crate::{t, tf};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Artifact {
    pub id: String,
    pub task_id: String,
    /// pr, plan, report, wiki or evidence.
    pub kind: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub title: Option<String>,
    pub state: String,
}

#[derive(Debug, Deserialize)]
struct Listed {
    items: Vec<Artifact>,
}

pub fn parse_list(v: Value) -> Result<Vec<Artifact>, CaptainError> {
    serde_json::from_value::<Listed>(v)
        .map(|l| l.items)
        .map_err(|e| {
            CaptainError::new(
                ErrorCode::Validation,
                tf!(
                    "artifact.list 的结果读不懂：{e}",
                    "Cannot read the artifact.list result: {e}"
                ),
            )
        })
}

/// The two reads behind the list: everything made under the task, and the wiki pages it uses.
#[must_use]
pub fn calls(task_id: &str) -> [Call; 2] {
    [
        Call::new("artifact.list", json!({"rootId": task_id})),
        Call::new("wiki.list", json!({"taskId": task_id})),
    ]
}

/// Events after which the list is read again.
#[must_use]
pub fn refresh_on(event: &str) -> bool {
    matches!(
        event,
        "artifact.added" | "artifact.updated" | "wiki.linked" | "wiki.unlinked" | "wiki.edited"
    )
}

/// The library's 成品 shelf: what tasks made, without the wiki pages, which are on the 知识 shelf
/// next to it (listing them twice is what made Wiki and 产出 look like one page twice).
#[must_use]
pub fn outputs_only(items: &[Artifact]) -> Vec<Artifact> {
    items.iter().filter(|a| a.kind != "wiki").cloned().collect()
}

/// Where a row opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    Wiki(String),
    /// A PR or a hosted report: the system browser.
    Url(String),
    /// A file on this machine, in the person's editor.
    File(Made),
    /// Plain text: shown, and copyable.
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    /// 草稿, 用到, or the subtask it came from (by title: ids are not shown).
    pub notes: Vec<String>,
    pub open: Open,
}

/// A function, not a const: the names follow the app's language.
fn group_names() -> [(&'static str, &'static [&'static str]); 4] {
    [
        ("Pull request", &["pr"]),
        (
            t!("计划、报告和文件", "Plans, reports and files"),
            &["plan", "report"],
        ),
        ("Wiki", &["wiki"]),
        (t!("证据", "Evidence"), &["evidence"]),
    ]
}

fn open_of(a: &Artifact) -> Open {
    let r = &a.reference;
    if a.kind == "wiki" {
        Open::Wiki(r.clone())
    } else if r.starts_with("https://") || r.starts_with("http://") {
        Open::Url(r.clone())
    } else {
        Made::of(&a.kind, r, &a.task_id).map_or_else(|| Open::Text(r.clone()), Open::File)
    }
}

/// Grouped rows for `task_id`. `title_of` names another task (a subtask) for the row's note.
/// Wiki pages the task uses but no artifact names are added to the Wiki group as 用到.
#[must_use]
pub fn groups(
    task_id: &str,
    items: &[Artifact],
    used: &[Summary],
    title_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<(&'static str, Vec<Row>)> {
    group_names()
        .iter()
        .map(|(name, kinds)| {
            let mut rows: Vec<Row> = items
                .iter()
                .filter(|a| kinds.contains(&a.kind.as_str()))
                .map(|a| {
                    let mut notes = Vec::new();
                    if a.state == "draft" {
                        notes.push(t!("草稿", "draft").to_owned());
                    }
                    if a.task_id != task_id {
                        notes.push(
                            title_of(&a.task_id).unwrap_or_else(|| t!("子任务", "subtask").into()),
                        );
                    }
                    Row {
                        label: a.title.clone().unwrap_or_else(|| a.reference.clone()),
                        notes,
                        open: open_of(a),
                    }
                })
                .collect();
            if kinds.contains(&"wiki") {
                rows.extend(
                    used.iter()
                        .filter(|p| {
                            !items
                                .iter()
                                .any(|a| a.kind == "wiki" && a.reference == p.id)
                        })
                        .map(|p| Row {
                            label: p.title.clone(),
                            notes: vec![t!("用到", "uses").into()],
                            open: Open::Wiki(p.id.clone()),
                        }),
                );
            }
            (*name, rows)
        })
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
}
