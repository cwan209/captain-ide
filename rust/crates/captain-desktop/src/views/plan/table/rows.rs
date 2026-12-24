//! What each row of the task table shows: the tree below the root in its stored order, numbered as
//! PLAN.md numbers it (`1`, `1.2`), with plan-time facts only (#162).

use super::super::data::{Inherited, PlanData, PlanDoc, PlanNode};
use super::super::sections::part_of;
use super::says::{says, starts_at_once};
use crate::{t, tf};

/// One done-when line: `prefix` is the list marker it was written with (`- `, `1. `), kept when
/// the line is edited so the field reads as the planner wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub prefix: String,
    pub text: String,
}

/// A model or effort cell: `own` is false when it comes from an ancestor or the default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cell {
    pub text: String,
    pub own: bool,
}

/// Another row this one waits for, by number so the cell stays short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct After {
    pub id: String,
    pub number: String,
    pub title: String,
    /// As [`TaskRow::part`].
    pub part: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow {
    pub id: String,
    pub parent_id: String,
    pub number: String,
    /// 0 for the root's children.
    pub depth: usize,
    pub title: String,
    /// What the task does, from its brief.
    pub says: String,
    pub size: Option<String>,
    pub model: Cell,
    pub effort: Cell,
    pub after: Vec<After>,
    /// The group it is in that waits, when it names nothing itself.
    pub with: Option<After>,
    pub lines: Vec<Line>,
    pub open_comments: usize,
    pub option: bool,
    pub leaf: bool,
    /// Nothing has to finish first, and it has not started.
    pub ready: bool,
    /// The part of the plan it is or belongs to, which has a colour (`sections.rs`).
    pub part: Option<u8>,
}

/// The rows under the root, depth-first in the order `task.tree` returns (sibling `ord`).
#[must_use]
pub fn rows(d: &PlanData) -> Vec<TaskRow> {
    let mut numbers: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    walk(d, &d.root_id, "", 0, &mut numbers, &mut out);
    // Numbers are known only after the walk: fill each row's `after` from them.
    for r in &mut out {
        r.after = d
            .deps
            .iter()
            .filter(|x| x.blocked_id == r.id)
            .filter_map(|x| {
                let (_, number) = numbers.iter().find(|(id, _)| *id == x.blocker_id)?;
                Some(After {
                    id: x.blocker_id.clone(),
                    number: number.clone(),
                    title: d.node(&x.blocker_id).map(|n| n.title.clone())?,
                    part: part_of(d, &x.blocker_id),
                })
            })
            .collect();
    }
    let with: Vec<Option<After>> = out.iter().map(|r| waiting_group(&out, r)).collect();
    for (r, w) in out.iter_mut().zip(with) {
        r.with = w;
    }
    out
}

/// The nearest group around `r` that waits, unless `r` waits for something by name.
fn waiting_group(rows: &[TaskRow], r: &TaskRow) -> Option<After> {
    if !r.after.is_empty() {
        return None;
    }
    let mut at = r;
    // Bad data with a cycle must not hang a render.
    for _ in 0..32 {
        at = rows.iter().find(|x| x.id == at.parent_id)?;
        if !at.after.is_empty() {
            return Some(After {
                id: at.id.clone(),
                number: at.number.clone(),
                title: at.title.clone(),
                part: at.part,
            });
        }
    }
    None
}

/// Live children of `parent`, in stored order.
#[must_use]
pub fn children<'a>(d: &'a PlanData, parent: &str) -> Vec<&'a PlanNode> {
    d.live()
        .filter(|n| n.parent_id.as_deref() == Some(parent))
        .collect()
}

fn walk(
    d: &PlanData,
    parent: &str,
    prefix: &str,
    depth: usize,
    numbers: &mut Vec<(String, String)>,
    out: &mut Vec<TaskRow>,
) {
    // Bad data with a cycle must not hang a render.
    if depth > 32 {
        return;
    }
    for (i, n) in children(d, parent).into_iter().enumerate() {
        let number = format!("{prefix}{}", i + 1);
        numbers.push((n.id.clone(), number.clone()));
        out.push(row(d, n, parent, &number, depth));
        walk(d, &n.id, &format!("{number}."), depth + 1, numbers, out);
    }
}

fn row(d: &PlanData, n: &PlanNode, parent: &str, number: &str, depth: usize) -> TaskRow {
    let from = d.inherited(&n.id);
    let (model, effort) = cells(n, &from, d.default_model.as_deref());
    TaskRow {
        id: n.id.clone(),
        parent_id: parent.to_owned(),
        number: number.to_owned(),
        depth,
        title: n.title.clone(),
        says: says(&n.brief),
        size: n.size.clone(),
        model,
        effort,
        after: Vec::new(),
        with: None,
        lines: lines(&n.acceptance),
        open_comments: d.open_on(&n.id),
        option: n.is_option,
        leaf: children(d, &n.id).is_empty(),
        ready: n.phase == "draft" && !n.is_option && starts_at_once(d, &n.id),
        part: part_of(d, &n.id),
    }
}

fn cells(n: &PlanNode, from: &Inherited, default_model: Option<&str>) -> (Cell, Cell) {
    let model = match (&n.model, &from.model, default_model) {
        (Some(m), _, _) => Cell {
            text: m.clone(),
            own: true,
        },
        (None, Some(m), _) => Cell {
            text: tf!("{m}（继承）", "{m} (inherited)"),
            own: false,
        },
        (None, None, Some(m)) => Cell {
            text: tf!("{m}（默认）", "{m} (default)"),
            own: false,
        },
        _ => Cell {
            text: t!("默认", "default").into(),
            own: false,
        },
    };
    let effort = match (&n.effort, &from.effort) {
        (Some(e), _) => Cell {
            text: e.clone(),
            own: true,
        },
        (None, Some(e)) => Cell {
            text: tf!("{e}（继承）", "{e} (inherited)"),
            own: false,
        },
        _ => Cell {
            // Under the header "模型 · 思考力度"; the full words do not fit the column.
            text: t!("默认", "default").into(),
            own: false,
        },
    };
    (model, effort)
}

/// Cut PLAN.md before `## Tasks` (the last `## ` heading before the first subtask): the table shows the subtasks, so the page keeps the root's
/// title, brief, done-when and the plan prose. Sections past the cut go with it.
pub fn prose_only(doc: &mut PlanDoc, root: &str) {
    let Some(first) = doc
        .sections
        .iter()
        .filter(|s| s.task_id != root)
        .map(|s| s.line)
        .min()
    else {
        return;
    };
    let starts: Vec<usize> = std::iter::once(0)
        .chain(doc.markdown.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let Some(cut) = (0..first.min(starts.len()))
        .rev()
        // Core writes `## Tasks`; any level-2 heading right before the first subtask is that one.
        .find(|&l| doc.markdown[starts[l]..].starts_with("## "))
    else {
        return;
    };
    let keep = doc.markdown[..starts[cut]].trim_end().len();
    doc.markdown.truncate(keep);
    doc.markdown.push('\n');
    doc.sections.retain(|s| s.line < cut);
}

/// The acceptance field one line per check, blank lines dropped.
#[must_use]
pub fn lines(acceptance: &str) -> Vec<Line> {
    acceptance
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let lead = l.len() - l.trim_start().len();
            let rest = &l[lead..];
            let marker = ["- [ ] ", "- ", "* ", "• "]
                .iter()
                .find(|m| rest.starts_with(**m))
                .map(|m| m.len())
                .or_else(|| numbered(rest))
                .unwrap_or(0);
            Line {
                prefix: l[..lead + marker].to_owned(),
                text: rest[marker..].trim_end().to_owned(),
            }
        })
        .collect()
}

/// `1. ` or `2) `: the marker's length.
fn numbered(s: &str) -> Option<usize> {
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    let rest = s.get(digits..)?;
    (digits > 0 && (rest.starts_with(". ") || rest.starts_with(") "))).then_some(digits + 2)
}

/// The acceptance field from its lines, as the daemon stores it. Numbered lines are numbered
/// again, so lines split off or merged in still count from 1. Each list counts for itself: a
/// heading or sub-points between its lines are not counted (12/23).
#[must_use]
pub fn join(lines: &[Line]) -> String {
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    // The last numbered line at each indent: (indent, its number, where).
    let mut counts: Vec<(usize, usize, usize)> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let lead = l.prefix.len() - l.prefix.trim_start().len();
        let marker = &l.prefix[lead..];
        // Lines further in than this one belong to a list that ended.
        counts.retain(|(at, ..)| *at <= lead);
        let Some(len) = numbered(marker) else {
            out.push(format!("{}{}", l.prefix, l.text));
            continue;
        };
        let before = counts.iter().position(|(at, ..)| *at == lead);
        let n = match before.and_then(|b| counts.get(b)) {
            // A list of its own, below something else.
            Some((_, _, at))
                if marker.starts_with("1.") | marker.starts_with("1)") && at + 1 < i =>
            {
                1
            }
            Some((_, n, _)) => n + 1,
            None => 1,
        };
        counts.retain(|(at, ..)| *at != lead);
        counts.push((lead, n, i));
        out.push(format!(
            "{}{n}{}{}",
            &l.prefix[..lead],
            &marker[len - 2..],
            l.text
        ));
    }
    out.join("\n")
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
