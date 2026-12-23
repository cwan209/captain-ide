//! `wiki.list` / `wiki.search` / `wiki.show` results and the list and page the wiki view draws.

use captain_protocol::{CaptainError, ErrorCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::views::Call;
use crate::{t, tf};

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
    pub fn label(self) -> &'static str {
        match self {
            Self::Spec => t!("规格", "Spec"),
            Self::Plan => t!("计划", "Plan"),
            Self::Decision => t!("决定", "Decision"),
            Self::Evidence => t!("证据", "Evidence"),
            Self::Research => t!("调研", "Research"),
            Self::Digest => t!("摘要", "Summary"),
            Self::Design => t!("设计", "Design"),
            Self::Other => t!("其他", "Other"),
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
    /// What its route calls it: readable where it has a slug, so the breadcrumb shows no id.
    #[must_use]
    pub fn name(&self) -> &str {
        if self.slug.is_empty() {
            &self.id
        } else {
            &self.slug
        }
    }

    #[must_use]
    pub fn superseded(&self) -> bool {
        self.state == "superseded"
    }
}

/// Who wrote a page, in words: ids are not shown in the app.
#[must_use]
pub fn author_label(author: &str) -> &'static str {
    match author {
        "user" => t!("你", "You"),
        "captain" => "Captain",
        "system" => t!("系统", "System"),
        "external" => t!("外部", "External"),
        a if a.starts_with("run:") => "agent",
        a if a.starts_with("token:") => t!("外部客户端", "External client"),
        a if a.starts_with("source:") => t!("来源", "Source"),
        _ => t!("未知", "Unknown"),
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

/// One list row. `snippet` is the search hit's text, on one line.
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
        CaptainError::new(
            ErrorCode::Validation,
            tf!(
                "{method} 的结果读不懂：{e}",
                "Could not read the {method} result: {e}"
            ),
        )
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

/// The words of a hit on one line: its marks, code fences and line starts (`#`, `-`, `>`) say
/// nothing in a list row, and neither do the marks of bold and code.
fn one_line(snippet: &str) -> String {
    let words = snippet.replace(['[', ']'], "").replace("**", "");
    let lines = words
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("```"))
        .map(|l| {
            let text = l.trim_start_matches(['#', '>', '-', '*']);
            if text.is_empty() || text.starts_with(' ') {
                text.trim()
            } else {
                l
            }
        })
        .filter(|l| !l.is_empty());
    lines.collect::<Vec<_>>().join(" ").replace('`', "")
}

/// Search hits keep the daemon's rank. The daemon wraps each hit in `[` `]` (FTS5 `snippet`);
/// the list shows the words without them.
pub fn search_items(v: Value) -> Result<Vec<Item>, CaptainError> {
    Ok(parse::<Found>("wiki.search", v)?
        .items
        .into_iter()
        .map(|h| Item {
            page: h.page,
            snippet: Some(one_line(&h.snippet)),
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
    /// What it is to this page.
    pub role: &'static str,
    pub target: Target,
}

/// What the linked thing is to this page, as a phrase: the role and the direction as two words
/// ("uses · cited by") did not say which of the two uses the other.
fn role_label(l: &Link) -> &'static str {
    match (l.role.as_str(), l.direction == "in") {
        ("source", false) => t!("这页的来源", "Source of this page"),
        ("source", true) => t!("来自这页", "Came from this page"),
        ("uses", false) => t!("这页用到它", "Used by this page"),
        ("uses", true) => t!("用到这页", "Uses this page"),
        ("supersedes", false) => t!("被这页取代", "Replaced by this page"),
        ("supersedes", true) => t!("取代了这页", "Replaces this page"),
        _ => t!("相关", "Related"),
    }
}

/// The page's links in groups: tasks, then wiki pages, then artifacts (both directions, §5.6).
#[must_use]
pub fn link_groups(links: &[Link]) -> Vec<(&'static str, Vec<LinkRow>)> {
    let group = |kind: &str| -> Vec<LinkRow> {
        links
            .iter()
            .filter(|l| l.kind == kind)
            .map(|l| {
                let title = l
                    .title
                    .clone()
                    .unwrap_or_else(|| t!("（没有标题）", "(no title)").into());
                let (label, target) = match l.kind.as_str() {
                    "task" if l.deleted => (
                        tf!("已删除的任务（{title}）", "Deleted task ({title})"),
                        Target::Gone,
                    ),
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
    [
        (t!("任务", "Task"), "task"),
        ("Wiki", "wiki"),
        (t!("产出", "Output"), "artifact"),
    ]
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
        || t!("这页已被取代", "This page has been superseded").to_owned(),
        |r| tf!("这页已被取代：{r}", "This page has been superseded: {r}"),
    );
    Some((why, p.superseded_by.clone()))
}

/// A page body as shown. Decision pages written before 12/20 open with
/// `**Question** (run:r_…, a_…):` and `**Answer** (user, time):`: the ids and the English go. Since
/// then the daemon heads them `**问题**` and `**回答**（time）`: they follow the app's language, and the
/// time, a machine's, goes too (the page says when it changed).
#[must_use]
pub fn readable_body(body: &str) -> String {
    body.lines()
        .map(|l| {
            if l == "**问题**" // lang: as-is
                || (l.starts_with("**Question** (") && l.ends_with("):"))
            {
                t!("**问题**", "**Question**")
            } else if l.starts_with("**回答**（") // lang: as-is
                || (l.starts_with("**Answer** (") && l.ends_with("):"))
            {
                t!("**回答**", "**Answer**")
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The body under the page's title: agents often open it with the title once more.
#[must_use]
pub fn body_under_title(page: &Page) -> String {
    let body = readable_body(&page.body);
    let mut rest = body.trim_start().splitn(2, '\n');
    let first = rest.next().and_then(|l| l.strip_prefix("# "));
    if first.is_some_and(|l| l.trim() == page.summary.title.trim()) {
        return rest.next().unwrap_or_default().trim_start().to_owned();
    }
    body
}
