//! What each edit in the task table sends: fields, done-when lines, new tasks and waits. Edits that
//! reshape the tree are in `shape.rs`. One edit can take several calls: the page sends them in
//! order and stops at the first refusal. Every call is an existing `task.*` method on the draft
//! tree: no protocol change.

use serde_json::{Value, json};

use super::super::actions::{Action, action};
use super::super::data::{PlanData, PlanNode};
use super::super::edits::as_draft;
use super::merge::Merge;
use super::rows::{Line, children, join, lines};
use crate::{t, tf};

/// The calls of one edit, and the question to ask first when it destroys something.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub steps: Vec<Action>,
    pub ask: Option<String>,
    /// Waits for the task a `task.create` step makes, sent once its id is known.
    pub wires: Wires,
    /// Set on a merge: its steps are decided again when it is sent (`merge.rs`).
    pub merges: Option<Merge>,
}

impl Edit {
    /// The task it archives, always in its last step. A draft is deleted instead.
    #[must_use]
    pub fn archives(&self) -> Option<&str> {
        let last = self
            .steps
            .last()
            .filter(|a| a.call.method == "task.archive");
        last.and_then(|a| a.call.params["id"].as_str())
    }
}

/// Waits to add around a task that does not exist yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wires {
    /// The new task waits for these.
    pub waits_for: Vec<String>,
    /// These wait for the new task.
    pub waited_by: Vec<String>,
}

impl Wires {
    /// The `task.addDep` calls for the new task `id`.
    #[must_use]
    pub fn calls(&self, id: &str) -> Vec<Action> {
        let ok = t!("依赖已接上", "Waits carried over");
        let mut out: Vec<Action> = self
            .waits_for
            .iter()
            .map(|first| dep("task.addDep", first, id))
            .chain(self.waited_by.iter().map(|w| dep("task.addDep", id, w)))
            .collect();
        for a in &mut out {
            a.ok = ok.into();
        }
        out
    }
}

impl From<Action> for Edit {
    fn from(a: Action) -> Self {
        let ask = a.confirm.then(|| a.label.clone());
        Self {
            steps: vec![a],
            ask,
            wires: Wires::default(),
            merges: None,
        }
    }
}

pub(super) fn update(n: &PlanNode, label: String, ok: String, patch: &Value) -> Action {
    action(
        label,
        ok,
        "task.update",
        json!({"id": n.id, "expectVersion": n.version, "patch": patch}),
    )
}

/// A new title; `None` when blank or unchanged.
#[must_use]
pub fn rename(n: &PlanNode, title: &str) -> Option<Action> {
    let title = title.trim();
    (!title.is_empty() && title != n.title).then(|| {
        update(
            n,
            t!("改标题", "Rename").into(),
            t!("标题已改", "Renamed").into(),
            &json!({"title": title}),
        )
    })
}

/// Size S/M/L, or `None` to clear it.
#[must_use]
pub fn size(n: &PlanNode, size: Option<&str>) -> Action {
    update(
        n,
        tf!("改「{}」的大小", "Change size of “{}”", n.title),
        tf!(
            "大小 → {}",
            "size → {}",
            size.unwrap_or(t!("未定", "unset"))
        ),
        &json!({"size": size}),
    )
}

/// The next size a click on the cell sets: S → M → L → unset → S.
#[must_use]
pub fn next_size(now: Option<&str>) -> Option<&'static str> {
    match now {
        None => Some("S"),
        Some("S") => Some("M"),
        Some("M") => Some("L"),
        Some(_) => None,
    }
}

/// A finished task is not checked again: said here, since the tree goes on showing it as done
/// (exploratory test 12/23).
pub(super) fn acceptance(n: &PlanNode, new: &[Line]) -> Action {
    let ok = if n.intent == "done" {
        t!(
            "验收条已改，但它已经做完，不会再检查；要重做就在侧栏右键「重新打开」",
            "Acceptance criteria changed, but this task is done and won't be checked again; to redo it, right-click it in the sidebar and pick “Reopen”"
        )
    } else {
        t!("验收条已改", "Acceptance criteria changed")
    };
    update(
        n,
        tf!(
            "改「{}」的验收条",
            "Change acceptance criteria of “{}”",
            n.title
        ),
        ok.into(),
        &json!({"acceptance": join(new)}),
    )
}

/// Line `i` says `text` now; a blank text removes the line.
#[must_use]
pub fn edit_line(n: &PlanNode, i: usize, text: &str) -> Option<Action> {
    let mut all = lines(&n.acceptance);
    let text = text.trim();
    let line = all.get_mut(i)?;
    if line.text == text {
        return None;
    }
    if text.is_empty() {
        all.remove(i);
    } else {
        text.clone_into(&mut line.text);
    }
    Some(acceptance(n, &all))
}

/// A new last line, written like the lines already there (`- ` when there are none).
#[must_use]
pub fn add_line(n: &PlanNode, text: &str) -> Option<Action> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut all = lines(&n.acceptance);
    let prefix = all
        .last()
        .map_or_else(|| "- ".to_owned(), |l| l.prefix.clone());
    all.push(Line {
        prefix,
        text: text.to_owned(),
    });
    Some(acceptance(n, &all))
}

/// The live sibling right after `n`, if any.
pub(super) fn next_sibling<'a>(d: &'a PlanData, n: &PlanNode) -> Option<&'a PlanNode> {
    let kids = children(d, n.parent_id.as_deref()?);
    let i = kids.iter().position(|k| k.id == n.id)?;
    kids.get(i + 1).copied()
}

pub(super) fn create(
    parent: &str,
    before: Option<&PlanNode>,
    fields: &Value,
    title: &str,
) -> Action {
    let mut params = json!({"title": title, "parentId": parent});
    if let (Some(b), Some(p)) = (before, params.as_object_mut()) {
        p.insert("before".into(), json!(b.id));
    }
    if let (Some(f), Some(p)) = (fields.as_object(), params.as_object_mut()) {
        p.extend(f.clone());
    }
    action(
        tf!("加任务「{title}」", "Add task “{title}”"),
        tf!("已加「{title}」", "Added “{title}”"),
        "task.create",
        params,
    )
}

/// A new draft sibling right after `n`.
#[must_use]
pub fn add_after(d: &PlanData, n: &PlanNode, title: &str) -> Option<Action> {
    let title = title.trim();
    let parent = d.node(n.parent_id.as_deref()?)?;
    (!title.is_empty()).then(|| {
        as_draft(
            create(&parent.id, next_sibling(d, n), &json!({}), title),
            parent,
        )
    })
}

/// A new draft task at the end of the root's children.
#[must_use]
pub fn add_top(d: &PlanData, title: &str) -> Option<Action> {
    let title = title.trim();
    let root = d.root()?;
    (!title.is_empty()).then(|| as_draft(create(&root.id, None, &json!({}), title), root))
}

pub(super) fn dep(method: &'static str, first: &str, waiting: &str) -> Action {
    let (label, ok) = if method == "task.addDep" {
        (t!("加依赖", "Add wait"), t!("依赖已加", "Wait added"))
    } else {
        (
            t!("去掉依赖", "Remove wait"),
            t!("依赖已去掉", "Wait removed"),
        )
    };
    action(
        label,
        ok,
        method,
        json!({"blockerId": first, "blockedId": waiting}),
    )
}

/// `waiting` waits for `first` (dragging a row onto the one it should wait for).
pub fn wait_for(d: &PlanData, waiting: &PlanNode, first: &PlanNode) -> Result<Action, String> {
    if waiting.id == first.id {
        return Err(t!("任务不能等它自己", "A task can't wait for itself").into());
    }
    if d.deps
        .iter()
        .any(|x| x.blocker_id == first.id && x.blocked_id == waiting.id)
    {
        return Err(tf!(
            "「{}」已经在等「{}」了",
            "“{}” already waits for “{}”",
            waiting.title,
            first.title
        ));
    }
    let mut a = dep("task.addDep", &first.id, &waiting.id);
    a.ok = tf!(
        "「{}」现在等「{}」做完",
        "“{}” now waits for “{}”",
        waiting.title,
        first.title
    );
    Ok(a)
}

/// `waiting` stops waiting for `first`.
#[must_use]
pub fn stop_waiting(waiting: &str, first: &str) -> Action {
    dep("task.removeDep", first, waiting)
}

#[cfg(test)]
#[path = "ops_tests.rs"]
pub(in crate::views::plan::table) mod tests;
