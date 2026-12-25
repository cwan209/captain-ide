//! The shape of a plan. The guide asked for layers, and leaders still handed in seven tasks in one
//! row, which the person sent back twice (Luke 12/24); then a limit of four made them wrap the same
//! six tasks into one more layer, and the split felt forced (Luke 12/25). So each of these is said
//! once and never held against a leader that has a reason: too many side by side, and tasks that
//! only wait one for the other and gain nothing from being apart.

use std::collections::{BTreeMap, HashMap, HashSet};

use captain_core::domains::tasks::{TaskTree, TaskTreeParams};
use captain_core::{Core, TaskDep, TaskNode, TaskPhase};
use captain_protocol::CaptainError;

use super::is_live_node;
use crate::run_control::short_id;

/// As many as one level of a plan has without a second look.
const SIDE_BY_SIDE: usize = 6;

/// A row of this many that wait one for the other is worth a second look.
const IN_A_ROW: usize = 4;

/// This many tasks at the start of a plan with nothing beside them are worth a second look.
const ALONE: usize = 3;

/// The live drafts right under each task of the plan that has any, with that task.
type Rows<'a> = Vec<(&'a TaskNode, Vec<&'a TaskNode>)>;

fn rows(nodes: &[TaskNode]) -> Rows<'_> {
    let mut under: HashMap<&str, Vec<&TaskNode>> = HashMap::new();
    for n in nodes {
        if is_live_node(n)
            && !n.task.is_option
            && n.task.phase == TaskPhase::Draft
            && let Some(above) = n.task.parent_id.as_deref()
        {
            under.entry(above).or_default().push(n);
        }
    }
    nodes
        .iter()
        .filter_map(|n| Some((n, under.remove(n.task.id.as_str())?)))
        .collect()
}

fn plan(c: &Core, root_id: &str) -> Result<TaskTree, CaptainError> {
    c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })
}

/// One sentence for each row of subtasks that wait one for the other. It may be right, which only
/// the leader can tell, so it is worth saying once and no reason to hold a plan back twice.
pub(super) fn one_by_one(c: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
    let tree = plan(c, root_id)?;
    let mut out = Vec::new();
    for (above, row) in rows(&tree.nodes) {
        let chain = longest(&row, &tree.deps);
        if chain.len() == row.len() && one_worker_could(&tree.nodes, above, &row) {
            out.push(maybe_one(above, &row, &chain));
            continue;
        }
        if chain.len() < IN_A_ROW {
            continue;
        }
        out.push(format!(
            "Under \"{}\", {} subtasks wait one for the other ({}). Look at each wait again: it needs a reason, that the task uses the other one's result or that both change the same code. Where there is none, take it out (`capi task unblock <first> <second>`) and let the task wait only for what it uses, so that the others run at the same time. Where there is one, say it in the brief of the task that waits; a plan submitted again with these waits is taken.",
            above.task.title,
            chain.len(),
            names(&chain),
        ));
    }
    Ok(out)
}

/// The row is all there is under `above`, each does its work itself, and none is a PR of its own:
/// then nothing but its size speaks for a split.
fn one_worker_could(nodes: &[TaskNode], above: &TaskNode, row: &[&TaskNode]) -> bool {
    let under = |id: &str| {
        (nodes.iter())
            .filter(|n| is_live_node(n) && n.task.parent_id.as_deref() == Some(id))
            .count()
    };
    above.task.pr_per_subtask != Some(true)
        && under(&above.task.id) == row.len()
        && row.iter().all(|n| under(&n.task.id) == 0)
}

fn maybe_one(above: &TaskNode, row: &[&TaskNode], chain: &[&TaskNode]) -> String {
    let what = match row {
        [only] => format!(
            "\"{}\" has a single subtask, \"{}\"",
            above.task.title, only.task.title
        ),
        _ => format!(
            "Under \"{}\" nothing runs side by side: its {} subtasks wait one for the other ({})",
            above.task.title,
            row.len(),
            names(chain)
        ),
    };
    let or = if row.len() > 1 {
        "Or a wait is not needed: take it out (`capi task unblock <first> <second>`). "
    } else {
        ""
    };
    format!(
        "{what}. Would one worker do that in one go? Then make it one task with the steps in its brief: write them into the brief of \"{}\" and take its subtasks out (`capi task set <subtask> --intent cancelled --expect-version <v>`). {or}It is right as it is when the work is too much for one worker, when a step needs another model, or when the person asked for these steps: say which in the submit note, in one sentence. A plan submitted again with them is taken.",
        above.task.title
    )
}

/// A plan whose first tasks run one after the other because whole parts wait for a whole part: one
/// agent worked on 20 tasks while the skeleton was all that most of them needed (Luke 12/25). It
/// may be right, so it is said once too.
pub(super) fn one_at_a_time(c: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
    let tree = plan(c, root_id)?;
    let parts: HashSet<&str> = (tree.nodes.iter())
        .filter(|n| is_live_node(n) && !n.task.is_option)
        .filter_map(|n| n.task.parent_id.as_deref())
        .collect();
    let mut batches: BTreeMap<i64, Vec<&TaskNode>> = BTreeMap::new();
    for n in &tree.nodes {
        if is_live_node(n)
            && !n.task.is_option
            && n.task.phase == TaskPhase::Draft
            && !parts.contains(n.task.id.as_str())
            && let Some(wave) = n.wave
        {
            batches.entry(wave).or_default().push(n);
        }
    }
    let alone: Vec<&TaskNode> = (batches.values())
        .take_while(|b| b.len() == 1)
        .flatten()
        .copied()
        .collect();
    let title = |id: &str| {
        let n = tree.nodes.iter().find(|n| n.task.id == id);
        n.map(|n| format!("\"{}\"", n.task.title))
    };
    let whole: Vec<String> = (tree.deps.iter())
        .filter(|d| parts.contains(d.blocker_id.as_str()))
        .filter_map(|d| {
            Some(format!(
                "{} for {}",
                title(&d.blocked_id)?,
                title(&d.blocker_id)?
            ))
        })
        .collect();
    // A plan that is one row to its end has nothing that could run beside it.
    if alone.len() < ALONE || alone.len() == batches.len() || whole.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "Only one agent can work at first: {} run one after the other with nothing beside them, and these wait for a whole part: {}. Look at each of those waits again: which one task in there does the work really use? Where it is not all of it, take the wait out (`capi task unblock <first> <second>`) and block each task on the one it uses, across parts too (`capi task block <first> <second>`): it starts with that work as soon as it is done. Waits that are needed stay; a plan submitted again with them is taken.",
        names(&alone),
        whole.join(", "),
    )])
}

/// The longest row in `tasks` where each waits for the one before.
fn longest<'a>(tasks: &[&'a TaskNode], deps: &[TaskDep]) -> Vec<&'a TaskNode> {
    let mut best: HashMap<&str, Vec<&'a TaskNode>> = HashMap::new();
    // A row is at most as long as there are tasks, so this many rounds settle it, a circle too.
    for _ in tasks {
        for t in tasks {
            let before = (deps.iter())
                .filter(|d| d.blocked_id == t.task.id)
                .filter_map(|d| best.get(d.blocker_id.as_str()))
                .filter(|row| row.iter().all(|x| x.task.id != t.task.id))
                .max_by_key(|row| row.len());
            let mut row = before.cloned().unwrap_or_default();
            row.push(t);
            if best
                .get(t.task.id.as_str())
                .is_none_or(|b| b.len() < row.len())
            {
                best.insert(&t.task.id, row);
            }
        }
    }
    best.into_values().max_by_key(Vec::len).unwrap_or_default()
}

fn names(row: &[&TaskNode]) -> String {
    let names: Vec<String> = (row.iter())
        .map(|n| format!("\"{}\"", n.task.title))
        .collect();
    names.join(", ")
}

/// One sentence for each task of the plan with too many drafts right under it, with the way out.
/// Tasks that run already are not the plan's to group, and options are picked from, not read as one.
pub(super) fn too_wide(c: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
    let tree = plan(c, root_id)?;
    Ok(rows(&tree.nodes)
        .iter()
        .filter(|(_, row)| row.len() > SIDE_BY_SIDE)
        .map(|(above, row)| said(above, row))
        .collect())
}

fn said(above: &TaskNode, row: &[&TaskNode]) -> String {
    let id = short_id(&above.task.id);
    let prs = if above.task.pr_per_subtask == Some(true) {
        " Each of them keeps its own PR: turn it on for the part before you move them (`capi task set <part> --pr-per-subtask --expect-version <v>`)."
    } else {
        ""
    };
    format!(
        "\"{}\" has {} subtasks side by side ({}). Look whether some of them reach one result together that has a name of its own; those are easier to read as a part. Make each part with `capi task new \"<what is true once it is done>\" --parent {id} --brief \"…\" --acceptance \"…\"`, then move its subtasks under it with `capi task move <subtask> <part> --expect-version <v>`; what they wait for stays as it is.{prs} Look, too, whether two of them are one worker's work. If they have nothing in common, or the person asked for it this way, leave them and submit again with a note that says why in one sentence: that goes through.",
        above.task.title,
        row.len(),
        names(row),
    )
}

#[cfg(test)]
mod tests {
    use captain_core::Task;
    use captain_core::domains::tasks::AddDepParams;
    use serde_json::json;

    use super::{one_at_a_time, one_by_one, too_wide};
    use crate::store::Store;
    use crate::testkit::{create, runtime_at, store};

    fn drafts(store: &Store, parent: &Task, n: usize, more: &serde_json::Value) -> Vec<Task> {
        let one = |i: usize| {
            let mut p = json!({"title": format!("t{i}"), "parentId": parent.id, "phase": "draft"});
            for (k, v) in more.as_object().unwrap() {
                p[k] = v.clone();
            }
            create(store, p)
        };
        (1..=n).map(one).collect()
    }

    #[test]
    fn more_than_six_side_by_side_are_looked_at_on_any_level() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&runtime_at(dir.path()));
        let root = create(
            &store,
            json!({"title": "root", "phase": "draft", "prPerSubtask": true}),
        );
        let wide = || store.query(|c| too_wide(c, &root.id)).unwrap();
        let first = drafts(&store, &root, 6, &json!({}));
        assert!(wide().is_empty());
        drafts(&store, &first[0], 7, &json!({}));
        let said = wide();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("\"t1\" has 7 subtasks side by side (\"t1\", \"t2\""));
        assert!(!said[0].contains("own PR"));
        drafts(&store, &root, 1, &json!({}));
        assert_eq!(wide().len(), 2);
        assert!(wide()[0].contains("Each of them keeps its own PR"));
    }

    #[test]
    fn options_and_running_tasks_do_not_count() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&runtime_at(dir.path()));
        let root = create(&store, json!({"title": "root", "phase": "draft"}));
        drafts(&store, &root, 4, &json!({}));
        drafts(&store, &root, 4, &json!({"phase": "approved"}));
        assert!(store.query(|c| too_wide(c, &root.id)).unwrap().is_empty());
        let picked = create(&store, json!({"title": "choose", "phase": "draft"}));
        drafts(&store, &picked, 7, &json!({"option": true}));
        assert!(store.query(|c| too_wide(c, &picked.id)).unwrap().is_empty());
    }

    #[test]
    fn four_that_wait_one_for_the_other_are_named_in_that_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&runtime_at(dir.path()));
        let root = create(&store, json!({"title": "root", "phase": "draft"}));
        let t = drafts(&store, &root, 5, &json!({}));
        let wait = |first: usize, then: usize| {
            let p: AddDepParams = serde_json::from_value(
                json!({"blockerId": t[first - 1].id, "blockedId": t[then - 1].id}),
            )
            .unwrap();
            store
                .command_as("user", |c, ctx| c.task_add_dep(ctx, &p))
                .unwrap();
        };
        let said = || store.query(|c| one_by_one(c, &root.id)).unwrap();
        // One after the other, then three at once that all use the second.
        for (first, then) in [(4, 2), (2, 1), (2, 3), (2, 5)] {
            wait(first, then);
        }
        assert!(said().is_empty());
        wait(1, 3);
        let one = said();
        assert_eq!(one.len(), 1, "{one:?}");
        assert!(
            one[0].contains("4 subtasks wait one for the other (\"t4\", \"t2\", \"t1\", \"t3\")")
        );
    }

    /// Luke 12/25: "强行拆的感觉". Neighbours that only wait for each other were often one work.
    #[test]
    fn steps_that_one_worker_could_do_are_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&runtime_at(dir.path()));
        let root = create(&store, json!({"title": "root", "phase": "draft"}));
        let t = drafts(&store, &root, 1, &json!({}));
        let said = |id: &str| store.query(|c| one_by_one(c, id)).unwrap();
        assert!(said(&root.id)[0].starts_with("\"root\" has a single subtask, \"t1\". Would"));
        let two = drafts(&store, &t[0], 2, &json!({}));
        assert!(said(&root.id).is_empty(), "they can run at the same time");
        let p: AddDepParams =
            serde_json::from_value(json!({"blockerId": two[1].id, "blockedId": two[0].id}))
                .unwrap();
        store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &p))
            .unwrap();
        let one = said(&root.id);
        assert_eq!(one.len(), 1, "{one:?}");
        assert!(one[0].contains("its 2 subtasks wait one for the other (\"t2\", \"t1\")"));

        // PRs that the person reads one by one are a reason.
        let prs = create(
            &store,
            json!({"title": "prs", "phase": "draft", "prPerSubtask": true}),
        );
        drafts(&store, &prs, 1, &json!({}));
        assert!(said(&prs.id).is_empty());
    }

    /// Luke's plan of 12/25 in small: a base of three steps in a row, two parts that wait for it.
    #[test]
    fn parts_that_wait_for_a_whole_part_behind_a_row_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&runtime_at(dir.path()));
        let root = create(&store, json!({"title": "root", "phase": "draft"}));
        let part = |title: &str| {
            let p = json!({"title": title, "parentId": root.id, "phase": "draft"});
            create(&store, p)
        };
        let wait = |first: &Task, then: &Task| {
            let p: AddDepParams =
                serde_json::from_value(json!({"blockerId": first.id, "blockedId": then.id}))
                    .unwrap();
            store
                .command_as("user", |c, ctx| c.task_add_dep(ctx, &p))
                .unwrap();
        };
        let (base, pages, desk) = (part("base"), part("pages"), part("desk"));
        let steps = drafts(&store, &base, 3, &json!({}));
        let page = drafts(&store, &pages, 2, &json!({}));
        drafts(&store, &desk, 2, &json!({}));
        wait(&steps[0], &steps[1]);
        wait(&steps[1], &steps[2]);
        wait(&base, &desk);
        // The pages need the first step only.
        for p in &page {
            wait(&steps[0], p);
        }
        let said = || store.query(|c| one_at_a_time(c, &root.id)).unwrap();
        assert!(said().is_empty());

        wait(&base, &pages);
        let one = said();
        assert_eq!(one.len(), 1, "{one:?}");
        assert!(one[0].contains("first: \"t1\", \"t2\", \"t3\" run one after"));
        assert!(one[0].contains("\"pages\" for \"base\""), "{one:?}");
    }
}
