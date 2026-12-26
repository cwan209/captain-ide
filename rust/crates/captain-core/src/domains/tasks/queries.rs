use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::derive::{DeriveInput, RunBrief, derive_nodes};
use super::passed_on;
use super::rows::{children_of, deps_in, load_task, tasks_in};
use super::scope::Scope;
use crate::domains::comments;
use crate::domains::plans::{decided, mockup};
use crate::domains::runs::session_costs;
use crate::error::{OrInternal, not_found, validation};
use crate::events::{ReadEventsParams, read_events};
use crate::json::{js_len, js_prefix};
use crate::model::{
    CommentField, CommentThreadState, RunRole, RunState, Task, TaskDep, TaskIntent, TaskNode,
    TaskPhase, VerdictBrief, VerdictResult, VerdictStage,
};
use crate::sql::{query, resolve_id, sql_to_json};
use crate::tx::Event;
use crate::{Core, Result};

fn derive_input(conn: &Connection, scope: &Scope) -> Result<DeriveInput> {
    let part = scope.params();
    let mut current_run = HashMap::new();
    // An agent from before the picked version did not do the task's work: the app wrote to it.
    for (task, id, state, role) in query(
        conn,
        &format!(
            "SELECT r.task_id, r.id, r.state, r.role FROM runs r
             WHERE r.task_id IS NOT NULL AND r.role <> 'verifier' AND r.trial_id IS NULL{}
               AND r.id = (SELECT max(id) FROM runs x
                           WHERE x.task_id = r.task_id AND x.role <> 'verifier' AND x.trial_id IS NULL
                             AND x.id >= coalesce((SELECT picked_run_id FROM tasks
                                                   WHERE id = x.task_id), ''))",
            scope.and("r.task_id")
        ),
        &part,
        |r| {
            Ok((
                r.get::<_, String>(0).or_internal()?,
                r.get::<_, String>(1).or_internal()?,
                r.get::<_, String>(2).or_internal()?,
                r.get::<_, String>(3).or_internal()?,
            ))
        },
    )? {
        let state: RunState = serde_json::from_value(Value::String(state)).or_internal()?;
        let role: RunRole = serde_json::from_value(Value::String(role)).or_internal()?;
        current_run.insert(task, RunBrief { id, state, role });
    }
    let user_asks: HashMap<String, i64> = query(
        conn,
        &format!(
            "SELECT task_id, count(*) AS n FROM asks
             WHERE state = 'open' AND route_to = 'user' AND task_id IS NOT NULL{} GROUP BY task_id",
            scope.and("task_id")
        ),
        &part,
        |r| Ok((r.get(0).or_internal()?, r.get(1).or_internal()?)),
    )?
    .into_iter()
    .collect();
    let costs = session_costs(&scope.and_sessions());
    let mut run_cost = HashMap::new();
    for (task, usd, est) in query(
        conn,
        &format!(
            "SELECT task_id, sum(usd) AS usd, max(est) AS est FROM ({costs})
             WHERE task_id IS NOT NULL{} GROUP BY task_id",
            scope.and("task_id")
        ),
        &part,
        |r| {
            Ok((
                r.get::<_, String>(0).or_internal()?,
                sql_to_json(r.get_ref(1).or_internal()?)?,
                r.get::<_, Option<i64>>(2).or_internal()?,
            ))
        },
    )? {
        if let Some(usd) = usd.as_f64() {
            run_cost.insert(task, (usd, est == Some(1)));
        }
    }
    Ok(DeriveInput {
        tasks: tasks_in(conn, scope)?,
        deps: deps_in(conn, scope)?,
        current_run,
        user_asks,
        run_cost,
        verdicts: newest_verdicts(conn, scope)?,
    })
}

/// The newest verdict per task (a cross-verify panel's last word, when verifiers disagree).
fn newest_verdicts(conn: &Connection, scope: &Scope) -> Result<HashMap<String, VerdictBrief>> {
    let mut out = HashMap::new();
    // Oldest first, so the newest write per task wins.
    for (task, v) in query(
        conn,
        &format!(
            "SELECT task_id, stage, result, passed, total, created_at FROM verdicts
             WHERE 1{} ORDER BY created_at, id",
            scope.and("task_id")
        ),
        &scope.params(),
        |r| {
            let stage: String = r.get(1).or_internal()?;
            let result: String = r.get(2).or_internal()?;
            Ok((
                r.get::<_, String>(0).or_internal()?,
                VerdictBrief {
                    stage: serde_json::from_value::<VerdictStage>(Value::String(stage))
                        .or_internal()?,
                    result: serde_json::from_value::<VerdictResult>(Value::String(result))
                        .or_internal()?,
                    passed: r.get(3).or_internal()?,
                    total: r.get(4).or_internal()?,
                    created_at: r.get(5).or_internal()?,
                },
            ))
        },
    )? {
        out.insert(task, v);
    }
    Ok(out)
}

/// Every task with its derived fields, by id.
pub type TaskNodes = Arc<HashMap<String, TaskNode>>;

/// The forest as last derived, and the state of the database it was derived from. Archived tasks
/// stay in it, so it only grows: with 1,500 tasks deriving it took 13 ms, and the daemon asks for it
/// many times for each event (exploratory test, 12/23).
#[derive(Default)]
pub(crate) struct NodesCache(RefCell<Option<((u64, i64), TaskNodes)>>);

/// Changes with every write: rows this connection changed, and commits of any other one. A write
/// that is rolled back counts too, which only costs a derivation.
fn written(conn: &Connection) -> Result<(u64, i64)> {
    let mut others = conn.prepare_cached("PRAGMA data_version").or_internal()?;
    let others = others.query_row([], |r| r.get(0)).or_internal()?;
    Ok((conn.total_changes(), others))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskGet {
    pub task: TaskNode,
    pub blockers: Vec<String>,
    pub blocks: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskTreeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskTree {
    pub nodes: Vec<TaskNode>,
    pub deps: Vec<TaskDep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefResult {
    pub brief: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryParams {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryItem {
    pub seq: i64,
    pub ts: String,
    pub actor: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub items: Vec<HistoryItem>,
    pub next_cursor: Option<String>,
}

fn by_ord(a: &TaskNode, b: &TaskNode) -> std::cmp::Ordering {
    a.task
        .ord
        .total_cmp(&b.task.ord)
        .then_with(|| a.task.id.cmp(&b.task.id))
}

/// Longest stretch of a parent's brief quoted into a child's (UTF-16 units, as JS `slice`).
const PARENT_BRIEF_MAX: usize = 1500;

impl Core {
    /// Every task with its derived fields, by id.
    pub fn task_nodes(&self) -> Result<TaskNodes> {
        if let Some(nodes) = self.derived()? {
            return Ok(nodes);
        }
        let now = written(&self.conn)?;
        let nodes = Arc::new(derive_nodes(&derive_input(&self.conn, &Scope::ALL)?));
        *self.nodes.0.borrow_mut() = Some((now, Arc::clone(&nodes)));
        Ok(nodes)
    }

    /// The forest, if nothing was written since it was derived.
    fn derived(&self) -> Result<Option<TaskNodes>> {
        let now = written(&self.conn)?;
        let kept = self.nodes.0.borrow();
        Ok(kept
            .as_ref()
            .filter(|(at, _)| *at == now)
            .map(|(_, nodes)| Arc::clone(nodes)))
    }

    /// At least the tasks in `scope`: just those when the forest would have to be derived anew,
    /// which is after every write.
    fn nodes_in(&self, scope: &Scope) -> Result<TaskNodes> {
        if scope.is_all() {
            return self.task_nodes();
        }
        match self.derived()? {
            Some(nodes) => Ok(nodes),
            None => Ok(Arc::new(derive_nodes(&derive_input(&self.conn, scope)?))),
        }
    }

    /// Whether an approved subtask of `task_id` is still to be done: the task can't be finished, or
    /// judged, before it. Drafts don't count: nothing works on them.
    pub fn open_work_under(&self, task_id: &str) -> Result<bool> {
        Ok(children_of(&self.conn, Some(task_id))?.iter().any(|t| {
            t.archived_at.is_none()
                && t.phase == TaskPhase::Approved
                && !matches!(t.intent, TaskIntent::Done | TaskIntent::Cancelled)
        }))
    }

    /// Whether a subtask of the task was finished or cancelled after `run_id` last came to rest:
    /// that agent ended its turn while there was still work under the task.
    pub fn subtask_ended_since_idle(&self, task_id: &str, run_id: &str) -> Result<bool> {
        let v = crate::sql::scalar(
            &self.conn,
            "SELECT 1 FROM events
             WHERE entity = 'task' AND type = 'task.updated'
               AND entity_id IN (SELECT id FROM tasks WHERE parent_id = ?1)
               AND json_extract(payload, '$.after.intent') IN ('done', 'cancelled')
               AND json_extract(payload, '$.before.intent') NOT IN ('done', 'cancelled')
               AND seq > (SELECT max(seq) FROM events
                          WHERE entity = 'run' AND entity_id = ?2 AND type = 'run.state_changed'
                            AND json_extract(payload, '$.after.state') = 'idle')
             LIMIT 1",
            &[&task_id, &run_id],
        )?;
        Ok(!v.is_null())
    }

    /// Levels above a task: 0 for a top-level one.
    pub fn task_depth(&self, r: &str) -> Result<i64> {
        super::depth_of(&self.conn, &resolve_id(&self.conn, IdKind::Task, r)?)
    }

    /// The task as it is stored. [`Core::task_get`] works out the state of everything around it to
    /// give it its own: read this where that state is not needed.
    pub fn task_row(&self, r: &str) -> Result<Task> {
        load_task(&self.conn, &resolve_id(&self.conn, IdKind::Task, r)?)
    }

    pub fn task_get(&self, r: &str) -> Result<TaskGet> {
        let id = resolve_id(&self.conn, IdKind::Task, r)?;
        let scope = Scope::of(&self.conn, &id)?;
        let task = self
            .nodes_in(&scope)?
            .get(&id)
            .cloned()
            .ok_or_else(|| not_found(format!("no task {id}")))?;
        let deps = deps_in(&self.conn, &scope)?;
        Ok(TaskGet {
            blockers: deps
                .iter()
                .filter(|d| d.blocked_id == task.task.id)
                .map(|d| d.blocker_id.clone())
                .collect(),
            blocks: deps
                .iter()
                .filter(|d| d.blocker_id == task.task.id)
                .map(|d| d.blocked_id.clone())
                .collect(),
            task,
        })
    }

    /// Without rootId: top-level tasks only (depth 0) unless depth says otherwise. With rootId:
    /// that task and its descendants (all unless depth limits it). Pre-order by sibling order.
    /// Deps are those among the nodes.
    #[allow(clippy::items_after_statements)]
    pub fn task_tree(&self, p: &TaskTreeParams) -> Result<TaskTree> {
        let include_archived = p.include_archived == Some(true);
        let root = p
            .root_id
            .as_ref()
            .map(|r| resolve_id(&self.conn, IdKind::Task, r))
            .transpose()?;
        let scope = match &root {
            Some(id) => Scope::of(&self.conn, id)?,
            None if include_archived => Scope::ALL,
            None => Scope::live(&self.conn)?,
        };
        let all = self.nodes_in(&scope)?;
        let mut kids: HashMap<Option<&str>, Vec<&TaskNode>> = HashMap::new();
        for n in all.values() {
            kids.entry(n.task.parent_id.as_deref()).or_default().push(n);
        }
        for list in kids.values_mut() {
            list.sort_by(|a, b| by_ord(a, b));
        }
        let mut out: Vec<TaskNode> = Vec::new();
        fn walk(
            n: &TaskNode,
            depth: i64,
            max: i64,
            kids: &HashMap<Option<&str>, Vec<&TaskNode>>,
            include_archived: bool,
            out: &mut Vec<TaskNode>,
        ) {
            if !include_archived && n.task.archived_at.is_some() {
                return;
            }
            out.push(n.clone());
            if depth >= max {
                return;
            }
            for c in kids.get(&Some(n.task.id.as_str())).into_iter().flatten() {
                walk(c, depth + 1, max, kids, include_archived, out);
            }
        }
        match &root {
            None => {
                for top in kids.get(&None).into_iter().flatten() {
                    walk(
                        top,
                        0,
                        p.depth.unwrap_or(0),
                        &kids,
                        include_archived,
                        &mut out,
                    );
                }
            }
            Some(id) => {
                let root = all
                    .get(id)
                    .ok_or_else(|| not_found(format!("no task {id}")))?;
                // Asking for an archived root by id is an explicit request to see it.
                out.push(root.clone());
                let max = p.depth.unwrap_or(i64::MAX);
                if max > 0 {
                    for c in kids.get(&Some(root.task.id.as_str())).into_iter().flatten() {
                        walk(c, 1, max, &kids, include_archived, &mut out);
                    }
                }
            }
        }
        let ids: std::collections::HashSet<&str> = out.iter().map(|n| n.task.id.as_str()).collect();
        let deps = deps_in(&self.conn, &scope)?
            .into_iter()
            .filter(|d| ids.contains(d.blocker_id.as_str()) && ids.contains(d.blocked_id.as_str()))
            .collect();
        Ok(TaskTree { nodes: out, deps })
    }

    /// The brief an agent starts from (§13): the task itself, then just enough of the tree around
    /// it to act alone. Markdown, because both people and agents read it.
    #[allow(clippy::too_many_lines)]
    pub fn task_brief(&self, r: &str) -> Result<BriefResult> {
        let conn = &self.conn;
        let id = resolve_id(conn, IdKind::Task, r)?;
        let scope = Scope::of(conn, &id)?;
        let all = self.nodes_in(&scope)?;
        let task = all
            .get(&id)
            .ok_or_else(|| not_found(format!("no task {r}")))?;
        let bullet =
            |n: &TaskNode| format!("- {} ({}, {})", n.task.title, n.task.id, n.display_state);
        let live = |n: &&TaskNode| n.task.archived_at.is_none();

        let mut out = vec![format!("# {}", task.task.title)];
        if !task.task.brief.trim().is_empty() {
            out.push(task.task.brief.trim().to_owned());
        }
        if !task.task.acceptance.trim().is_empty() {
            out.push(format!("## Done when\n\n{}", task.task.acceptance.trim()));
        }

        let mut path: Vec<&TaskNode> = Vec::new();
        let mut at = task.task.parent_id.as_deref();
        while let Some(id) = at {
            let Some(n) = all.get(id) else { break };
            if path.iter().any(|x| x.task.id == n.task.id) {
                break;
            }
            path.insert(0, n);
            at = n.task.parent_id.as_deref();
        }
        let parent = path.last().copied();
        if let Some(parent) = parent {
            let titles: Vec<&str> = path
                .iter()
                .map(|n| n.task.title.as_str())
                .chain([task.task.title.as_str()])
                .collect();
            let mut place = vec![format!("Part of: {}", titles.join(" › "))];
            let pb = parent.task.brief.trim();
            if !pb.is_empty() {
                let cut = if js_len(pb) > PARENT_BRIEF_MAX {
                    format!("{}…", js_prefix(pb, PARENT_BRIEF_MAX))
                } else {
                    pb.to_owned()
                };
                let quoted: Vec<String> = cut.split('\n').map(|l| format!("> {l}")).collect();
                place.push(format!("Parent's brief:\n\n{}", quoted.join("\n")));
            }
            out.push(format!("## Where this sits\n\n{}", place.join("\n\n")));
        }

        let decided = self.plan_decided(&task.task.id)?;
        let since = self.plan_said_since(&task.task.id)?;
        out.extend(decided::section(&decided, &since));
        let up: Vec<&str> = std::iter::once(id.as_str())
            .chain(path.iter().rev().map(|n| n.task.id.as_str()))
            .collect();
        out.extend(mockup::section(conn, &up)?);

        if self.is_pr_unit(&task.task)? {
            out.push("## Pull request\n\nThis subtask goes out as its own draft PR, which Quoll opens when it passes its check. Its branch holds only this subtask’s work, on top of the subtask it waits for: do not merge other `captain/` branches into it unless you are told to. If you are asked to open the PR yourself, `capi task pr` works for this subtask.".to_owned());
        }

        let deps = deps_in(conn, &scope)?;
        let blockers: Vec<String> = deps
            .iter()
            .filter(|d| d.blocked_id == task.task.id)
            .filter_map(|d| all.get(&d.blocker_id))
            .filter(|n| live(n))
            .map(bullet)
            .collect();
        if !blockers.is_empty() {
            out.push(format!("## Waits on\n\n{}", blockers.join("\n")));
        }
        out.extend(passed_on::early(&deps, &all, &up));
        out.extend(passed_on::section(conn, &task.task.id)?);

        let mut siblings: Vec<&TaskNode> = all
            .values()
            .filter(|n| n.task.parent_id == task.task.parent_id && n.task.id != task.task.id)
            .filter(live)
            .collect();
        siblings.sort_by(|a, b| by_ord(a, b));
        if parent.is_some() && !siblings.is_empty() {
            let lines: Vec<String> = siblings.into_iter().map(bullet).collect();
            out.push(format!(
                "## Sibling tasks (others do these)\n\n{}",
                lines.join("\n")
            ));
        }
        let mut children: Vec<&TaskNode> = all
            .values()
            .filter(|n| n.task.parent_id.as_deref() == Some(task.task.id.as_str()))
            .filter(live)
            .collect();
        children.sort_by(|a, b| by_ord(a, b));
        if !children.is_empty() {
            let lines: Vec<String> = children.into_iter().map(bullet).collect();
            out.push(format!("## Subtasks\n\n{}", lines.join("\n")));
        }

        // Open review comments travel with the task: approving a plan leaves them for its agent.
        let open = comments::list(
            conn,
            &comments::CommentListParams {
                task_id: Some(task.task.id.clone()),
                state: Some(CommentThreadState::Open),
                root_id: None,
            },
        )?;
        let approved = task.task.phase == TaskPhase::Approved;
        let open: Vec<_> = open
            .into_iter()
            .filter(|t| !(approved && t.passed_over()))
            .collect();
        if !open.is_empty() {
            let threads: Vec<String> = open
                .iter()
                .map(|t| {
                    let on = match (&t.code, t.field) {
                        (Some(at), _) => format!("the diff, {at}: `{}`", t.quote),
                        // Its text went when the task was split or merged.
                        (None, CommentField::Node) if !t.quote.is_empty() => {
                            format!("the task (it was on \"{}\")", t.quote)
                        }
                        (None, CommentField::Node) => "the task".to_owned(),
                        (None, CommentField::Mockup) => t.on_mockup(),
                        (None, field) => format!("{field}: \"{}\"", t.quote),
                    };
                    let mut lines = vec![format!("- {} on {on}", t.id)];
                    lines.extend(
                        t.comments
                            .iter()
                            .map(|c| format!("  - {}: {}", c.author, c.body.replace('\n', " "))),
                    );
                    lines.join("\n")
                })
                .collect();
            out.push(format!(
                "## Open comments\n\nAddress each, then `capi comment reply <id> --body \"...\"` and `capi comment resolve <id>`.\n\n{}",
                threads.join("\n")
            ));
        }
        let mut lineage: Vec<&str> = vec![task.task.id.as_str()];
        lineage.extend(path.iter().rev().map(|n| n.task.id.as_str()));
        if let Some(wiki) = crate::domains::wiki::brief_section(conn, &lineage)? {
            out.push(wiki);
        }
        Ok(BriefResult {
            brief: out.join("\n\n"),
        })
    }

    /// The whole history, oldest first. For the daemon's own questions ("did the person say
    /// something to this run?"): a page holds the oldest entries, so on a busy task it ends before
    /// what happened last.
    pub fn task_past(&self, id: &str) -> Result<Vec<HistoryItem>> {
        let all = self.task_history(&HistoryParams {
            id: id.to_owned(),
            limit: Some(i64::MAX - 1),
            cursor: None,
        })?;
        Ok(all.items)
    }

    pub fn task_history(&self, p: &HistoryParams) -> Result<HistoryPage> {
        let id = resolve_id(&self.conn, IdKind::Task, &p.id)?;
        let limit = p.limit.unwrap_or(100);
        let since = match &p.cursor {
            None => 0,
            Some(c) => c
                .parse::<i64>()
                .ok()
                .filter(|n| *n >= 0 && c.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| validation("bad cursor"))?,
        };
        let events = read_events(
            &self.conn,
            &ReadEventsParams {
                since,
                limit: Some(limit + 1),
                actor: None,
                entity: Some("task".into()),
                entity_id: Some(id),
            },
        )?;
        let page_len = usize::try_from(limit).unwrap_or(0).min(events.len());
        let page = &events[..page_len];
        let more = events.len() > page_len;
        Ok(HistoryPage {
            items: page
                .iter()
                .map(|e| HistoryItem {
                    seq: e.seq,
                    ts: e.ts.clone(),
                    actor: e.actor.clone(),
                    kind: e.kind.clone(),
                    text: describe(e),
                })
                .collect(),
            next_cursor: more.then(|| page.last().map_or(since, |e| e.seq).to_string()),
        })
    }
}

/// JS `String(v)` for a JSON value.
fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => "null".into(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                Value::Null => String::new(),
                other => js_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(other) => other.to_string(),
    }
}

/// One line per event for humans and agents; the full payload is in `capi events tail`.
fn describe(e: &Event) -> String {
    let p = &e.payload;
    let get = |k: &str| p.get(k);
    match e.kind.as_str() {
        "task.created" => format!(
            "created \"{}\"",
            js_string(get("task").and_then(|t| t.get("title")))
        ),
        "task.logged" => format!("{}: {}", js_string(get("kind")), js_string(get("text"))),
        "task.updated" | "task.moved" => {
            let empty = serde_json::Map::new();
            let before = get("before").and_then(Value::as_object).unwrap_or(&empty);
            let after = get("after").and_then(Value::as_object).unwrap_or(&empty);
            // Maps sort their keys; list the fields in the task's own order, as TS did.
            let mut fields: Vec<(&String, &Value)> = after.iter().collect();
            fields.sort_by_key(|(k, _)| {
                super::COLUMNS
                    .iter()
                    .position(|c| crate::sql::camel(c) == **k)
                    .unwrap_or(usize::MAX)
            });
            fields
                .into_iter()
                .filter(|(k, _)| *k != "version" && *k != "updatedAt")
                .map(|(k, v)| format!("{k}: {} → {}", short(before.get(k)), short(Some(v))))
                .collect::<Vec<_>>()
                .join("; ")
        }
        "task.deps_changed" => {
            let (does, dep) = [
                ("blocked by", "added"),
                ("waits for the merge of", "waits"),
                ("no longer waits for the merge of", "merged"),
                ("can start on what was handed on by", "handed"),
            ]
            .into_iter()
            .find_map(|(does, key)| Some((does, get(key)?)))
            .map_or(("unblocked by", get("removed")), |(does, d)| {
                (does, Some(d))
            });
            format!("{does} {}", js_string(dep.and_then(|d| d.get("blockerId"))))
        }
        "task.archived" => "archived".into(),
        "task.unarchived" => "unarchived".into(),
        "plan.picked" => {
            let dropped = get("dropped").and_then(Value::as_array).map_or(0, Vec::len);
            format!(
                "picked option \"{}\" ({dropped} other option(s) archived)",
                js_string(get("title"))
            )
        }
        other => other.to_owned(),
    }
}

fn short(v: Option<&Value>) -> String {
    let s = match v {
        Some(Value::String(s)) => s.clone(),
        // JSON.stringify(undefined) is undefined, which String() prints as "undefined".
        None => "undefined".into(),
        Some(other) => other.to_string(),
    };
    if js_len(&s) > 60 {
        format!("{}…", js_prefix(&s, 57))
    } else {
        s
    }
}
