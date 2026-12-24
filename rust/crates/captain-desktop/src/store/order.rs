//! The order subtasks are listed in: the one the plan or the person gave them, but none before one
//! it waits for. The daemon keeps a subtask's place when what it waits for changes later, and the
//! one that three others waited for then stood last (Luke 12/24).

use std::collections::{BTreeSet, HashMap};

use super::model::Node;

/// A task of a tree, as the app or the plan page keeps it.
pub trait InTree {
    fn id(&self) -> &str;
    fn parent(&self) -> Option<&str>;
}

impl InTree for Node {
    fn id(&self) -> &str {
        &self.id
    }
    fn parent(&self) -> Option<&str> {
        self.parent_id.as_deref()
    }
}

/// Puts the subtasks of every task into the order they can be done in. Main tasks stay as they are.
/// `deps`: (first, then).
pub fn subtasks<T: InTree>(nodes: &mut Vec<T>, deps: &[(&str, &str)]) {
    let waits = waits(nodes, deps);
    if waits.iter().all(|(a, b)| a < b) {
        return;
    }
    let mut kids: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        if let Some(p) = n.parent() {
            kids.entry(p).or_default().push(i);
        }
    }
    // Which task goes to each place; those of one parent share out the places they had.
    let mut from: Vec<usize> = (0..nodes.len()).collect();
    for places in kids.values() {
        for (&place, task) in places.iter().zip(firsts_first(places, &waits)) {
            from[place] = task;
        }
    }
    let mut old: Vec<Option<T>> = nodes.drain(..).map(Some).collect();
    nodes.extend(from.into_iter().filter_map(|i| old[i].take()));
}

/// Who waits for whom among the subtasks of one task, as (first, then) indices. A wait between
/// tasks further down in two of them is one between those two.
fn waits<T: InTree>(nodes: &[T], deps: &[(&str, &str)]) -> Vec<(usize, usize)> {
    let at: HashMap<&str, usize> = (nodes.iter().enumerate())
        .map(|(i, n)| (n.id(), i))
        .collect();
    // From the main task down to the task itself.
    let line = |id: &str| {
        let mut out = Vec::new();
        let mut up = at.get(id).copied();
        // A loop in bad data must end.
        while let Some(i) = up.filter(|_| out.len() < 64) {
            out.push(i);
            let parent = nodes[i].parent();
            up = parent.and_then(|p| at.get(p)).copied();
        }
        out.reverse();
        out
    };
    (deps.iter())
        .filter_map(|(first, then)| {
            let (a, b) = (line(first), line(then));
            let (&x, &y) = a.iter().zip(&b).find(|(x, y)| x != y)?;
            let same = nodes[x].parent().is_some() && nodes[x].parent() == nodes[y].parent();
            same.then_some((x, y))
        })
        .collect()
}

/// `kids` as they stand, but none before one it waits for by `waits` (first, then).
#[must_use]
pub fn firsts_first(kids: &[usize], waits: &[(usize, usize)]) -> Vec<usize> {
    let place: HashMap<usize, usize> = kids.iter().enumerate().map(|(p, &k)| (k, p)).collect();
    let mut held = vec![0_usize; kids.len()];
    let mut then: Vec<Vec<usize>> = vec![Vec::new(); kids.len()];
    for (a, b) in waits {
        if let (Some(&a), Some(&b)) = (place.get(a), place.get(b)) {
            held[b] += 1;
            then[a].push(b);
        }
    }
    let mut left: BTreeSet<usize> = (0..kids.len()).collect();
    let mut free: BTreeSet<usize> = left.iter().copied().filter(|&p| held[p] == 0).collect();
    let mut out = Vec::with_capacity(kids.len());
    // Those that wait in a circle (bad data) come last, as they are.
    while let Some(p) = free.pop_first().or_else(|| left.first().copied()) {
        left.remove(&p);
        out.push(kids[p]);
        for &b in &then[p] {
            held[b] = held[b].saturating_sub(1);
            if held[b] == 0 && left.contains(&b) {
                free.insert(b);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ordered(tasks: &[(&str, Option<&str>)], deps: &[(&str, &str)]) -> String {
        let mut nodes: Vec<Node> = (tasks.iter())
            .map(|(id, parent)| serde_json::from_value(json!({"id": id, "parentId": parent})))
            .collect::<Result<_, _>>()
            .unwrap();
        subtasks(&mut nodes, deps);
        let ids: Vec<_> = nodes.iter().map(|n| n.id.as_str()).collect();
        ids.join(" ")
    }

    const FLAT: [(&str, Option<&str>); 5] = [
        ("m", None),
        ("a", Some("m")),
        ("b", Some("m")),
        ("c", Some("m")),
        ("x", Some("m")),
    ];

    #[test]
    fn what_others_wait_for_stands_first() {
        let on_x = [("x", "a"), ("x", "b"), ("x", "c")];
        assert_eq!(ordered(&FLAT, &on_x), "m x a b c");
    }

    #[test]
    fn a_given_order_stays_where_nothing_speaks_against_it() {
        assert_eq!(ordered(&FLAT, &[]), "m a b c x");
        assert_eq!(ordered(&FLAT, &[("a", "x"), ("b", "c")]), "m a b c x");
        assert_eq!(ordered(&FLAT, &[("x", "b")]), "m a c x b");
        // Waiting in a circle is bad data, and nobody gets lost.
        assert_eq!(ordered(&FLAT, &[("a", "b"), ("b", "a")]), "m c x a b");
    }

    #[test]
    fn a_wait_deeper_down_orders_the_tasks_above_and_main_tasks_stay() {
        let tasks = [
            ("m", None),
            ("a", Some("m")),
            ("a1", Some("a")),
            ("b", Some("m")),
            ("b1", Some("b")),
            ("n", None),
        ];
        assert_eq!(ordered(&tasks, &[("b1", "a1")]), "m b a1 a b1 n");
        assert_eq!(ordered(&tasks, &[("n", "m")]), "m a a1 b b1 n");
    }
}
