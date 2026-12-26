//! Artifacts: what a task produced (design §1 right column). Each belongs to one task and is
//! deleted with it; its events are on the task, so a delete purges them too.

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::queries::resolve_page;
use crate::domains::tasks::{load_task, subtree_ids};
use crate::error::{OrInternal, not_found};
use crate::sql::{Obj, execute, resolve_id, select, select_one};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

/// One artifact (wire `Artifact`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub id: String,
    pub kind: String,
    #[serde(rename = "ref")]
    pub ref_: String,
    pub title: Option<String>,
    pub state: String,
    pub task_id: String,
    pub created_by: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactAddParams {
    pub task_id: String,
    pub kind: String,
    #[serde(rename = "ref")]
    pub ref_: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactListParams {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub root_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSetParams {
    pub id: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactResult {
    pub artifact: Artifact,
}

const COLS: &str = "id, kind, ref, title, state, task_id, created_by, created_at";

pub(crate) fn put_artifact(conn: &Connection, a: &Artifact) -> Result<()> {
    execute(
        conn,
        "INSERT INTO artifacts (id, kind, ref, title, state, task_id, created_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET ref = excluded.ref, title = excluded.title, state = excluded.state",
        &[
            &a.id,
            &a.kind,
            &a.ref_,
            &a.title,
            &a.state,
            &a.task_id,
            &a.created_by,
            &a.created_at,
        ],
    )?;
    Ok(())
}

fn emit(tx: &mut Tx<'_>, kind: &str, a: &Artifact) -> Result<()> {
    let mut payload = Obj::new();
    payload.insert("artifact".into(), serde_json::to_value(a).or_internal()?);
    tx.emit(kind, "task", &a.task_id, payload)?;
    Ok(())
}

pub(crate) fn add(
    tx: &mut Tx<'_>,
    task_id: &str,
    kind: &str,
    r: &str,
    title: Option<&str>,
    state: &str,
) -> Result<Artifact> {
    // The same thing registered twice (wiki create --task-id, then artifact add of the page) is
    // one artifact: answer the one already there, without an event.
    if let Some(found) = select_one::<Artifact>(
        tx.conn,
        &format!("SELECT {COLS} FROM artifacts WHERE task_id = ?1 AND kind = ?2 AND ref = ?3"),
        &[&task_id, &kind, &r],
    )? {
        return Ok(found);
    }
    let a = Artifact {
        id: tx.new_id(IdKind::Artifact)?,
        kind: kind.to_owned(),
        ref_: r.to_owned(),
        title: title.map(str::to_owned),
        state: state.to_owned(),
        task_id: task_id.to_owned(),
        created_by: tx.actor().to_owned(),
        created_at: tx.now().to_owned(),
    };
    put_artifact(tx.conn, &a)?;
    emit(tx, "artifact.added", &a)?;
    Ok(a)
}

/// The PR linked as `from` is now at `to`: each task goes on having one link to it, the older one.
/// Answers how many links changed.
pub(crate) fn moved(tx: &mut Tx<'_>, from: &str, to: &str, title: &str) -> Result<usize> {
    let sql = format!("SELECT {COLS} FROM artifacts WHERE kind = 'pr' AND ref = ?1");
    let old: Vec<Artifact> = select(tx.conn, &sql, &[&from])?;
    for a in &old {
        let sql = format!("{sql} AND task_id = ?2");
        let twin = select_one::<Artifact>(tx.conn, &sql, &[&to, &a.task_id])?;
        let mut payload = Obj::new();
        if let Some(twin) = twin {
            forget(tx.conn, &twin.id)?;
            payload.insert("replaces".into(), twin.id.into());
        }
        let now = Artifact {
            ref_: to.to_owned(),
            title: Some(title.to_owned()),
            ..a.clone()
        };
        put_artifact(tx.conn, &now)?;
        payload.insert("artifact".into(), serde_json::to_value(&now).or_internal()?);
        tx.emit("artifact.updated", "task", &a.task_id, payload)?;
    }
    Ok(old.len())
}

pub(crate) fn forget(conn: &Connection, id: &str) -> Result<()> {
    execute(conn, "DELETE FROM artifacts WHERE id = ?1", &[&id])?;
    Ok(())
}

fn load(conn: &Connection, id: &str) -> Result<Artifact> {
    select_one(
        conn,
        &format!("SELECT {COLS} FROM artifacts WHERE id = ?1"),
        &[&id],
    )?
    .ok_or_else(|| not_found(format!("no artifact {id}")))
}

impl Core {
    pub fn artifact_add(
        &mut self,
        ctx: &Ctx,
        p: &ArtifactAddParams,
    ) -> Result<CommandOutput<ArtifactResult>> {
        self.command("artifact.add", ctx, p, |tx| {
            let task = load_task(tx.conn, &resolve_id(tx.conn, IdKind::Task, &p.task_id)?)?;
            // A wiki artifact names a page: store its full id whatever was typed.
            let (r, title) = if p.kind == "wiki" {
                let page = resolve_page(tx.conn, &p.ref_)?;
                (page.id, p.title.clone().or(Some(page.title)))
            } else {
                (p.ref_.clone(), p.title.clone())
            };
            let state = p.state.as_deref().unwrap_or("final");
            let artifact = add(tx, &task.id, &p.kind, &r, title.as_deref(), state)?;
            Ok(ArtifactResult { artifact })
        })
    }

    pub fn artifact_set(
        &mut self,
        ctx: &Ctx,
        p: &ArtifactSetParams,
    ) -> Result<CommandOutput<ArtifactResult>> {
        self.command("artifact.set", ctx, p, |tx| {
            let mut a = load(tx.conn, &resolve_id(tx.conn, IdKind::Artifact, &p.id)?)?;
            if let Some(s) = &p.state {
                a.state.clone_from(s);
            }
            if let Some(t) = &p.title {
                a.title = Some(t.clone());
            }
            put_artifact(tx.conn, &a)?;
            emit(tx, "artifact.updated", &a)?;
            Ok(ArtifactResult { artifact: a })
        })
    }

    /// Newest first. `root_id`: every task of that tree.
    pub fn artifact_list(&self, p: &ArtifactListParams) -> Result<Vec<Artifact>> {
        let mut tasks: Vec<String> = Vec::new();
        if let Some(r) = &p.task_id {
            tasks.push(resolve_id(&self.conn, IdKind::Task, r)?);
        }
        if let Some(r) = &p.root_id {
            let root = resolve_id(&self.conn, IdKind::Task, r)?;
            tasks.extend(subtree_ids(&self.conn, &root)?);
        }
        let filter = (p.task_id.is_some() || p.root_id.is_some())
            .then(|| serde_json::to_string(&tasks))
            .transpose()
            .or_internal()?;
        select(
            &self.conn,
            &format!(
                "SELECT {COLS} FROM artifacts
                 WHERE (?1 IS NULL OR task_id IN (SELECT value FROM json_each(?1)))
                   AND (?2 IS NULL OR kind = ?2)
                 ORDER BY created_at DESC, id DESC"
            ),
            &[&filter, &p.kind],
        )
    }
}
