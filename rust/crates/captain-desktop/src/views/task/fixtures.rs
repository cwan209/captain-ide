//! Small trees for the task page's tests.

use crate::store::model::{Data, Dep, Node, Run};

pub fn node(id: &str, parent: Option<&str>) -> Node {
    Node {
        id: id.into(),
        title: format!("任务{id}"), // lang: as-is
        parent_id: parent.map(Into::into),
        display_state: "todo".into(),
        intent: "todo".into(),
        phase: "approved".into(),
        version: 3,
        ..Node::default()
    }
}

/// ```text
/// t_1 ─┬─ t_2 ── t_4
///      └─ t_3
/// ```
pub fn tree() -> Data {
    Data {
        nodes: vec![
            node("t_1", None),
            node("t_2", Some("t_1")),
            node("t_4", Some("t_2")),
            node("t_3", Some("t_1")),
        ],
        ..Data::default()
    }
}

/// `task` gets a live run `id` on `model`, made its current run.
pub fn with_run(d: &mut Data, task: &str, id: &str, model: &str) {
    d.runs.insert(
        id.into(),
        Run {
            id: id.into(),
            task_id: Some(task.into()),
            state: "working".into(),
            role: "worker".into(),
            model: model.into(),
            ..Run::default()
        },
    );
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == task) {
        n.current_run_id = Some(id.into());
    }
}

pub fn dep(first: &str, then: &str) -> Dep {
    Dep {
        blocker_id: first.into(),
        blocked_id: then.into(),
        ..Default::default()
    }
}

pub fn get<'a>(d: &'a Data, id: &str) -> &'a Node {
    d.nodes
        .iter()
        .find(|n| n.id == id)
        .unwrap_or_else(|| unreachable!("no {id}"))
}
