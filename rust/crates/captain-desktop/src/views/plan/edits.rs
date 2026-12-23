//! Plan tree edits from the node menu and drag (TUI `tree/edit.rs`): model, effort, split, delete,
//! move. Pure, like [`super::actions`].

use serde_json::json;

use super::actions::{Action, action};
use super::data::{PlanData, PlanNode};
use crate::{t, tf};

/// Which plan-time field a tree node menu changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Model,
    Effort,
}

/// Set (or with `None`, clear back to the default) a node's model or effort.
#[must_use]
pub fn set(n: &PlanNode, what: Setting, value: Option<&str>) -> Action {
    let (key, name) = match what {
        Setting::Model => ("model", t!("模型", "model")),
        Setting::Effort => ("effort", "effort"),
    };
    action(
        tf!("改「{}」的{name}", "Change {name} of “{}”", n.title),
        format!("{name} → {}", value.unwrap_or(t!("默认", "default"))),
        "task.update",
        json!({"id": n.id, "expectVersion": n.version, "patch": {key: value}}),
    )
}

/// "拆分": a new draft child under `n`.
#[must_use]
pub fn split(n: &PlanNode, title: &str) -> Option<Action> {
    let title = title.trim();
    (!title.is_empty())
        .then(|| {
            action(
                tf!("在「{}」下加子任务", "Add a subtask under “{}”", n.title),
                t!("子任务已加", "Subtask added"),
                "task.create",
                json!({"title": title, "parentId": n.id}),
            )
        })
        .map(|a| as_draft(a, n))
}

/// A task that is only a title waits for the person, also under a plan already approved: there it
/// joined the running tree, and Enter in the add box started an agent on it at once (P7, 12/22).
#[must_use]
pub(super) fn as_draft(mut a: Action, parent: &PlanNode) -> Action {
    if parent.phase != "draft"
        && let Some(p) = a.call.params.as_object_mut()
    {
        p.insert("phase".into(), json!("draft"));
        a.ok.push_str(t!(
            "，还是草稿：右键「编辑说明、完成条件」写好，再右键「批准并开始」",
            " as a draft: right-click “Edit brief, done-when” to fill it in, then “Approve and start”"
        ));
    }
    a
}

/// What to ask before `delete`: everything that goes with the task, and whether it can come back.
#[must_use]
pub fn delete_question(d: &PlanData, n: &PlanNode) -> String {
    let kids = d
        .live()
        .filter(|x| x.id != n.id && under(d, &x.id, &n.id))
        .count();
    let what = if kids == 0 {
        tf!("「{}」", "“{}”", n.title)
    } else {
        tf!(
            "「{}」和它下面的 {kids} 个子任务",
            "“{}” and the {kids} tasks under it",
            n.title
        )
    };
    let evals = d
        .nodes
        .iter()
        .any(|x| under(d, &x.id, &n.id) && d.has_eval(&x.id));
    if n.phase == "draft" && evals {
        tf!(
            "确定要删除{what}吗？评测结果也会一起删掉，不能恢复。",
            "Delete {what}? The eval results go with it. This cannot be undone."
        )
    } else if n.phase == "draft" {
        tf!(
            "确定要删除{what}吗？不能恢复。",
            "Delete {what}? This cannot be undone."
        )
    } else {
        tf!(
            "确定要归档{what}吗？正在进行的运行会被停掉，以后能从归档页恢复。",
            "Archive {what}? Running runs are stopped; you can restore it from the Archive page."
        )
    }
}

/// Whether `n` is a draft on its own: its parent's plan is approved already, so no review bar will
/// ask about it and it is approved from its row.
#[must_use]
pub fn starts_alone(d: &PlanData, n: &PlanNode) -> bool {
    n.phase == "draft"
        && n.parent_id
            .as_deref()
            .and_then(|p| d.node(p))
            .is_some_and(|p| p.phase != "draft")
}

/// "删除" a plan node: a draft has never run, so it goes; anything else is archived (kept, with
/// its runs stopped), as the TUI does. Always asks again first.
#[must_use]
pub fn delete(n: &PlanNode) -> Action {
    let mut a = if n.phase == "draft" {
        action(
            tf!("删除「{}」", "Delete “{}”", n.title),
            t!("已删除", "Deleted"),
            "task.delete",
            json!({"id": n.id}),
        )
    } else {
        action(
            tf!("归档「{}」", "Archive “{}”", n.title),
            t!("已归档", "Archived"),
            "task.archive",
            json!({"id": n.id, "stopRuns": true}),
        )
    };
    a.confirm = true;
    a
}

/// Dragging `moving` onto `onto` makes it `onto`'s child. `Err` says why not in words.
pub fn reparent(d: &PlanData, moving: &PlanNode, onto: &PlanNode) -> Result<Action, String> {
    if moving.id == onto.id || under(d, &onto.id, &moving.id) {
        return Err(tf!(
            "不能把「{}」移到它自己下面",
            "Can't move “{}” under itself",
            moving.title
        ));
    }
    if moving.parent_id.as_deref() == Some(onto.id.as_str()) {
        return Err(tf!(
            "「{}」已经在「{}」下面了",
            "“{}” is already under “{}”",
            moving.title,
            onto.title
        ));
    }
    if moving.parent_id.is_none() {
        return Err(t!("根任务不能移动", "The root task can't move").into());
    }
    Ok(action(
        t!("移动", "Move"),
        tf!(
            "已把「{}」移到「{}」下面",
            "Moved “{}” under “{}”",
            moving.title,
            onto.title
        ),
        "task.move",
        json!({"id": moving.id, "expectVersion": moving.version, "newParentId": onto.id}),
    ))
}

/// True when `id` is `ancestor` or below it.
fn under(d: &PlanData, id: &str, ancestor: &str) -> bool {
    let mut cur = Some(id);
    while let Some(c) = cur {
        if c == ancestor {
            return true;
        }
        cur = d.node(c).and_then(|n| n.parent_id.as_deref());
    }
    false
}

#[cfg(test)]
#[path = "edits_tests.rs"]
mod tests;
