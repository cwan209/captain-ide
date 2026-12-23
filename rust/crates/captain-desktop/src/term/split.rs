//! How a terminal area is split into panes: a tree of rows and columns, as in iTerm (⌘D right,
//! ⌘⇧D down, closing a pane gives its room to its neighbours). Platform-free; `splits.rs` draws it
//! with gpui-kit's resizable groups, which own the divider positions.

/// A pane's id within one layout.
pub type PaneId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Side by side (a vertical divider).
    Row,
    /// Stacked (a horizontal divider).
    Column,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Pane(PaneId),
    Split(Axis, Vec<Node>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: Node,
}

impl Layout {
    #[must_use]
    pub const fn single(id: PaneId) -> Self {
        Self {
            root: Node::Pane(id),
        }
    }

    /// Puts `new` next to `at` (after it: right or below). Splitting the same way as the group
    /// `at` is in adds a sibling, so three ⌘D give three equal columns, not nested halves.
    /// False if `at` is not in the layout.
    pub fn split(&mut self, at: PaneId, axis: Axis, new: PaneId) -> bool {
        split_in(&mut self.root, at, axis, new)
    }

    /// Puts `new`, which is not in the layout, left of everything else.
    pub fn put_first(&mut self, new: PaneId) {
        if let Node::Split(Axis::Row, children) = &mut self.root {
            children.insert(0, Node::Pane(new));
        } else {
            let rest = std::mem::replace(&mut self.root, Node::Pane(new));
            self.root = Node::Split(Axis::Row, vec![Node::Pane(new), rest]);
        }
    }

    /// Removes `id`; a group left with one child becomes that child. False when `id` is the last
    /// pane (the caller decides what an empty area means) or not here.
    pub fn close(&mut self, id: PaneId) -> bool {
        if self.root == Node::Pane(id) {
            return false;
        }
        let found = remove(&mut self.root, id);
        collapse(&mut self.root);
        found
    }

    /// Panes in reading order (left to right, top to bottom).
    #[must_use]
    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        collect(&self.root, &mut out);
        out
    }

    /// The pane focus moves to when `id` closes: the one before it, else the one after.
    #[must_use]
    pub fn neighbour(&self, id: PaneId) -> Option<PaneId> {
        let panes = self.panes();
        let i = panes.iter().position(|p| *p == id)?;
        i.checked_sub(1)
            .and_then(|j| panes.get(j))
            .or_else(|| panes.get(i + 1))
            .copied()
    }
}

/// A group split the same way as asked adds a sibling (checked before descending), so a pane
/// reached here is in a group of the other direction, or is the root: it becomes a new group.
fn split_in(node: &mut Node, at: PaneId, axis: Axis, new: PaneId) -> bool {
    match node {
        Node::Pane(id) if *id == at => {
            *node = Node::Split(axis, vec![Node::Pane(at), Node::Pane(new)]);
            true
        }
        Node::Pane(_) => false,
        Node::Split(group_axis, children) => {
            let group_axis = *group_axis;
            for i in 0..children.len() {
                if children[i] == Node::Pane(at) && group_axis == axis {
                    children.insert(i + 1, Node::Pane(new));
                    return true;
                }
                if split_in(&mut children[i], at, axis, new) {
                    return true;
                }
            }
            false
        }
    }
}

fn remove(node: &mut Node, id: PaneId) -> bool {
    let Node::Split(_, children) = node else {
        return false;
    };
    if let Some(i) = children.iter().position(|c| *c == Node::Pane(id)) {
        children.remove(i);
        return true;
    }
    children.iter_mut().any(|c| remove(c, id))
}

fn collapse(node: &mut Node) {
    if let Node::Split(_, children) = node {
        for c in children.iter_mut() {
            collapse(c);
        }
        if children.len() == 1
            && let Some(only) = children.pop()
        {
            *node = only;
        }
    }
}

fn collect(node: &Node, out: &mut Vec<PaneId>) {
    match node {
        Node::Pane(id) => out.push(*id),
        Node::Split(_, children) => children.iter().for_each(|c| collect(c, out)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_splits_the_same_way_make_siblings() {
        let mut l = Layout::single(1);
        assert!(l.split(1, Axis::Row, 2));
        assert!(l.split(2, Axis::Row, 3));
        assert_eq!(
            l.root,
            Node::Split(Axis::Row, vec![Node::Pane(1), Node::Pane(2), Node::Pane(3)])
        );
        assert!(l.split(1, Axis::Row, 4), "inserted right after 1");
        assert_eq!(l.panes(), vec![1, 4, 2, 3]);
    }

    #[test]
    fn a_pane_put_first_is_left_of_the_rest() {
        let mut l = Layout::single(1);
        l.split(1, Axis::Column, 2);
        l.put_first(0);
        assert_eq!(l.panes(), vec![0, 1, 2]);
        assert!(l.close(0));
        l.split(1, Axis::Row, 3);
        l.put_first(0);
        assert_eq!(l.panes(), vec![0, 1, 3, 2]);
    }

    #[test]
    fn a_split_across_nests() {
        let mut l = Layout::single(1);
        l.split(1, Axis::Row, 2);
        l.split(2, Axis::Column, 3);
        assert_eq!(
            l.root,
            Node::Split(
                Axis::Row,
                vec![
                    Node::Pane(1),
                    Node::Split(Axis::Column, vec![Node::Pane(2), Node::Pane(3)])
                ]
            )
        );
        assert!(!l.split(9, Axis::Row, 4), "unknown pane");
    }

    #[test]
    fn closing_collapses_and_keeps_the_last_pane() {
        let mut l = Layout::single(1);
        l.split(1, Axis::Row, 2);
        l.split(2, Axis::Column, 3);
        assert_eq!(l.neighbour(3), Some(2));
        assert!(l.close(3));
        assert_eq!(
            l.root,
            Node::Split(Axis::Row, vec![Node::Pane(1), Node::Pane(2)])
        );
        assert_eq!(l.neighbour(1), Some(2));
        assert!(l.close(1));
        assert_eq!(l.root, Node::Pane(2));
        assert!(!l.close(2), "the last pane stays");
        assert!(!l.close(7));
    }
}
