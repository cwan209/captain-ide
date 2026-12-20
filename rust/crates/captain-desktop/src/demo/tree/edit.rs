//! Tree edits the right-click menu performs. Pure, so the menu's effect is unit-tested.
use super::layout::{NodeState, TreeNode};

/// Adds a draft child under `parent` and returns its index.
pub fn add_child(nodes: &mut Vec<TreeNode>, parent: usize, title: &str) -> Option<usize> {
    if parent >= nodes.len() {
        return None;
    }
    // One more candidate than there are nodes always leaves a free id.
    let n = (1..=nodes.len() + 1)
        .map(|k| format!("{}-{k}", nodes[parent].id))
        .find(|id| nodes.iter().all(|x| &x.id != id))?;
    nodes.push(TreeNode {
        id: n,
        parent: Some(parent),
        title: title.to_owned(),
        state: NodeState::Draft,
    });
    Some(nodes.len() - 1)
}

/// Removes `at` and everything under it, re-pointing the remaining parents. Returns how many
/// nodes went.
pub fn remove_subtree(nodes: &mut Vec<TreeNode>, at: usize) -> usize {
    if at >= nodes.len() {
        return 0;
    }
    let mut gone = vec![false; nodes.len()];
    gone[at] = true;
    // Parents come before children, so one forward pass sees every ancestor first.
    for i in at + 1..nodes.len() {
        if let Some(p) = nodes[i].parent.filter(|&p| p < i) {
            gone[i] = gone[p];
        }
    }
    let mut new_index = vec![None; nodes.len()];
    let mut next = 0;
    for (i, g) in gone.iter().enumerate() {
        if !g {
            new_index[i] = Some(next);
            next += 1;
        }
    }
    let before = nodes.len();
    let old = std::mem::take(nodes);
    for (i, mut node) in old.into_iter().enumerate() {
        if gone[i] {
            continue;
        }
        node.parent = node
            .parent
            .and_then(|p| new_index.get(p).copied().flatten());
        nodes.push(node);
    }
    before - nodes.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::sample;

    #[test]
    fn add_child_gives_a_unique_draft_id_under_the_parent() {
        let mut t = sample::tree();
        let a = add_child(&mut t, 2, "新子任务").unwrap();
        let b = add_child(&mut t, 2, "新子任务").unwrap();
        assert_eq!((t[a].id.as_str(), t[b].id.as_str()), ("idem-1", "idem-2"));
        assert_eq!(t[a].parent, Some(2));
        assert_eq!(t[a].state, NodeState::Draft);
        assert_eq!(add_child(&mut t, 99, "x"), None);
    }

    #[test]
    fn remove_subtree_drops_descendants_and_keeps_parents_valid() {
        let mut t = sample::tree();
        // "client" (1) has "backoff" (4) and "tests" (5) under it.
        assert_eq!(remove_subtree(&mut t, 1), 3);
        let ids: Vec<_> = t.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["root", "idem", "logs", "doctor"]);
        let doctor = &t[3];
        assert_eq!(t[doctor.parent.unwrap()].id, "logs");
        assert_eq!(remove_subtree(&mut t, 42), 0);
    }
}
