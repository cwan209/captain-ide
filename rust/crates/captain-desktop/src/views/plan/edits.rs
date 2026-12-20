//! Plan tree edits from the node menu and drag (TUI `tree/edit.rs`): model, effort, split, delete,
//! move. Pure, like [`super::actions`].

use serde_json::json;

use super::actions::{Action, action};
use super::data::{PlanData, PlanNode};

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
        Setting::Model => ("model", "模型"),
        Setting::Effort => ("effort", "effort"),
    };
    action(
        format!("改「{}」的{name}", n.title),
        format!("{name} → {}", value.unwrap_or("默认")),
        "task.update",
        json!({"id": n.id, "expectVersion": n.version, "patch": {key: value}}),
    )
}

/// "拆分": a new draft child under `n`.
#[must_use]
pub fn split(n: &PlanNode, title: &str) -> Option<Action> {
    let title = title.trim();
    (!title.is_empty()).then(|| {
        action(
            format!("在「{}」下加子任务", n.title),
            "子任务已加",
            "task.create",
            json!({"title": title, "parentId": n.id}),
        )
    })
}

/// "删除" a plan node: a draft has never run, so it goes; anything else is archived (kept, with
/// its runs stopped), as the TUI does. Always asks again first.
#[must_use]
pub fn delete(n: &PlanNode) -> Action {
    let mut a = if n.phase == "draft" {
        action(
            format!("删除「{}」", n.title),
            "已删除",
            "task.delete",
            json!({"id": n.id}),
        )
    } else {
        action(
            format!("归档「{}」", n.title),
            "已归档",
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
        return Err(format!("不能把「{}」移到它自己下面", moving.title));
    }
    if moving.parent_id.as_deref() == Some(onto.id.as_str()) {
        return Err(format!(
            "「{}」已经在「{}」下面了",
            moving.title, onto.title
        ));
    }
    if moving.parent_id.is_none() {
        return Err("根任务不能移动".into());
    }
    Ok(action(
        "移动",
        format!("已把「{}」移到「{}」下面", moving.title, onto.title),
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
