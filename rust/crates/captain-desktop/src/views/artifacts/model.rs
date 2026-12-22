//! `artifact.list` as the 成品 shelf needs it: what is on it, what a search finds, where it opens.

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::Value;

use crate::ui::paths::Made;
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
    pub created_by: String,
    pub created_at: String,
}

impl Artifact {
    #[must_use]
    pub fn name(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.reference)
    }

    #[must_use]
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "pr" => "PR",
            "plan" => t!("计划", "Plan"),
            "report" => t!("报告", "Report"),
            "evidence" => t!("证据", "Evidence"),
            _ => t!("其他", "Other"),
        }
    }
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

/// Events after which the list is read again.
#[must_use]
pub fn refresh_on(event: &str) -> bool {
    matches!(event, "artifact.added" | "artifact.updated")
}

/// The library's 成品 shelf, newest first: what tasks made, without the wiki pages, which are on
/// the 知识 shelf next to it (listing them twice is what made Wiki and 产出 look like one page twice).
#[must_use]
pub fn outputs(mut items: Vec<Artifact>) -> Vec<Artifact> {
    items.retain(|a| a.kind != "wiki");
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    items
}

/// Whether all of `words` are in the output's title, address or kind, or in its task's title.
#[must_use]
pub fn matches(a: &Artifact, task: &str, words: &str) -> bool {
    let all = [a.name(), &a.reference, a.kind_label(), task]
        .join("\n")
        .to_lowercase();
    words
        .to_lowercase()
        .split_whitespace()
        .all(|w| all.contains(w))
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

/// Where `a` opens.
#[must_use]
pub fn open_of(a: &Artifact) -> Open {
    let r = &a.reference;
    if a.kind == "wiki" {
        Open::Wiki(r.clone())
    } else if r.starts_with("https://") || r.starts_with("http://") {
        Open::Url(r.clone())
    } else {
        Made::of(&a.kind, r, &a.task_id).map_or_else(|| Open::Text(r.clone()), Open::File)
    }
}
