//! Edits that reshape the table: split a task in two, merge two, move up/down, in/out a level.
//! Same rules as `ops.rs`: existing `task.*` calls only, sent in order.

use serde_json::json;

use super::super::actions::{Action, action};
use super::super::data::{PlanData, PlanNode};
use super::super::edits::delete;
use super::links::stuck;
use super::merge::Merge;
use super::ops::{Edit, Wires, acceptance, create, dep, next_sibling, update};
use super::rows::{children, join, lines};
use crate::{t, tf};

/// Split `n` before done-when line `at`: that line and the ones after it go to a new task right
/// after `n`, which keeps its size, model and effort. Its brief only points back at `n`: a copy of
/// `n`'s whole brief told the agent to do `n`'s work too (Mac mini 12/21). It waits for what `n`
/// waits for, and what waited for `n` waits for it too (sent once the new id is known).
pub fn split(d: &PlanData, n: &PlanNode, at: usize) -> Result<Edit, String> {
    let all = lines(&n.acceptance);
    let parent = n.parent_id.as_deref().ok_or_else(|| {
        t!("根任务不能拆成两个", "The root task can't be split in two").to_owned()
    })?;
    if at == 0 || at >= all.len() {
        return Err(t!(
            "拆分要两边都留至少一条验收条",
            "A split needs at least one acceptance criterion on each side"
        )
        .into());
    }
    let brief = tf!(
        "从「{}」拆出来：只做这里列的验收条。",
        "Split from \"{}\": do only the done-when lines listed here.",
        n.title
    );
    let mut fields = json!({"brief": brief, "acceptance": join(&all[at..])});
    for (key, v) in [
        ("size", &n.size),
        ("model", &n.model),
        ("effort", &n.effort),
    ] {
        if let (Some(v), Some(f)) = (v, fields.as_object_mut()) {
            f.insert(key.into(), json!(v));
        }
    }
    let title = tf!("{}（二）", "{} (2)", n.title);
    let mut add = create(parent, next_sibling(d, n), &fields, &title);
    add.ok = tf!("已拆成两个任务", "Split into two tasks");
    let mut keep = acceptance(n, &all[..at]);
    keep.ok.clone_from(&add.ok);
    Ok(Edit {
        steps: vec![add, keep],
        ask: None,
        wires: Wires {
            waits_for: d
                .deps
                .iter()
                .filter(|x| x.blocked_id == n.id)
                .map(|x| x.blocker_id.clone())
                .collect(),
            waited_by: d
                .deps
                .iter()
                .filter(|x| x.blocker_id == n.id)
                .map(|x| x.blocked_id.clone())
                .collect(),
        },
        merges: None,
    })
}

/// Fold `gone` into `keep`: its done-when lines and brief are appended, its children and waits
/// move over, then it is deleted (a draft) or archived. Both must be siblings.
pub fn merge(d: &PlanData, keep: &PlanNode, gone: &PlanNode) -> Result<Edit, String> {
    if keep.id == gone.id || keep.parent_id != gone.parent_id || keep.parent_id.is_none() {
        return Err(t!(
            "只能合并同一层的两个任务",
            "Only two tasks at the same level can merge"
        )
        .into());
    }
    // Nobody goes back to a finished task: the plan ended as done with this work never started
    // (exploratory test 12/23).
    if matches!(keep.intent.as_str(), "done" | "verify") && gone.intent != "done" {
        return Err(tf!(
            "「{}」已经做完或正在验收，把「{}」并进去就没人做了",
            "“{}” is done or being verified, so nobody would do “{}” once merged into it",
            keep.title,
            gone.title
        ));
    }
    // Before the first step: refused at the waits, it had already copied the done-when lines, and
    // merging again stopped at the same place (exploratory test 12/23).
    if merged_circle(d, keep, gone) {
        return Err(tf!(
            "「{}」和「{}」之间还有要按顺序做的任务，并了会互相等，谁也开始不了",
            "Other tasks have to run between “{}” and “{}”; merged, they would wait for each other and none could start",
            keep.title,
            gone.title
        ));
    }
    let mut all = lines(&keep.acceptance);
    // A line both have is one check; it also lets a merge that stopped halfway run again.
    for l in lines(&gone.acceptance) {
        if !all.iter().any(|k| k.text == l.text) {
            all.push(l);
        }
    }
    let mut patch = json!({"acceptance": join(&all)});
    let brief = gone.brief.trim();
    if !brief.is_empty() && !keep.brief.contains(brief) {
        patch["brief"] = json!(format!("{}\n\n{brief}", keep.brief.trim_end()));
    }
    let ok = tf!(
        "已把「{}」并进「{}」",
        "Merged “{}” into “{}”",
        gone.title,
        keep.title
    );
    let mut steps = vec![update(keep, t!("合并", "Merge").into(), ok.clone(), &patch)];
    for c in children(d, &gone.id) {
        steps.push(move_to(c, &keep.id, None));
    }
    for x in &d.deps {
        let (first, waiting) = if x.blocked_id == gone.id {
            (x.blocker_id.as_str(), keep.id.as_str())
        } else if x.blocker_id == gone.id {
            (keep.id.as_str(), x.blocked_id.as_str())
        } else {
            continue;
        };
        let there = d
            .deps
            .iter()
            .any(|x| x.blocker_id == first && x.blocked_id == waiting);
        if first != waiting && !there {
            steps.push(dep("task.addDep", first, waiting));
        }
    }
    let mut last = delete(gone);
    last.call.confirmed = true;
    last.ok.clone_from(&ok);
    steps.push(last);
    for s in &mut steps {
        s.ok.clone_from(&ok);
    }
    Ok(Edit {
        steps,
        ask: Some(merge_question(d, keep, gone)),
        wires: Wires::default(),
        merges: Some(Merge {
            keep: keep.id.clone(),
            gone: gone.id.clone(),
        }),
    })
}

/// Whether folding `gone` into `keep` leaves tasks waiting for each other.
fn merged_circle(d: &PlanData, keep: &PlanNode, gone: &PlanNode) -> bool {
    let into = |id: &mut String| {
        if *id == gone.id {
            id.clone_from(&keep.id);
        }
    };
    let (mut nodes, mut deps) = (d.nodes.clone(), d.deps.clone());
    nodes.retain(|n| n.id != gone.id);
    for n in &mut nodes {
        n.parent_id.as_mut().map(into);
    }
    for x in &mut deps {
        into(&mut x.blocker_id);
        into(&mut x.blocked_id);
    }
    deps.retain(|x| x.blocker_id != x.blocked_id);
    let before = stuck(&d.nodes, &d.deps);
    stuck(&nodes, &deps).iter().any(|id| !before.contains(id))
}

/// Says what becomes of `gone`: `delete` archives what was approved, and a deleted task takes its
/// eval results with it (P68, 12/22).
fn merge_question(d: &PlanData, keep: &PlanNode, gone: &PlanNode) -> String {
    let (gone_title, keep) = (&gone.title, &keep.title);
    if gone.phase != "draft" {
        tf!(
            "把「{gone_title}」并进「{keep}」？「{gone_title}」会被归档，正在进行的运行会被停掉，以后能从归档页恢复。",
            "Merge “{gone_title}” into “{keep}”? “{gone_title}” will be archived and its running runs stopped; you can restore it from the Archive page."
        )
    } else if d.has_eval(&gone.id) {
        tf!(
            "把「{gone_title}」并进「{keep}」？「{gone_title}」会被删除，它的评测结果也会一起删掉，不能恢复。",
            "Merge “{gone_title}” into “{keep}”? “{gone_title}” will be deleted, and its eval results with it. This cannot be undone."
        )
    } else {
        tf!(
            "把「{gone_title}」并进「{keep}」？「{gone_title}」会被删除",
            "Merge “{gone_title}” into “{keep}”? “{gone_title}” will be deleted"
        )
    }
}

fn move_to(n: &PlanNode, parent: &str, before: Option<&PlanNode>) -> Action {
    let mut params = json!({"id": n.id, "expectVersion": n.version, "newParentId": parent});
    if let Some(b) = before {
        params["before"] = json!(b.id);
    }
    action(
        t!("移动", "Move"),
        tf!("已移动「{}」", "Moved “{}”", n.title),
        "task.move",
        params,
    )
}

/// One place up or down among its siblings.
pub fn shift(d: &PlanData, n: &PlanNode, up: bool) -> Result<Action, String> {
    let parent = n.parent_id.as_deref().ok_or_else(no_root_move)?;
    let kids = children(d, parent);
    let i = kids
        .iter()
        .position(|k| k.id == n.id)
        .ok_or_else(no_root_move)?;
    let edge = || -> String {
        if up {
            t!("已经在最上面了", "Already at the top").into()
        } else {
            t!("已经在最下面了", "Already at the bottom").into()
        }
    };
    let before = if up {
        Some(
            *kids
                .get(i.checked_sub(1).ok_or_else(edge)?)
                .ok_or_else(edge)?,
        )
    } else {
        kids.get(i + 1).ok_or_else(edge)?;
        kids.get(i + 2).copied()
    };
    Ok(move_to(n, parent, before))
}

/// Make `n` the last child of the sibling above it.
pub fn indent(d: &PlanData, n: &PlanNode) -> Result<Action, String> {
    let parent = n.parent_id.as_deref().ok_or_else(no_root_move)?;
    let kids = children(d, parent);
    let i = kids
        .iter()
        .position(|k| k.id == n.id)
        .ok_or_else(no_root_move)?;
    let above = i
        .checked_sub(1)
        .and_then(|j| kids.get(j))
        .ok_or_else(|| t!("上面没有任务可以放进去", "No task above to go under").to_owned())?;
    Ok(move_to(n, &above.id, None))
}

/// Take `n` out of its parent: it goes right after the parent, one level up.
pub fn outdent(d: &PlanData, n: &PlanNode) -> Result<Action, String> {
    let parent = n
        .parent_id
        .as_deref()
        .and_then(|p| d.node(p))
        .ok_or_else(no_root_move)?;
    let Some(grand) = parent.parent_id.as_deref() else {
        return Err(t!("已经在最上一层了", "Already at the top level").into());
    };
    Ok(move_to(n, grand, next_sibling(d, parent)))
}

/// Dropping row `moving` on row `target` puts it in `target`'s place and level: a row that comes
/// from above goes below it. Always above, a row dropped on the next one stayed where it was, and
/// no row could be made the last (12/23).
pub fn place_at(d: &PlanData, moving: &PlanNode, target: &PlanNode) -> Result<Action, String> {
    let parent = target.parent_id.as_deref().ok_or_else(no_root_move)?;
    if moving.parent_id.is_none() {
        return Err(no_root_move());
    }
    // `target` inside `moving` would make `moving` its own ancestor.
    let mut cur = Some(target.id.as_str());
    while let Some(c) = cur {
        if c == moving.id {
            return Err(tf!(
                "不能把「{}」放进它自己下面",
                "Can't put “{}” inside itself",
                moving.title
            ));
        }
        cur = d.node(c).and_then(|n| n.parent_id.as_deref());
    }
    let kids = children(d, parent);
    let at = |id: &str| kids.iter().position(|k| k.id == id);
    let below = matches!((at(&moving.id), at(&target.id)), (Some(m), Some(t)) if m < t);
    let before = if below {
        next_sibling(d, target)
    } else {
        Some(target)
    };
    Ok(move_to(moving, parent, before))
}

fn no_root_move() -> String {
    t!("根任务不能移动", "The root task can't move").into()
}

#[cfg(test)]
#[path = "shape_tests.rs"]
mod tests;
