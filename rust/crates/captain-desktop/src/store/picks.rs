//! Evals that are over and wait for the person to pick a version. The daemon opens no ask for one,
//! yet the task goes nowhere until then, so the app makes the ask itself: every place that shows or
//! counts what waits on the person then has it (walk-through 12/23: only a grey ring said so).

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use super::model::{Ask, Data};

/// The kind of these asks. No daemon call knows them.
pub const KIND: &str = "trial_pick";

/// A row of `trial.list`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Row {
    pub id: String,
    pub task_id: String,
    pub state: String,
    pub ended_at: Option<String>,
}

/// The newest eval of each task, where it is over with nothing picked. An older one was replaced by
/// running the task's next, unless the person picked from it: then the newer one only compares, and
/// the daemon refuses a pick.
#[must_use]
pub fn over(rows: Vec<Row>) -> Vec<Row> {
    let picked: HashSet<String> = rows
        .iter()
        .filter(|r| r.state == "picked")
        .map(|r| r.task_id.clone())
        .collect();
    let mut newest: HashMap<String, Row> = HashMap::new();
    for row in rows {
        match newest.get(&row.task_id) {
            // The ids are uuidv7: later ones are greater.
            Some(have) if have.id >= row.id => {}
            _ => {
                newest.insert(row.task_id.clone(), row);
            }
        }
    }
    let mut out: Vec<Row> = newest
        .into_values()
        .filter(|r| r.state == "done" && !picked.contains(&r.task_id))
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[must_use]
pub fn ask(row: Row) -> Ask {
    Ask {
        id: format!("pick-{}", row.id),
        task_id: Some(row.task_id),
        kind: KIND.to_owned(),
        state: "open".to_owned(),
        created_at: row.ended_at,
        ..Ask::default()
    }
}

impl Data {
    /// The eval of `task` is over and nothing is picked from it.
    #[must_use]
    pub fn waits_for_pick(&self, task: &str) -> bool {
        self.asks()
            .any(|a| a.kind == KIND && a.task_id.as_deref() == Some(task))
    }
}

/// Nothing waits on `a`, one of these asks, any more: its task is over or gone, or the person
/// started it without a pick.
pub(super) fn is_past(d: &Data, a: &Ask) -> bool {
    a.kind == KIND
        && a.task_id
            .as_deref()
            .and_then(|t| d.node(t))
            .is_none_or(|n| {
                n.archived_at.is_some()
                    || matches!(n.display_state.as_str(), "done" | "cancelled" | "archived")
                    || n.current_run_id
                        .as_deref()
                        .is_some_and(|run| later(run, &a.id))
            })
}

/// Whether the run `run` began after the eval `ask` is about. Both ids end in a uuidv7, so the
/// later one is greater. A task's current run is never a version's, but it can be an attempt that
/// failed before the eval.
fn later(run: &str, ask: &str) -> bool {
    let uuid = |id: &str| id.rsplit('_').next().unwrap_or_default().to_owned();
    uuid(run) > uuid(ask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::Node;

    fn row(id: &str, task: &str, state: &str) -> Row {
        Row {
            id: id.into(),
            task_id: task.into(),
            state: state.into(),
            ended_at: None,
        }
    }

    #[test]
    fn the_newest_eval_of_a_task_waits_once_it_is_over() {
        let rows = vec![
            row("tr_7", "t_d", "done"),
            row("tr_6", "t_d", "picked"),
            row("tr_5", "t_c", "stopped"),
            row("tr_4", "t_b", "picked"),
            row("tr_3", "t_b", "done"),
            row("tr_2", "t_a", "done"),
            row("tr_1", "t_a", "done"),
        ];
        let ids: Vec<String> = over(rows).into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["tr_2"]);
    }

    #[test]
    fn it_counts_until_its_task_is_over() {
        let mut d = Data {
            nodes: vec![Node {
                id: "t_a".into(),
                display_state: "todo".into(),
                ..Node::default()
            }],
            picks: vec![ask(row("tr_2", "t_a", "done"))],
            ..Data::default()
        };
        assert_eq!(d.asks().count(), 1);
        d.nodes[0].display_state = "cancelled".into();
        assert_eq!(d.asks().count(), 0);
        d.nodes.clear();
        assert_eq!(d.asks().count(), 0);
    }

    #[test]
    fn a_run_of_its_own_after_the_eval_ends_the_wait() {
        let mut d = Data {
            nodes: vec![Node {
                id: "t_a".into(),
                display_state: "failed".into(),
                current_run_id: Some("r_01a1".into()),
                ..Node::default()
            }],
            picks: vec![ask(row("tr_01a2", "t_a", "done"))],
            ..Data::default()
        };
        // It failed before the eval, which was run because of it.
        assert_eq!(d.asks().count(), 1);
        d.nodes[0].current_run_id = Some("r_01a3".into());
        assert_eq!(d.asks().count(), 0);
    }
}
