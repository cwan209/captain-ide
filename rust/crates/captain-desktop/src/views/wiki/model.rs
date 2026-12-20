//! `wiki.list` / `wiki.search` / `wiki.show` results and the list and page the wiki view draws.

use captain_protocol::{CaptainError, ErrorCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::views::Call;

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Spec,
    Plan,
    Decision,
    Evidence,
    #[default]
    Research,
    Digest,
    Design,
    #[serde(other)]
    Other,
}

impl Kind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Spec => "规格",
            Self::Plan => "计划",
            Self::Decision => "决定",
            Self::Evidence => "证据",
            Self::Research => "调研",
            Self::Digest => "摘要",
            Self::Design => "设计",
            Self::Other => "其他",
        }
    }
}

/// A page without its body: a list or search row.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Summary {
    pub id: String,
    /// Readable (any script, dashes); the route uses it so the breadcrumb shows no id.
    pub slug: String,
    pub title: String,
    pub kind: Kind,
    pub state: String,
    pub superseded_by: Option<String>,
    pub superseded_reason: Option<String>,
    pub author: String,
    pub labels: Vec<String>,
    pub updated_at: String,
    pub version: u64,
}

impl Summary {
    #[must_use]
    pub fn superseded(&self) -> bool {
        self.state == "superseded"
    }
}

/// Who wrote a page, in words: ids are not shown in the app.
#[must_use]
pub fn author_label(author: &str) -> &'static str {
    match author {
        "user" => "你",
        "captain" => "Captain",
        "system" => "系统",
        "external" => "外部",
        a if a.starts_with("run:") => "agent",
        a if a.starts_with("token:") => "外部客户端",
        a if a.starts_with("source:") => "来源",
        _ => "未知",
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Page {
    #[serde(flatten)]
    pub summary: Summary,
    pub body: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Link {
    /// `out` = this page points at it, `in` = it points at this page.
    pub direction: String,
    pub role: String,
    /// task, wiki or artifact.
    pub kind: String,
    pub id: String,
    pub title: Option<String>,
    pub state: Option<String>,
    pub deleted: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Shown {
    pub page: Page,
    pub links: Vec<Link>,
}

/// One list row. `snippet` is the search hit's text, markdown already stripped by the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub page: Summary,
    pub snippet: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    items: Vec<Summary>,
}

#[derive(Debug, Deserialize)]
struct Hit {
    page: Summary,
    snippet: String,
}

#[derive(Debug, Deserialize)]
struct Found {
    items: Vec<Hit>,
}

fn parse<T: DeserializeOwned>(method: &str, v: Value) -> Result<T, CaptainError> {
    serde_json::from_value(v).map_err(|e| {
        CaptainError::new(ErrorCode::Validation, format!("{method} 的结果读不懂：{e}"))
    })
}

/// The list: newest change first, current pages before superseded ones (§5.6: superseded stay
/// listed, greyed, below).
pub fn list_items(v: Value) -> Result<Vec<Item>, CaptainError> {
    let mut items = parse::<Listed>("wiki.list", v)?.items;
    items.sort_by(|a, b| {
        a.superseded()
            .cmp(&b.superseded())
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    Ok(items
        .into_iter()
        .map(|page| Item {
            page,
            snippet: None,
        })
        .collect())
}

/// Search hits keep the daemon's rank. The daemon wraps each hit in `[` `]` (FTS5 `snippet`);
/// the list shows the words without them.
pub fn search_items(v: Value) -> Result<Vec<Item>, CaptainError> {
    Ok(parse::<Found>("wiki.search", v)?
        .items
        .into_iter()
        .map(|h| Item {
            page: h.page,
            snippet: Some(h.snippet.replace(['[', ']'], "")),
        })
        .collect())
}

pub fn shown(v: Value) -> Result<Shown, CaptainError> {
    parse("wiki.show", v)
}

/// What the list asks for: a search when there is a query, else every page (of one kind).
#[must_use]
pub fn list_call(query: &str, kind: Option<Kind>) -> Call {
    let q = query.trim();
    if !q.is_empty() {
        return Call::new("wiki.search", json!({"query": q}));
    }
    match kind {
        Some(k) if k != Kind::Other => Call::new("wiki.list", json!({"kind": k})),
        _ => Call::new("wiki.list", json!({})),
    }
}

/// Where a link row goes when clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Task(String),
    Wiki(String),
    /// An artifact: the artifacts list opens it.
    Artifact(String),
    /// A deleted task: nothing to open.
    Gone,
}

/// A link row: words for the view and where it leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRow {
    pub label: String,
    /// 来源 / 用到 / 取代, and the direction as 引用了 / 被引用.
    pub role: String,
    pub target: Target,
}

fn role_label(l: &Link) -> String {
    let role = match l.role.as_str() {
        "source" => "来源",
        "uses" => "用到",
        "supersedes" => "取代",
        _ => "相关",
    };
    let dir = if l.direction == "in" {
        "被引用"
    } else {
        "引用了"
    };
    format!("{role} · {dir}")
}

/// The page's links in groups: tasks, then wiki pages, then artifacts (both directions, §5.6).
#[must_use]
pub fn link_groups(links: &[Link]) -> Vec<(&'static str, Vec<LinkRow>)> {
    let group = |kind: &str| -> Vec<LinkRow> {
        links
            .iter()
            .filter(|l| l.kind == kind)
            .map(|l| {
                let title = l.title.clone().unwrap_or_else(|| "（没有标题）".into());
                let (label, target) = match l.kind.as_str() {
                    "task" if l.deleted => (format!("已删除的任务（{title}）"), Target::Gone),
                    "task" => (title, Target::Task(l.id.clone())),
                    "wiki" => (title, Target::Wiki(l.id.clone())),
                    _ => (title, Target::Artifact(l.id.clone())),
                };
                LinkRow {
                    label,
                    role: role_label(l),
                    target,
                }
            })
            .collect()
    };
    [("任务", "task"), ("Wiki", "wiki"), ("产出", "artifact")]
        .into_iter()
        .map(|(name, kind)| (name, group(kind)))
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
}

/// The banner over a superseded page: why, and the page that replaced it.
#[must_use]
pub fn superseded_banner(p: &Summary) -> Option<(String, Option<String>)> {
    if !p.superseded() {
        return None;
    }
    let why = p.superseded_reason.as_deref().map_or_else(
        || "这页已被取代".to_owned(),
        |r| format!("这页已被取代：{r}"),
    );
    Some((why, p.superseded_by.clone()))
}

/// A page body as shown. Decision pages written before 12/20 open with
/// `**Question** (run:r_…, a_…):` and `**Answer** (user, time):`: the ids and the English go.
#[must_use]
pub fn readable_body(body: &str) -> String {
    body.lines()
        .map(|l| {
            if l.starts_with("**Question** (") && l.ends_with("):") {
                "**问题**"
            } else if l.starts_with("**Answer** (") && l.ends_with("):") {
                "**回答**"
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
