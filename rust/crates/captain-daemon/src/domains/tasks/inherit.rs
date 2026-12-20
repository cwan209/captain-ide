//! A subtask runs on the model and effort its tree was given unless it sets its own (desktop
//! dogfood #604: the person picked haiku for the root and every subtask ran on the default). Read
//! at run start, so a choice made on the root after the plan was written still reaches its tree.

use captain_core::Task;
use captain_protocol::CaptainError;

use crate::store::Store;

/// Deeper than any real tree: a cycle in bad data must not hang a run start.
const MAX_DEPTH: usize = 64;

/// The nearest model and the nearest effort set on `task` or its ancestors, each on its own.
pub fn model_and_effort(
    store: &Store,
    task: &Task,
) -> Result<(Option<String>, Option<String>), CaptainError> {
    let (mut model, mut effort) = (task.model.clone(), task.effort.clone());
    let mut parent = task.parent_id.clone();
    let mut depth = 0;
    while let Some(id) = parent.filter(|_| model.is_none() || effort.is_none()) {
        depth += 1;
        if depth > MAX_DEPTH {
            break;
        }
        let p = store.query(|c| c.task_get(&id))?.task.task;
        if model.is_none() {
            model.clone_from(&p.model);
        }
        if effort.is_none() {
            effort.clone_from(&p.effort);
        }
        parent = p.parent_id;
    }
    Ok((model, effort))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;
    use serde_json::json;

    async fn create(h: &Harness, p: serde_json::Value) -> Task {
        serde_json::from_value(h.ok("task.create", p).await["task"].clone()).unwrap()
    }

    #[tokio::test]
    async fn the_nearest_model_and_effort_win_each_on_its_own() {
        let h = Harness::new(true).await;
        let root = create(
            &h,
            json!({"title": "r", "brief": "b", "model": "haiku", "effort": "high"}),
        )
        .await;
        let mid = create(
            &h,
            json!({"title": "m", "brief": "b", "parentId": root.id, "effort": "low"}),
        )
        .await;
        let leaf = create(&h, json!({"title": "l", "brief": "b", "parentId": mid.id})).await;
        let got = model_and_effort(&h.store, &leaf).unwrap();
        assert_eq!(got, (Some("haiku".into()), Some("low".into())));
        let own = create(
            &h,
            json!({"title": "o", "brief": "b", "parentId": mid.id, "model": "opus"}),
        )
        .await;
        let got = model_and_effort(&h.store, &own).unwrap();
        assert_eq!(got, (Some("opus".into()), Some("low".into())));
        let alone = create(&h, json!({"title": "a", "brief": "b"})).await;
        assert_eq!(model_and_effort(&h.store, &alone).unwrap(), (None, None));
    }
}
