//! Which model and effort a task's runs get. What the person chose, on the task or above it, wins
//! over everything (desktop dogfood #604: the person picked haiku for the root and every subtask ran
//! on the default). So does what Captain put on the draft of a whole plan: it gives that no size, so
//! the person named it in the chat. What an agent chose is the size of that one task (Luke 12/24), so it holds for
//! that task's worker only: a follow-up under a one-command task is not a one-command task, and
//! neither is leading it. Read at run start, so a choice made on the root after the plan was written
//! still reaches its tree. Where nobody chose, the person's choice for the role holds
//! ([`super::role_models`]).

use captain_adapters::pick::{agent_of, can_be};
use captain_core::{Core, Event, RunRole, Task};
use captain_protocol::{CaptainError, Role};

use super::decided::events;
use super::role_models::{ANY_CLAUDE, ROLES, chosen, unless_begun};
use crate::config::DaemonConfig;
use crate::domains::programs::Programs;
use crate::runtime::Runtime;
use crate::store::Store;

/// Deeper than any real tree: a cycle in bad data must not hang a run start.
const MAX_DEPTH: usize = 64;

/// The model and the effort for a `role` run of `task`, each on its own; `None` is the default.
pub async fn model_and_effort(
    rt: &Runtime,
    store: &Store,
    task: &Task,
    role: RunRole,
) -> Result<(Option<String>, Option<String>), CaptainError> {
    let found = rt.programs.known(&rt.config).await;
    decided(&rt.config, found, store, task, role)
}

pub(super) fn decided(
    cfg: &DaemonConfig,
    found: Programs,
    store: &Store,
    task: &Task,
    role: RunRole,
) -> Result<(Option<String>, Option<String>), CaptainError> {
    let (named, sized, effort) = store.query(|c| {
        let mut line = vec![task.clone()];
        while let Some(id) = line.last().and_then(|t| t.parent_id.clone()) {
            if line.len() > MAX_DEPTH {
                break;
            }
            line.push(c.task_row(&id)?);
        }
        let works = role != RunRole::Leader;
        let by_person = named(c, &line, "model", |t| t.model.as_ref())?;
        let own = line.first().filter(|_| works);
        let sized = own.and_then(|t| t.model.clone());
        let effort = named(c, &line, "effort", |t| t.effort.as_ref())?
            .or_else(|| own.and_then(|t| t.effort.clone()));
        Ok::<_, CaptainError>((by_person, sized, effort))
    })?;
    // Gemini works and cannot check yet: such a task's check is left to who can.
    let able = |m: &String| ROLES.iter().all(|(_, r, a)| *r != role || can_be(m, *a));
    let (named, sized) = (named.filter(able), sized.filter(able));
    if named.is_some() {
        return Ok((named, effort));
    }
    let model = match (sized, chosen(cfg, found, role)) {
        // An agent sizes with Claude's names; it names Codex only because the person asked for it.
        (Some(size), Some(c))
            if agent_of(&size) != agent_of(ANY_CLAUDE) || agent_of(&c) == agent_of(&size) =>
        {
            Some(size)
        }
        (_, Some(c)) => Some(unless_begun(store, &task.id, role, c)?),
        (size, None) => size,
    };
    Ok((model, effort))
}

/// The model of a subtask that a leader makes without naming one. It used to run on the default,
/// the dearest: in a real tree two pages of a website did, because their leader forgot to name one
/// (12/25). Captain's sizing skill, which the person may edit, leaves it off for hard work. Hard work is named as such. It is set when the task is made, so the plan shows it, and
/// tasks planned before, where no model meant hard work, keep the default.
pub(super) fn ordinary(by: Role, cfg: &DaemonConfig, found: Programs) -> Option<String> {
    // Where the person chose Codex for the work, the plan must not say sonnet.
    let claude = |m: String| agent_of(&m) == agent_of(ANY_CLAUDE);
    (by == Role::Leader
        && cfg.default_model.contains("opus")
        && chosen(cfg, found, RunRole::Worker).is_none_or(claude))
    .then(|| "sonnet".to_owned())
}

/// The effort alone.
pub fn effort(
    cfg: &DaemonConfig,
    store: &Store,
    task: &Task,
    role: RunRole,
) -> Result<Option<String>, CaptainError> {
    Ok(decided(cfg, Programs::default(), store, task, role)?.1)
}

/// The nearest value the person set on `line` (a task, then those above it).
fn named(
    c: &Core,
    line: &[Task],
    field: &str,
    get: impl Fn(&Task) -> Option<&String>,
) -> Result<Option<String>, CaptainError> {
    for task in line {
        if let Some(value) = get(task)
            && !is_size(c, &task.id, field)?
        {
            return Ok(Some(value.clone()));
        }
    }
    Ok(None)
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
        let got = decided(
            &h.rt.config,
            Programs::default(),
            &h.store,
            &leaf,
            RunRole::Worker,
        )
        .unwrap();
        assert_eq!(got, (Some("haiku".into()), Some("low".into())));
        let own = create(
            &h,
            json!({"title": "o", "brief": "b", "parentId": mid.id, "model": "opus"}),
        )
        .await;
        let got = decided(
            &h.rt.config,
            Programs::default(),
            &h.store,
            &own,
            RunRole::Worker,
        )
        .unwrap();
        assert_eq!(got, (Some("opus".into()), Some("low".into())));
        // The person's model is for whoever leads the task too.
        let codex = create(
            &h,
            json!({"title": "c", "brief": "b", "model": "gpt-6.2-sol"}),
        )
        .await;
        let of = |role| {
            decided(&h.rt.config, Programs::default(), &h.store, &codex, role)
                .unwrap()
                .0
        };
        assert_eq!(of(RunRole::Worker).as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(of(RunRole::Leader).as_deref(), Some("gpt-6.2-sol"));
        let alone = create(&h, json!({"title": "a", "brief": "b"})).await;
        assert_eq!(
            decided(
                &h.rt.config,
                Programs::default(),
                &h.store,
                &alone,
                RunRole::Worker
            )
            .unwrap(),
            (None, None)
        );
    }

    #[tokio::test]
    async fn a_program_that_only_works_leads_and_checks_nothing() {
        let h = Harness::new(true).await;
        let p = json!({"title": "g", "brief": "b", "model": "gemini-4-neon", "effort": "high"});
        let task = create(&h, p).await;
        let of = |role| decided(&h.rt.config, Programs::default(), &h.store, &task, role).unwrap();
        let (model, effort) = of(RunRole::Worker);
        assert_eq!(model.as_deref(), Some("gemini-4-neon"));
        for role in [RunRole::Leader, RunRole::Verifier] {
            assert_eq!(of(role), (None, effort.clone()), "{role:?}");
        }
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
        let of =
            |t: &Task, role| decided(&h.rt.config, Programs::default(), &h.store, t, role).unwrap();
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
        let got = decided(
            &h.rt.config,
            Programs::default(),
            &h.store,
            &plain,
            RunRole::Worker,
        )
        .unwrap();
        assert_eq!(got.0.as_deref(), Some("haiku"));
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
        let of =
            |t: &Task, role| decided(&h.rt.config, Programs::default(), &h.store, t, role).unwrap();
        assert_eq!(of(&plan, RunRole::Leader), sonnet);
        assert_eq!(of(&part, RunRole::Worker), sonnet);
    }
}
