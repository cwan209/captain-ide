//! A parent's state with what goes on below it: a folded tree must not hide that something in it
//! waits on the person, or that its work has begun.

use std::collections::{HashMap, HashSet};

use crate::store::model::{Data, Node, Run};
use crate::ui::activity::Activity;
use crate::views::status::{Status, done_of, goes_on_below};

/// The order in which a tie between agents is settled.
const ORDER: [Activity; 6] = [
    Activity::Coding,
    Activity::Testing,
    Activity::Debugging,
    Activity::Checking,
    Activity::Planning,
    Activity::Reading,
];

/// The parents that have something to say about what is below them. Made once per redraw in one
/// pass over the tasks, for all rows.
#[derive(Debug, Default)]
pub struct Rollup<'a> {
    /// Something below waits on the person.
    needs_you: HashSet<&'a str>,
    /// Work below has begun.
    begun: HashSet<&'a str>,
    /// How many agents of a task and of what is below it do what, in [`ORDER`].
    doing: HashMap<&'a str, [u32; ORDER.len()]>,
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
        for r in d.runs.values() {
            let does = activity(r).and_then(|a| ORDER.iter().position(|o| *o == a));
            let (Some(at), Some(task)) = (does, r.task_id.as_deref()) else {
                continue;
            };
            let mut up = Some(task);
            while let Some(id) = up {
                out.doing.entry(id).or_default()[at] += 1;
                up = parents.get(id).copied();
            }
        }
        out
    }

    /// `n`'s state as every place shows it that is about the whole task: its row, its card in the
    /// tree, its details.
    #[must_use]
    pub fn status(&self, d: &Data, n: &Node) -> Status {
        if d.is_archiving(&n.id) {
            return Status::Archiving;
        }
        self.kept(d, n)
    }

    /// The same, whether or not it is being archived ([`Status::kept`]).
    #[must_use]
    pub fn kept(&self, d: &Data, n: &Node) -> Status {
        match Status::kept(d, n) {
            own @ (Status::Option | Status::Cancelled | Status::Archived) => own,
            _ if self.needs_you.contains(n.id.as_str()) => Status::NeedsYou,
            Status::Todo if awaits_word(d, n) => Status::Idle,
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

    /// What goes on in a task that is `status`: what most of its agents do. None when nothing
    /// does, or when it does not show.
    #[must_use]
    pub fn doing(&self, n: &Node, status: Status) -> Option<Activity> {
        match status {
            Status::Planning => Some(Activity::Planning),
            Status::Verifying | Status::PlanCheck => Some(Activity::Checking),
            Status::Running => {
                let counts = self.doing.get(n.id.as_str())?;
                let most = counts.iter().max().filter(|most| **most > 0)?;
                let first = counts.iter().position(|c| c == most)?;
                ORDER.get(first).copied()
            }
            _ => None,
        }
    }
}

/// A whole task that was taken up again with every subtask finished: nobody goes on with it until
/// the person says what is missing.
#[must_use]
pub fn awaits_word(d: &Data, n: &Node) -> bool {
    n.display_state == "todo"
        && n.parent_id.is_none()
        && done_of(d, n).is_some_and(|(done, of)| done == of)
}

/// What an agent does; None when it does not work or its tools do not say.
fn activity(r: &Run) -> Option<Activity> {
    if r.ended_at.is_some() || !r.at_work() {
        return None;
    }
    if r.role == "verifier" {
        return Some(Activity::Checking);
    }
    match r.activity.as_deref()? {
        "coding" => Some(Activity::Coding),
        "testing" => Some(Activity::Testing),
        "debugging" => Some(Activity::Debugging),
        "reading" => Some(Activity::Reading),
        _ => None,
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

    #[test]
    fn a_reopened_task_with_nothing_left_under_it_is_not_under_way() {
        let mut top = node("t", None, "todo");
        top.badges.total = 2;
        let mut group = node("g", Some("t"), "todo");
        group.badges.total = 1;
        let mut d = Data {
            nodes: vec![top, group, node("a", Some("g"), "done")],
            ..Data::default()
        };
        // The scheduler takes a group on by itself.
        assert_eq!(state(&d, "g"), Some(Status::Running));
        assert_eq!(state(&d, "t"), Some(Status::Running));
        d.nodes[1].display_state = "done".into();
        assert_eq!(state(&d, "t"), Some(Status::Idle));
        d.nodes[0].display_state = "running".into();
        assert_eq!(state(&d, "t"), Some(Status::Running));
    }

    #[test]
    fn a_task_shows_what_most_of_its_agents_do() {
        let run = |id: &str, task: &str, role: &str, activity: Option<&str>| Run {
            id: id.into(),
            task_id: Some(task.into()),
            role: role.into(),
            state: "working".into(),
            activity: activity.map(Into::into),
            ..Run::default()
        };
        let mut d = Data {
            nodes: vec![
                node("t", None, "running"),
                node("a", Some("t"), "running"),
                node("b", Some("t"), "running"),
                node("c", Some("t"), "running"),
            ],
            ..Data::default()
        };
        let doing = |d: &Data, id: &str| {
            let n = d.node(id).unwrap();
            Rollup::new(d).doing(n, Status::Running)
        };
        d.runs.insert("r_a".into(), run("r_a", "a", "worker", None));
        assert_eq!(doing(&d, "t"), None);
        for (id, task, does) in [("r_a", "a", "testing"), ("r_b", "b", "coding")] {
            d.runs
                .insert(id.into(), run(id, task, "worker", Some(does)));
        }
        assert_eq!(doing(&d, "t"), Some(Activity::Coding), "a tie");
        assert_eq!(doing(&d, "a"), Some(Activity::Testing));
        d.runs
            .insert("r_c".into(), run("r_c", "c", "worker", Some("testing")));
        assert_eq!(doing(&d, "t"), Some(Activity::Testing));
        // Its turn is over.
        d.runs.get_mut("r_c").unwrap().state = "idle".into();
        d.runs.get_mut("r_a").unwrap().ended_at = Some("2026-12-24T00:00:00Z".into());
        assert_eq!(doing(&d, "t"), Some(Activity::Coding));
        let n = d.node("t").unwrap();
        let r = Rollup::new(&d);
        assert_eq!(r.doing(n, Status::NeedsYou), None);
        assert_eq!(r.doing(n, Status::Verifying), Some(Activity::Checking));
    }
}
