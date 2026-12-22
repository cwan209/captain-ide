//! Which task rows the sidebar shows and which is selected. The rules are the TUI's (#418, Luke
//! 12/20): the current main task shows its subtasks without being asked, moving to another main
//! task folds everything else back up, and a tree folded by hand stays folded while current.

use std::collections::{HashMap, HashSet};

use crate::store::model::{Data, Node};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row<'a> {
    pub node: &'a Node,
    pub depth: usize,
    /// It has subtasks: the view draws a disclosure triangle.
    pub has_children: bool,
    pub open: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Rows {
    sel: Option<String>,
    expanded: HashSet<String>,
    /// Trees folded by hand while current.
    folded: HashSet<String>,
}

impl Rows {
    /// Visible rows, depth-first: main tasks and the children of open ones; archived ones are gone.
    #[must_use]
    pub fn rows<'a>(&self, d: &'a Data) -> Vec<Row<'a>> {
        let open = self.open(d);
        // One pass over the tasks, not one for every row: this runs on every redraw.
        let mut kids: Kids = HashMap::new();
        for n in d.nodes.iter().filter(|n| n.archived_at.is_none()) {
            kids.entry(n.parent_id.as_deref()).or_default().push(n);
        }
        let mut out = Vec::new();
        for n in kids.get(&None).into_iter().flatten() {
            walk(&kids, n, 0, &open, &mut out);
        }
        out
    }

    /// The selected task, while it is still shown; else the first row.
    #[must_use]
    pub fn selected<'a>(&self, d: &'a Data) -> Option<&'a Node> {
        let rows = self.rows(d);
        self.sel
            .as_deref()
            .and_then(|s| rows.iter().find(|r| r.node.id == s))
            .or_else(|| rows.first())
            .map(|r| r.node)
    }

    /// Selects a task; one in another main task folds everything else back up.
    pub fn select(&mut self, d: &Data, id: &str) {
        if self.current_root(d).as_deref() != Some(d.root_of(id)) {
            self.expanded.clear();
            self.folded.clear();
        }
        self.sel = Some(id.to_owned());
    }

    /// The disclosure triangle: selects the task and folds or unfolds its tree.
    pub fn toggle(&mut self, d: &Data, id: &str) {
        self.select(d, id);
        if self.open(d).contains(id) {
            self.expanded.remove(id);
            self.folded.insert(id.to_owned());
        } else if d.children(id).next().is_some() {
            self.folded.remove(id);
            self.expanded.insert(id.to_owned());
        }
    }

    /// ↑/↓ in the list.
    pub fn step(&mut self, d: &Data, down: bool) {
        let rows = self.rows(d);
        if rows.is_empty() {
            return;
        }
        let cur = self
            .sel
            .as_deref()
            .and_then(|s| rows.iter().position(|r| r.node.id == s))
            .unwrap_or(0);
        let next = if down {
            (cur + 1).min(rows.len() - 1)
        } else {
            cur.saturating_sub(1)
        };
        let id = rows[next].node.id.clone();
        self.select(d, &id);
    }

    /// The main task the person is on: the selected task's, or the first before any pick.
    #[must_use]
    pub fn current_root(&self, d: &Data) -> Option<String> {
        match self.sel.as_deref().filter(|s| d.node(s).is_some()) {
            Some(s) => Some(d.root_of(s).to_owned()),
            None => d.top_level().next().map(|n| n.id.clone()),
        }
    }

    fn open(&self, d: &Data) -> HashSet<String> {
        let mut open = self.expanded.clone();
        if let Some(r) = self.current_root(d).filter(|r| !self.folded.contains(r)) {
            open.insert(r);
        }
        open
    }
}

/// Unarchived tasks by parent, in the store's order.
type Kids<'a> = HashMap<Option<&'a str>, Vec<&'a Node>>;

fn walk<'a>(
    all: &Kids<'a>,
    n: &'a Node,
    depth: usize,
    open: &HashSet<String>,
    out: &mut Vec<Row<'a>>,
) {
    let is_open = open.contains(&n.id);
    let kids = all.get(&Some(n.id.as_str())).map_or(&[][..], Vec::as_slice);
    out.push(Row {
        node: n,
        depth,
        has_children: !kids.is_empty(),
        open: is_open,
    });
    if is_open {
        for c in kids {
            walk(all, c, depth + 1, open, out);
        }
    }
}
