//! Plan prose and the generated PLAN.md (§5.2, design/DECISIONS.md §3).

pub(crate) mod decided;
pub(crate) mod mockup;
mod opening;
mod parts;
mod persons_words;
mod said_since;

pub use mockup::{MOCKUP_HEADING, MockupPage, PlanMockup, SetMockupParams};
pub use opening::{PlanOpening, PlanPicture};
pub use parts::{
    PlanAlternative, PlanDecision, PlanDetails, PlanParts, PlanRisk, PlanSnippet, SetPartsParams,
};
pub use said_since::TYPED_MARK;

use std::collections::HashMap;

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::domains::tasks::{TaskTreeParams, load_task};
use crate::error::{ErrorExt, OrInternal, conflict, internal, not_found};
use crate::model::{
    CommentField, Plan, PlanSection, TaskDep, TaskIntent, TaskNode, TaskPhase, TaskVerify,
};
use crate::sql::{execute, object, query_one, resolve_id};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

/// A task's plan prose, with when its plan was approved: taken from the event that turned the
/// task approved, so approval keeps one record instead of two that could disagree.
pub(crate) fn find_plan(conn: &Connection, task_id: &str) -> Result<Option<Plan>> {
    let Some((prose, version, parts, mockup)) = query_one(
        conn,
        "SELECT prose, version, parts, mockup FROM plans WHERE task_id = ?1",
        &[&task_id],
        |r| {
            Ok((
                r.get::<_, String>(0).or_internal()?,
                r.get::<_, i64>(1).or_internal()?,
                r.get::<_, Option<String>>(2).or_internal()?,
                r.get::<_, Option<String>>(3).or_internal()?,
            ))
        },
    )?
    else {
        return Ok(None);
    };
    let approved = query_one(
        conn,
        "SELECT ts, actor FROM events
         WHERE entity = 'task' AND entity_id = ?1 AND type = 'task.updated'
           AND json_extract(payload, '$.after.phase') = 'approved'
         ORDER BY seq DESC LIMIT 1",
        &[&task_id],
        |r| {
            Ok((
                r.get::<_, String>(0).or_internal()?,
                r.get::<_, String>(1).or_internal()?,
            ))
        },
    )?;
    let (approved_at, approved_by) = approved.map_or((None, None), |(a, b)| (Some(a), Some(b)));
    Ok(Some(Plan {
        root_task_id: task_id.to_owned(),
        prose,
        parts: parts
            .map(|p| serde_json::from_str(&p).or_internal())
            .transpose()?,
        mockup: mockup
            .map(|m| serde_json::from_str(&m).or_internal())
            .transpose()?,
        version,
        approved_at,
        approved_by,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetProseParams {
    pub id: String,
    pub prose: String,
    pub expect_version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanResult {
    pub plan: Plan,
}

/// `plan.get`: the prose, PLAN.md and where each field sits in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanView {
    pub plan: Option<Plan>,
    pub markdown: String,
    pub sections: Vec<PlanSection>,
}

/// `text.replace(/\n+$/, '')`.
fn trim_newlines(s: &str) -> &str {
    s.trim_end_matches('\n')
}

/// PLAN.md: the prose as written, then the task tree rendered from the tasks themselves. Never
/// hand-edited, so it is regenerated on every read. Deterministic. Field text is copied verbatim
/// and its position reported in `sections`, so a selection maps back to the field a comment
/// anchors to. Plan-time information only (size, model, effort, batch, critical path, deps).
#[must_use]
#[allow(clippy::too_many_lines, clippy::items_after_statements)]
pub fn plan_markdown(
    root: &TaskNode,
    nodes: &[TaskNode],
    deps: &[TaskDep],
    prose: &str,
) -> (String, Vec<PlanSection>) {
    struct Out {
        lines: Vec<String>,
        sections: Vec<PlanSection>,
    }
    impl Out {
        /// Append field text verbatim, recording where it starts.
        fn field(&mut self, n: &TaskNode, f: CommentField, text: &str, lead: &str) {
            self.sections.push(PlanSection {
                task_id: n.task.id.clone(),
                field: f,
                line: self.lines.len(),
                col: crate::json::js_len(lead),
            });
            let mut parts = text.split('\n');
            let first = parts.next().unwrap_or("");
            self.lines.push(format!("{lead}{first}"));
            self.lines.extend(parts.map(str::to_owned));
        }
        fn push(&mut self, items: &[&str]) {
            self.lines.extend(items.iter().map(|s| (*s).to_owned()));
        }
    }
    let by_id: HashMap<&str, &TaskNode> = nodes.iter().map(|n| (n.task.id.as_str(), n)).collect();
    let mut kids: HashMap<&str, Vec<&TaskNode>> = HashMap::new();
    for n in nodes {
        let Some(p) = n.task.parent_id.as_deref() else {
            continue;
        };
        // A cancelled one is no part of the plan any more: a leader can drop an empty part of its
        // draft no other way, and the app counts and numbers without it too.
        let dropped = n.task.archived_at.is_some() || n.task.intent == TaskIntent::Cancelled;
        if n.task.id == root.task.id || dropped {
            continue;
        }
        kids.entry(p).or_default().push(n);
    }
    for list in kids.values_mut() {
        list.sort_by(|a, b| {
            a.task
                .ord
                .total_cmp(&b.task.ord)
                .then_with(|| a.task.id.cmp(&b.task.id))
        });
    }
    let mut o = Out {
        lines: Vec::new(),
        sections: Vec::new(),
    };
    o.field(root, CommentField::Title, &root.task.title, "# ");
    if !root.task.brief.trim().is_empty() {
        o.push(&[""]);
        o.field(
            root,
            CommentField::Brief,
            trim_newlines(&root.task.brief),
            "",
        );
    }
    if !root.task.acceptance.trim().is_empty() {
        o.push(&["", "**Done when**", ""]);
        o.field(
            root,
            CommentField::Acceptance,
            trim_newlines(&root.task.acceptance),
            "",
        );
    }
    o.push(&["", "## Plan", ""]);
    if prose.trim().is_empty() {
        o.push(&["_No plan prose yet._"]);
    } else {
        o.sections.push(PlanSection {
            task_id: root.task.id.clone(),
            field: CommentField::PlanProse,
            line: o.lines.len(),
            col: 0,
        });
        o.lines
            .extend(trim_newlines(prose).split('\n').map(str::to_owned));
    }

    let top = kids.get(root.task.id.as_str()).cloned().unwrap_or_default();
    if top.is_empty() {
        return (format!("{}\n", o.lines.join("\n")), o.sections);
    }
    // Before the tasks: the desktop's plan page shows those as a table and drops what follows here.
    if root.task.pr_per_subtask == Some(true) {
        let parts = top.iter().any(|n| n.task.pr_per_subtask == Some(true));
        let line = if parts {
            "_One draft PR per task below; in a part marked “a PR per task”, one for each task inside it instead. Each is based on the task it comes after, or on the default branch. The plan as a whole opens no PR._"
        } else {
            "_One draft PR per task below, each based on the task it comes after, or on the default branch. The plan as a whole opens no PR._"
        };
        o.push(&["", "## Pull requests", "", line]);
    }
    o.push(&["", "## Tasks"]);

    fn walk(
        o: &mut Out,
        n: &TaskNode,
        number: &str,
        depth: usize,
        kids: &HashMap<&str, Vec<&TaskNode>>,
        deps: &[TaskDep],
        by_id: &HashMap<&str, &TaskNode>,
    ) {
        o.push(&[""]);
        // Headings stop at h6; deeper tasks keep their number, which still shows the nesting.
        let lead = format!("{} {number} ", "#".repeat((depth + 2).min(6)));
        o.field(n, CommentField::Title, &n.task.title, &lead);
        let mut facts: Vec<String> = [
            n.task.size.map(|s| format!("size {s}")),
            n.task.model.as_ref().map(|m| format!("model {m}")),
            n.task.effort.as_ref().map(|e| format!("effort {e}")),
            n.wave.map(|w| format!("batch {}", w + 1)),
            n.on_critical_path.then(|| "critical path".to_owned()),
            n.task.is_option.then(|| "option".to_owned()),
            (n.task.phase == TaskPhase::Draft).then(|| "draft".to_owned()),
            (n.task.pr_per_subtask == Some(true)).then(|| "a PR per task".to_owned()),
            (n.task.verify == Some(TaskVerify::Own)).then(|| "checked by itself".to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let after: Vec<&str> = deps
            .iter()
            .filter(|d| d.blocked_id == n.task.id)
            .filter_map(|d| match by_id.get(d.blocker_id.as_str()) {
                Some(b) if b.task.intent == TaskIntent::Cancelled => None,
                Some(b) => Some(b.task.title.as_str()),
                None => Some(d.blocker_id.as_str()),
            })
            .collect();
        if !after.is_empty() {
            facts.push(format!("after: {}", after.join(", ")));
        }
        if !facts.is_empty() {
            o.lines.push(String::new());
            o.lines.push(format!("_{}_", facts.join(" · ")));
        }
        if !n.task.brief.trim().is_empty() {
            o.push(&[""]);
            o.field(n, CommentField::Brief, trim_newlines(&n.task.brief), "");
        }
        if !n.task.acceptance.trim().is_empty() {
            o.push(&["", "**Done when**", ""]);
            o.field(
                n,
                CommentField::Acceptance,
                trim_newlines(&n.task.acceptance),
                "",
            );
        }
        for (i, c) in kids
            .get(n.task.id.as_str())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            walk(
                o,
                c,
                &format!("{number}.{}", i + 1),
                depth + 1,
                kids,
                deps,
                by_id,
            );
        }
    }
    for (i, n) in top.into_iter().enumerate() {
        walk(&mut o, n, &(i + 1).to_string(), 1, &kids, deps, &by_id);
    }
    (format!("{}\n", o.lines.join("\n")), o.sections)
}

/// What a write changes of a plan; the rest stays.
enum Change<'a> {
    Text(&'a str, Option<&'a PlanParts>),
    Mockup(&'a PlanMockup),
}

/// Every way to write a plan: CAS on the plan's own version, and one event that replays to the row.
fn write_plan(
    tx: &mut Tx<'_>,
    id: &str,
    expect_version: i64,
    change: &Change<'_>,
) -> Result<PlanResult> {
    let task = load_task(tx.conn, &resolve_id(tx.conn, IdKind::Task, id)?)?;
    let old = find_plan(tx.conn, &task.id)?;
    let version = old.as_ref().map_or(0, |x| x.version);
    if version != expect_version {
        return Err(conflict(format!(
            "plan of {} is at version {version}, not {expect_version}",
            task.id
        ))
        .hint("read it again (capi plan show --json) and retry")
        .data(json!({ "currentVersion": version })));
    }
    let next = version + 1;
    let now = tx.now().to_owned();
    let old = old.as_ref();
    let old_mockup = old.and_then(|o| o.mockup.as_ref());
    let (prose, parts, mockup) = match change {
        Change::Text(prose, parts) => (*prose, *parts, old_mockup),
        Change::Mockup(m) => (
            old.map_or("", |o| o.prose.as_str()),
            old.and_then(|o| o.parts.as_ref()),
            Some(*m),
        ),
    };
    let mut payload = json!({ "prose": prose, "version": next, "updatedAt": now });
    // Stored as text in the event too, so replay writes back the very same column.
    let parts = parts.map(serde_json::to_string).transpose().or_internal()?;
    if let (Some(parts), Some(p)) = (&parts, payload.as_object_mut()) {
        p.insert("parts".into(), json!(parts));
    }
    let mockup = mockup
        .map(serde_json::to_string)
        .transpose()
        .or_internal()?;
    if let (Some(mockup), Some(p)) = (&mockup, payload.as_object_mut()) {
        p.insert("mockup".into(), json!(mockup));
    }
    execute(
        tx.conn,
        "INSERT INTO plans (task_id, prose, version, updated_at, parts, mockup)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(task_id) DO UPDATE SET prose = excluded.prose, version = excluded.version,
           updated_at = excluded.updated_at, parts = excluded.parts, mockup = excluded.mockup",
        &[&task.id, &prose, &next, &now, &parts, &mockup],
    )?;
    let plan = find_plan(tx.conn, &task.id)?
        .ok_or_else(|| internal("plan vanished in its own transaction"))?;
    tx.emit("plan.prose_set", "task", &task.id, object(payload))?;
    Ok(PlanResult { plan })
}

impl Core {
    /// Write a task's plan prose (CAS on the plan's own version, 0 before the first write). The
    /// task half of PLAN.md is the tree, so this never touches tasks.
    pub fn plan_set_prose(
        &mut self,
        ctx: &Ctx,
        p: &SetProseParams,
    ) -> Result<CommandOutput<PlanResult>> {
        self.command("plan.setProse", ctx, p, |tx| {
            write_plan(tx, &p.id, p.expect_version, &Change::Text(&p.prose, None))
        })
    }

    /// Write a task's plan in parts (protocol 1.44). The prose is made from them, so PLAN.md, the
    /// comments on it and readers that know only prose see the same words.
    pub fn plan_set_parts(
        &mut self,
        ctx: &Ctx,
        p: &SetPartsParams,
    ) -> Result<CommandOutput<PlanResult>> {
        self.command("plan.setParts", ctx, p, |tx| {
            let parts = p.parts.tidied();
            parts.check()?;
            let prose = parts.prose();
            write_plan(
                tx,
                &p.id,
                p.expect_version,
                &Change::Text(&prose, Some(&parts)),
            )
        })
    }

    pub fn plan_get(&self, r: &str) -> Result<PlanView> {
        let id = resolve_id(&self.conn, IdKind::Task, r)?;
        let tree = self.task_tree(&TaskTreeParams {
            root_id: Some(id.clone()),
            depth: None,
            include_archived: None,
        })?;
        let root = tree
            .nodes
            .iter()
            .find(|n| n.task.id == id)
            .ok_or_else(|| not_found(format!("no task {r}")))?;
        let plan = find_plan(&self.conn, &id)?;
        let prose = plan.as_ref().map_or("", |p| p.prose.as_str());
        let (markdown, sections) = plan_markdown(root, &tree.nodes, &tree.deps, prose);
        Ok(PlanView {
            plan,
            markdown,
            sections,
        })
    }
}
