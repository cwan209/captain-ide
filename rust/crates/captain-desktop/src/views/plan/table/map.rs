//! What waits for what, as a graph (Luke 12/24: how the tasks depend on each other): a box for each
//! task that is worked on, a frame around each group, an arrow to what waits. Unlike the task tree
//! (`views/tree`), which shows what belongs to what.

use std::collections::HashSet;

use super::super::data::PlanData;
use super::map_layout::columns;
use super::rows::{TaskRow, children};
use crate::ui::diagram::parse::{Dir, Edge, Graph, Group, Node, Shape, Stroke};

/// More boxes than this are no picture any more; the list still says it all.
const MOST: usize = 60;
/// Half-width characters in a line of a box.
const LINE: usize = 22;
/// The same where the picture has room to the side: most titles then need one line, and the tasks
/// below stay in sight.
const LONG_LINE: usize = 36;
/// Steps that leave that room.
const FEW: usize = 3;

/// The graph, and the task of each of its nodes. `None` when no task waits for another.
#[must_use]
pub fn graph(d: &PlanData, rows: &[TaskRow]) -> Option<(Graph, Vec<String>)> {
    // Ways to split the work, of which the person picks one, are no order of work.
    if rows.iter().any(|r| r.option) {
        return None;
    }
    let groups: Vec<&TaskRow> = rows.iter().filter(|r| !r.leaf).collect();
    let leaves: Vec<&TaskRow> = rows.iter().filter(|r| r.leaf).collect();
    if leaves.len() > MOST {
        return None;
    }
    let in_group = |parent: &str| groups.iter().position(|g| g.id == parent);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for x in &d.deps {
        for a in ends(d, &leaves, &x.blocker_id, true) {
            for b in ends(d, &leaves, &x.blocked_id, false) {
                if a != b && !pairs.contains(&(a, b)) {
                    pairs.push((a, b));
                }
            }
        }
    }
    let edges: Vec<Edge> = pairs
        .iter()
        // A wait that follows from others only adds a line to look through.
        .filter(|&&(a, b)| !reaches(&pairs, a, b))
        .map(|&(from, to)| Edge {
            from,
            to,
            label: None,
            stroke: Stroke::Solid,
            arrow: true,
        })
        .collect();
    (!edges.is_empty()).then(|| {
        let nodes = leaves.iter().map(|r| Node {
            id: r.id.clone(),
            label: Vec::new(),
            shape: Shape::Round,
            group: in_group(&r.parent_id),
            part: r.part,
        });
        let frames = groups.iter().map(|g| Group {
            title: format!("{} {}", g.number, g.title),
            parent: in_group(&g.parent_id),
            part: g.part,
        });
        let mut graph = Graph {
            dir: Dir::Right,
            nodes: nodes.collect(),
            edges,
            groups: frames.collect(),
        };
        let steps = columns(&graph).into_iter().max().map_or(0, |c| c + 1);
        let line = if steps <= FEW { LONG_LINE } else { LINE };
        for (n, r) in graph.nodes.iter_mut().zip(&leaves) {
            n.label = label(&r.number, &r.title, line);
        }
        (graph, leaves.iter().map(|r| r.id.clone()).collect())
    })
}

/// The tasks a wait on `id` is about: itself, or of a group those it ends (`last`) or starts with.
fn ends(d: &PlanData, leaves: &[&TaskRow], id: &str, last: bool) -> Vec<usize> {
    let mut within = vec![id.to_owned()];
    let mut at = 0;
    while let Some(next) = within.get(at).cloned() {
        for c in children(d, &next) {
            // Bad data with a cycle must not hang a render.
            if !within.contains(&c.id) {
                within.push(c.id.clone());
            }
        }
        at += 1;
    }
    let inner = |id: &String| {
        d.deps.iter().any(|x| {
            let (mine, other) = if last {
                (&x.blocker_id, &x.blocked_id)
            } else {
                (&x.blocked_id, &x.blocker_id)
            };
            mine == id && within.contains(other)
        })
    };
    let own = leaves.iter().enumerate();
    own.filter(|(_, r)| within.contains(&r.id) && !inner(&r.id))
        .map(|(i, _)| i)
        .collect()
}

/// Whether `b` waits for `a` also by way of another task.
fn reaches(pairs: &[(usize, usize)], a: usize, b: usize) -> bool {
    let mut seen = HashSet::new();
    let mut next: Vec<usize> = vec![a];
    while let Some(n) = next.pop() {
        for &(_, to) in pairs.iter().filter(|p| p.0 == n && **p != (a, b)) {
            if to == b {
                return true;
            }
            if seen.insert(to) {
                next.push(to);
            }
        }
    }
    false
}

/// Number and title in at most two lines, cut with "…".
fn label(number: &str, title: &str, line: usize) -> Vec<String> {
    let wide = |c: char| if c.is_ascii() { 1 } else { 2 };
    let mut lines = vec![String::new()];
    let mut used = 0;
    let text = format!("{number} {title}");
    for word in words(&text) {
        let w: usize = word.chars().map(wide).sum();
        if used > 0 && used + w > line {
            if lines.len() == 2 {
                if let Some(l) = lines.last_mut() {
                    l.truncate(l.trim_end().len());
                    l.push('…');
                }
                return lines;
            }
            lines.push(String::new());
            used = 0;
        }
        if let Some(l) = lines.last_mut() {
            l.push_str(if used == 0 { word.trim_start() } else { word });
        }
        used += w;
    }
    lines
}

/// Where a line may break: before a space, and around every character that is not ASCII.
fn words(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut before = ' ';
    for (i, c) in text.char_indices() {
        if i > from && (c == ' ' || !c.is_ascii() || !before.is_ascii()) {
            out.push(&text[from..i]);
            from = i;
        }
        before = c;
    }
    out.push(&text[from..]);
    out
}

#[cfg(test)]
#[path = "map_tests.rs"]
mod tests;
