//! A parent's state with what goes on below it: a folded tree must not hide that something in it
//! waits on the person, or that its work has begun.

use std::collections::{HashMap, HashSet};

use crate::store::model::{Data, Node};
use crate::views::status::{Status, goes_on_below};

/// The parents that have something to say about what is below them. Made once per redraw in one
/// pass over the tasks, for all rows.
#[derive(Debug, Default)]
pub struct Rollup<'a> {
    /// Something below waits on the person.
    needs_you: HashSet<&'a str>,
    /// Work below has begun.
    begun: HashSet<&'a str>,
}

impl<'a> Rollup<'a> {
    #[must_use]
    pub fn new(d: &'a Data) -> Self {
        let parents: HashMap<&str, &str> = (d.nodes.iter())
            .filter_map(|n| Some((n.id.as_str(), n.parent_id.as_deref()?)))
            .collect();
        let mut out = Self::default();
        for id in d.asks().filter_map(|a| a.task_id.as_deref()) {
            mark(&parents, id, &mut out.needs_you);
        }
        let begun = |n: &&Node| {
            let state = n.display_state.as_str();
            n.archived_at.is_none() && matches!(state, "running" | "verify" | "failed" | "done")
        };
        for n in d.nodes.iter().filter(begun) {
            mark(&parents, &n.id, &mut out.begun);
        }
        out
    }

    /// `n`'s state as every place shows it that is about the whole task: its row, its card in the
    /// tree, its details.
    #[must_use]
    pub fn status(&self, d: &Data, n: &Node) -> Status {
        match Status::of(d, n) {
            own @ (Status::Option | Status::Cancelled | Status::Archived) => own,
            _ if self.needs_you.contains(n.id.as_str()) => Status::NeedsYou,
            // The daemon keeps a parent "todo" between two subtasks; to the person it is under way,
            // unless what is left waits for someone: its mark turned with nobody at work (12/24).
            Status::Todo | Status::Idle if self.begun.contains(n.id.as_str()) => {
                if goes_on_below(d, n) {
                    Status::Running
                } else {
                    Status::Idle
                }
            }
            own => own,
        }
    }
}

/// Puts every parent above `id` in `set`; one that is there already has its own there too.
fn mark<'a>(parents: &HashMap<&'a str, &'a str>, id: &str, set: &mut HashSet<&'a str>) {
    let mut up = parents.get(id);
    while let Some(p) = up {
        if !set.insert(p) {
            return;
        }
        up = parents.get(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::Ask;

    fn node(id: &str, parent: Option<&str>, state: &str) -> Node {
        Node {
            id: id.into(),
            parent_id: parent.map(Into::into),
            display_state: state.into(),
            ..Node::default()
        }
    }

    fn state(d: &Data, id: &str) -> Option<Status> {
        d.node(id).map(|n| Rollup::new(d).status(d, n))
    }

    #[test]
    fn a_parent_says_what_goes_on_below_it() {
        let mut d = Data {
            nodes: vec![
                node("t", None, "running"),
                node("g", Some("t"), "todo"),
                node("a", Some("g"), "todo"),
                node("b", Some("g"), "todo"),
                node("other", None, "todo"),
            ],
            ..Data::default()
        };
        assert_eq!(state(&d, "g"), Some(Status::Todo));
        d.nodes[2].display_state = "done".into();
        // Nobody starts the other one by itself.
        assert_eq!(state(&d, "g"), Some(Status::Idle));
        d.nodes[3].display_state = "ready".into();
        assert_eq!(state(&d, "g"), Some(Status::Running));
        assert_eq!(state(&d, "b"), Some(Status::Todo));
        d.loose_asks.push(Ask {
            task_id: Some("b".into()),
            ..Ask::default()
        });
        for id in ["t", "g", "b"] {
            assert_eq!(state(&d, id), Some(Status::NeedsYou), "{id}");
        }
        assert_eq!(state(&d, "a"), Some(Status::Done));
        assert_eq!(state(&d, "other"), Some(Status::Todo));
    }
}
