//! Which model and effort a task's runs get. What the person chose, on the task or above it, wins
//! over everything (desktop dogfood #604: the person picked haiku for the root and every subtask ran
//! on the default). So does what Captain put on the draft of a whole plan: it gives that no size, so
//! the person named it in the chat. What an agent chose is the size of that one task (Luke 12/24), so it holds for
//! that task's worker only: a follow-up under a one-command task is not a one-command task, and
//! neither is leading it. Read at run start, so a choice made on the root after the plan was written
//! still reaches its tree.

use captain_adapters::AgentRole;
use captain_adapters::pick::can_be;
use captain_core::{Core, Event, RunRole, Task};
use captain_protocol::{CaptainError, Role};

use super::decided::events;
use crate::store::Store;

/// Deeper than any real tree: a cycle in bad data must not hang a run start.
const MAX_DEPTH: usize = 64;

/// The model and the effort for a `role` run of `task`, each on its own; `None` is the default.
pub fn model_and_effort(
    store: &Store,
    task: &Task,
    role: RunRole,
) -> Result<(Option<String>, Option<String>), CaptainError> {
    store.query(|c| {
        let mut line = vec![task.clone()];
        while let Some(id) = line.last().and_then(|t| t.parent_id.clone()) {
            if line.len() > MAX_DEPTH {
                break;
            }
            line.push(c.task_row(&id)?);
        }
        let sized = role != RunRole::Leader;
        // A model for the work that cannot lead it: the leader keeps the default.
        let model = pick(c, &line, "model", sized, |t| t.model.as_ref())?
            .filter(|m| sized || can_be(m, AgentRole::Leader));
        let effort = pick(c, &line, "effort", sized, |t| t.effort.as_ref())?;
        Ok((model, effort))
    })
}

/// The model of a subtask that a leader makes without naming one. It used to run on the default,
/// the dearest: in a real tree two pages of a website did, because their leader forgot to name one
/// (12/25). Captain's sizing skill, which the person may edit, leaves it off for hard work. Hard work is named as such. It is set when the task is made, so the plan shows it, and
/// tasks planned before, where no model meant hard work, keep the default.
pub(super) fn ordinary(by: Role, default_model: &str) -> Option<String> {
    (by == Role::Leader && default_model.contains("opus")).then(|| "sonnet".to_owned())
}

/// The nearest value the person set on `line` (a task, then those above it); else, when `sized`, the
/// task's own.
fn pick(
    c: &Core,
    line: &[Task],
    field: &str,
    sized: bool,
    get: impl Fn(&Task) -> Option<&String>,
) -> Result<Option<String>, CaptainError> {
    for task in line {
        if let Some(value) = get(task)
            && !is_size(c, &task.id, field)?
        {
            return Ok(Some(value.clone()));
        }
    }
    Ok(line.first().filter(|_| sized).and_then(get).cloned())
}

/// Whether an agent chose the value `field` has now by the size of the task, not the person.
fn is_size(c: &Core, task_id: &str, field: &str) -> Result<bool, CaptainError> {
    // `task.created` holds the whole task, `task.updated` what changed.
    let sets = |e: &Event| {
        let new = e.payload.get("after").or_else(|| e.payload.get("task"));
        new.and_then(|v| v.get(field)).is_some_and(|v| !v.is_null())
    };
    let plan = |e: &Event| {
        e.payload
            .get("task")
            .is_some_and(|t| t["phase"] == "draft" && t["parentId"].is_null())
    };
    let all = events(c, "task", task_id, 10_000)?;
    let Some(last) = all.iter().rev().find(|e| sets(e)) else {
        return Ok(false);
    };
    Ok(last.actor.starts_with("run:")
        || (last.actor == "captain" && !all.first().is_some_and(plan)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::CallOptions;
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
        let got = model_and_effort(&h.store, &leaf, RunRole::Worker).unwrap();
        assert_eq!(got, (Some("haiku".into()), Some("low".into())));
        let own = create(
            &h,
            json!({"title": "o", "brief": "b", "parentId": mid.id, "model": "opus"}),
        )
        .await;
        let got = model_and_effort(&h.store, &own, RunRole::Worker).unwrap();
        assert_eq!(got, (Some("opus".into()), Some("low".into())));
        // Codex does the work and cannot lead it.
        let codex = create(
            &h,
            json!({"title": "c", "brief": "b", "model": "gpt-6.2-sol"}),
        )
        .await;
        let of = |role| model_and_effort(&h.store, &codex, role).unwrap().0;
        assert_eq!(of(RunRole::Worker).as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(of(RunRole::Leader), None);
        let alone = create(&h, json!({"title": "a", "brief": "b"})).await;
        assert_eq!(
            model_and_effort(&h.store, &alone, RunRole::Worker).unwrap(),
            (None, None)
        );
    }

    /// Luke 12/24: a one-command task on haiku must not pull the next task under it down.
    #[tokio::test]
    async fn an_agents_choice_is_for_that_tasks_worker_only() {
        let h = Harness::new(true).await;
        let captain = h.agent(RunRole::Captain, None);
        let by_captain = async |p: serde_json::Value| -> Task {
            let out = h
                .call_as(&captain, "task.create", p, CallOptions::default())
                .await
                .unwrap();
            serde_json::from_value(out["task"].clone()).unwrap()
        };
        let set = |s: &str| Some(s.to_owned());
        let light =
            by_captain(json!({"title": "a", "brief": "b", "phase": "approved", "model": "haiku", "effort": "low"})).await;
        let next = by_captain(json!({"title": "n", "brief": "b", "parentId": light.id})).await;
        let of = |t: &Task, role| model_and_effort(&h.store, t, role).unwrap();
        assert_eq!(of(&light, RunRole::Worker), (set("haiku"), set("low")));
        assert_eq!(of(&light, RunRole::Leader), (None, None));
        assert_eq!(of(&next, RunRole::Worker), (None, None));

        // The person's word on the tree beats a size an agent gave.
        let root = create(&h, json!({"title": "r", "brief": "b", "model": "opus"})).await;
        let sub = by_captain(
            json!({"title": "s", "brief": "b", "parentId": root.id, "model": "haiku", "effort": "low"}),
        )
        .await;
        assert_eq!(of(&sub, RunRole::Worker), (set("opus"), set("low")));
        let p = json!({"id": sub.id, "expectVersion": sub.version, "patch": {"model": "sonnet"}});
        let own: Task =
            serde_json::from_value(h.ok("task.update", p).await["task"].clone()).unwrap();
        assert_eq!(of(&own, RunRole::Worker), (set("sonnet"), set("low")));
    }

    #[tokio::test]
    async fn a_subtask_a_leader_makes_without_a_model_is_ordinary_work() {
        let h = Harness::new(true).await;
        let root = create(&h, json!({"title": "r", "brief": "b", "phase": "draft"})).await;
        let l = h.agent(RunRole::Leader, Some(&root.id));
        let make = async |p: serde_json::Value| -> Task {
            let out = h.call_as(&l, "task.create", p, CallOptions::default());
            serde_json::from_value(out.await.unwrap()["task"].clone()).unwrap()
        };
        let plain = make(json!({"title": "a", "brief": "b", "parentId": root.id})).await;
        assert_eq!(plain.model.as_deref(), Some("sonnet"));
        let hard =
            make(json!({"title": "c", "brief": "b", "parentId": root.id, "model": "opus"})).await;
        assert_eq!(hard.model.as_deref(), Some("opus"));
        let own = create(&h, json!({"title": "d", "brief": "b", "parentId": root.id})).await;
        assert_eq!(own.model, None);
        // The person's word on the tree still wins, given later too.
        let p = json!({"id": root.id, "expectVersion": root.version, "patch": {"model": "haiku"}});
        h.ok("task.update", p).await;
        let got = model_and_effort(&h.store, &plain, RunRole::Worker).unwrap();
        assert_eq!(got.0.as_deref(), Some("haiku"));
        assert_eq!(ordinary(Role::Leader, "gpt-5"), None);
    }

    /// "Do all of this on sonnet": Captain puts that on the draft of the plan.
    #[tokio::test]
    async fn what_captain_puts_on_a_plan_is_the_persons_word() {
        let h = Harness::new(true).await;
        let captain = h.agent(RunRole::Captain, None);
        let p = json!({"title": "p", "brief": "b", "model": "sonnet"});
        let out = h.call_as(&captain, "task.create", p, CallOptions::default());
        let plan: Task = serde_json::from_value(out.await.unwrap()["task"].clone()).unwrap();
        let part = create(&h, json!({"title": "q", "brief": "b", "parentId": plan.id})).await;
        let sonnet = (Some("sonnet".to_owned()), None);
        let of = |t: &Task, role| model_and_effort(&h.store, t, role).unwrap();
        assert_eq!(of(&plan, RunRole::Leader), sonnet);
        assert_eq!(of(&part, RunRole::Worker), sonnet);
    }
}
