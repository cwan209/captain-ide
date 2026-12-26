//! The wiki, artifacts and links (TECH_DESIGN §5.6). Pages are knowledge that outlives a run and
//! a task: deleting a task keeps its pages, and their links to it show it as deleted. Artifacts
//! (PRs, plans, reports, pages, evidence) belong to one task and go with it.
//!
//! Every event carries the whole row, so a replay rebuilds the tables from the log alone.

pub(crate) mod artifacts;
mod brief;
mod commands;
mod queries;

pub use artifacts::{Artifact, ArtifactAddParams, ArtifactListParams, ArtifactSetParams};
pub(crate) use brief::brief_section;
pub use commands::{WikiCreateParams, WikiEditParams, WikiLinkParams, WikiSupersedeParams};
pub(crate) use commands::{as_asked, record_decision, restore_decision, withdraw_decision};
pub use queries::{LinkView, SearchHit, WikiListParams, WikiShow};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{OrInternal, internal};
use crate::sql::{Obj, camel_row, execute, query, query_one};
use crate::{Result, tx::Tx};

/// A wiki page (wire `WikiPage`). `kind` and `state` were checked against the protocol at the
/// daemon's edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiPage {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub kind: String,
    pub author: String,
    pub labels: Vec<String>,
    pub body: String,
    pub state: String,
    pub superseded_by: Option<String>,
    pub superseded_reason: Option<String>,
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// One `links` row (wire `Link`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub src_kind: String,
    pub src_id: String,
    pub dst_kind: String,
    pub dst_id: String,
    pub role: String,
    pub task_title: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageResult {
    pub page: WikiPage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkResult {
    pub link: Link,
}

const PAGE_COLS: &str = "id, slug, title, kind, author, labels, body, state, superseded_by, \
                         superseded_reason, version, created_at, updated_at";

/// Labels are stored as a JSON array in a text column.
fn page_of(mut o: Obj) -> Result<WikiPage> {
    let labels = match o.remove("labels") {
        Some(Value::String(s)) => serde_json::from_str(&s).or_internal()?,
        _ => Value::Array(Vec::new()),
    };
    o.insert("labels".into(), labels);
    serde_json::from_value(Value::Object(o)).or_internal()
}

pub(crate) fn find_page(conn: &Connection, id: &str) -> Result<Option<WikiPage>> {
    query_one(
        conn,
        &format!("SELECT {PAGE_COLS} FROM wiki_pages WHERE id = ?1"),
        &[&id],
        |r| page_of(camel_row(r)?),
    )
}

pub(crate) fn select_pages(
    conn: &Connection,
    where_sql: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Vec<WikiPage>> {
    query(
        conn,
        &format!("SELECT {PAGE_COLS} FROM wiki_pages {where_sql}"),
        params,
        |r| page_of(camel_row(r)?),
    )
}

/// Insert or overwrite a page from its full row (commands and replay alike).
fn put_page(conn: &Connection, p: &WikiPage) -> Result<()> {
    let labels = serde_json::to_string(&p.labels).or_internal()?;
    execute(
        conn,
        &format!(
            "INSERT INTO wiki_pages ({PAGE_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(id) DO UPDATE SET slug = excluded.slug, title = excluded.title,
               kind = excluded.kind, labels = excluded.labels, body = excluded.body,
               state = excluded.state, superseded_by = excluded.superseded_by,
               superseded_reason = excluded.superseded_reason, version = excluded.version,
               updated_at = excluded.updated_at"
        ),
        &[
            &p.id,
            &p.slug,
            &p.title,
            &p.kind,
            &p.author,
            &labels,
            &p.body,
            &p.state,
            &p.superseded_by,
            &p.superseded_reason,
            &p.version,
            &p.created_at,
            &p.updated_at,
        ],
    )?;
    Ok(())
}

/// Whether the link was new.
fn put_link(conn: &Connection, l: &Link) -> Result<bool> {
    let n = execute(
        conn,
        "INSERT OR IGNORE INTO links (src_kind, src_id, dst_kind, dst_id, role, task_title, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        &[
            &l.src_kind,
            &l.src_id,
            &l.dst_kind,
            &l.dst_id,
            &l.role,
            &l.task_title,
            &l.created_at,
        ],
    )?;
    Ok(n == 1)
}

fn drop_link(conn: &Connection, l: &Link) -> Result<()> {
    execute(
        conn,
        "DELETE FROM links WHERE src_kind = ?1 AND src_id = ?2 AND dst_kind = ?3 AND dst_id = ?4 AND role = ?5",
        &[&l.src_kind, &l.src_id, &l.dst_kind, &l.dst_id, &l.role],
    )?;
    Ok(())
}

fn emit_page(tx: &mut Tx<'_>, kind: &str, page: &WikiPage, link: Option<&Link>) -> Result<()> {
    let mut payload = Obj::new();
    payload.insert("page".into(), serde_json::to_value(page).or_internal()?);
    if let Some(l) = link {
        payload.insert("link".into(), serde_json::to_value(l).or_internal()?);
    }
    tx.emit(kind, "wiki", &page.id, payload)?;
    Ok(())
}

fn emit_link(tx: &mut Tx<'_>, kind: &str, page_id: &str, link: &Link) -> Result<()> {
    let mut payload = Obj::new();
    payload.insert("link".into(), serde_json::to_value(link).or_internal()?);
    tx.emit(kind, "wiki", page_id, payload)?;
    Ok(())
}

fn field<T: serde::de::DeserializeOwned>(p: &Obj, key: &str) -> Result<T> {
    let v = p
        .get(key)
        .cloned()
        .ok_or_else(|| internal(format!("event payload has no {key}")))?;
    serde_json::from_value(v).or_internal()
}

/// Rebuild from one `wiki.*` or `artifact.*` event.
pub(crate) fn replay(conn: &Connection, kind: &str, p: &Obj) -> Result<()> {
    match kind {
        "wiki.created" | "wiki.edited" | "wiki.superseded" => {
            put_page(conn, &field(p, "page")?)?;
            if p.contains_key("link") {
                put_link(conn, &field(p, "link")?)?;
            }
            Ok(())
        }
        "wiki.linked" => put_link(conn, &field(p, "link")?).map(|_| ()),
        "wiki.unlinked" => drop_link(conn, &field(p, "link")?),
        "artifact.added" | "artifact.updated" => {
            if let Some(id) = p.get("replaces").and_then(serde_json::Value::as_str) {
                artifacts::forget(conn, id)?;
            }
            artifacts::put_artifact(conn, &field(p, "artifact")?)
        }
        other => Err(internal(format!("no replay for {other}"))),
    }
}

/// A task subtree is being deleted (§5.9): its artifacts go; pages and their links to the tasks
/// stay, shown as links to deleted tasks.
pub(crate) fn forget_tasks(conn: &Connection, tasks_json: &str) -> Result<()> {
    execute(
        conn,
        "DELETE FROM links WHERE (src_kind = 'artifact' AND src_id IN
             (SELECT id FROM artifacts WHERE task_id IN (SELECT value FROM json_each(?1))))
           OR (dst_kind = 'artifact' AND dst_id IN
             (SELECT id FROM artifacts WHERE task_id IN (SELECT value FROM json_each(?1))))",
        &[&tasks_json],
    )?;
    execute(
        conn,
        "DELETE FROM artifacts WHERE task_id IN (SELECT value FROM json_each(?1))",
        &[&tasks_json],
    )?;
    Ok(())
}
