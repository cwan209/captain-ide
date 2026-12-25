//! `agents.models` in `config.json`: the model the person chose for each role, and with it Claude,
//! Codex or Gemini (Luke 12/25). Read at each run start, so a change needs no restart. A role that is not
//! named, or named with a program that cannot do it yet, is left to Quoll.

use std::collections::BTreeMap;
use std::path::Path;

use captain_adapters::AgentRole;
use captain_adapters::pick::{agent_of, can_be};
use captain_core::domains::runs::RunListParams;
use captain_core::{Run, RunRole};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::input::check_model;
use crate::config::DaemonConfig;
use crate::domains::programs::Programs;
use crate::domains::verify::verifier_model;
use crate::store::Store;

/// Claude Code without a model's name: Quoll's own default for it.
pub const ANY_CLAUDE: &str = "claude";

/// Codex without a model's name: the one set in Codex.
pub const ANY_CODEX: &str = "codex";

/// Gemini without a model's name: the one set in the Antigravity CLI.
pub const ANY_GEMINI: &str = "gemini";

/// The roles the person can choose for, as they are named in the file.
pub const ROLES: [(&str, RunRole, AgentRole); 3] = [
    ("leader", RunRole::Leader, AgentRole::Leader),
    ("worker", RunRole::Worker, AgentRole::Worker),
    ("verifier", RunRole::Verifier, AgentRole::Verifier),
];

/// What the file says, by role; what is no model's name is left out (`capi doctor` names it).
#[must_use]
pub fn written(home: &Path) -> BTreeMap<&'static str, String> {
    let raw = std::fs::read_to_string(home.join("config.json")).unwrap_or_default();
    let all: Value = serde_json::from_str(&raw).unwrap_or_default();
    let of = |role: &str| all["agents"]["models"][role].as_str().map(str::to_owned);
    ROLES
        .iter()
        .filter_map(|(name, ..)| Some((*name, of(name).filter(|m| check_model(m).is_ok())?)))
        .collect()
}

/// The model the person chose for `role`; without a choice, Codex where it is the only one ready.
#[must_use]
pub fn chosen(cfg: &DaemonConfig, found: Programs, role: RunRole) -> Option<String> {
    let (name, _, able) = ROLES.iter().find(|(_, r, _)| *r == role)?;
    let ready = || found.only_codex().then(|| ANY_CODEX.to_owned());
    let model = written(&cfg.home)
        .remove(name)
        .filter(|m| can_be(m, *able))
        .or_else(ready)
        .filter(|m| can_be(m, *able))?;
    Some(if model == ANY_CLAUDE {
        a_claude(&usual(cfg, role))
    } else {
        model
    })
}

/// What `role` runs on when nobody chose and Claude is there.
#[must_use]
pub fn usual(cfg: &DaemonConfig, role: RunRole) -> String {
    if role == RunRole::Verifier {
        verifier_model(cfg)
    } else {
        cfg.default_model.clone()
    }
}

fn a_claude(default_model: &str) -> String {
    let own = agent_of(default_model) == agent_of(ANY_CLAUDE);
    if own { default_model } else { "opus" }.to_owned()
}

/// `model` for a run of `role` on a task. One that has begun keeps its program: another one could
/// not go on with its session, and a new choice is for new work.
pub fn unless_begun(
    store: &Store,
    task_id: &str,
    role: RunRole,
    model: String,
) -> Result<String, CaptainError> {
    let before = newest_run(store, task_id, role)?;
    Ok(before
        .filter(|r| agent_of(&r.model) != agent_of(&model))
        .map_or(model, |r| r.model))
}

/// The task's newest run of `role`, those of its trials aside.
pub fn newest_run(
    store: &Store,
    task_id: &str,
    role: RunRole,
) -> Result<Option<Run>, CaptainError> {
    let list = RunListParams {
        task_id: Some(task_id.to_owned()),
        limit: Some(50),
        ..RunListParams::default()
    };
    let runs = store.query(|c| c.run_list(&list))?.items;
    Ok(runs
        .into_iter()
        .find(|r| r.role == role && r.trial_id.is_none()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::CallOptions;
    use crate::domains::programs::Found;
    use crate::domains::tasks::inherit::{decided, ordinary};
    use crate::testkit::{Harness, live_run};
    use captain_core::Task;
    use captain_protocol::Role;
    use serde_json::json;

    fn choose(h: &Harness, models: &Value) {
        let home = &h.rt.config.home;
        std::fs::create_dir_all(home).unwrap();
        let all = json!({"agents": {"models": models}});
        std::fs::write(home.join("config.json"), all.to_string()).unwrap();
    }

    fn model(h: &Harness, t: &Task, role: RunRole) -> Option<String> {
        decided(&h.rt.config, Programs::default(), &h.store, t, role)
            .unwrap()
            .0
    }

    async fn task(h: &Harness, p: Value) -> Task {
        serde_json::from_value(h.ok("task.create", p).await["task"].clone()).unwrap()
    }

    #[tokio::test]
    async fn the_choice_for_a_role_holds_where_the_person_named_no_model() {
        let h = Harness::new(true).await;
        let plain = task(&h, json!({"title": "a", "brief": "b"})).await;
        let named = task(&h, json!({"title": "n", "brief": "b", "model": "sonnet"})).await;
        assert_eq!(model(&h, &plain, RunRole::Worker), None);
        choose(&h, &json!({"worker": "gpt-6.2-sol", "leader": "sonnet"}));
        assert_eq!(
            model(&h, &plain, RunRole::Worker).as_deref(),
            Some("gpt-6.2-sol")
        );
        assert_eq!(
            model(&h, &plain, RunRole::Leader).as_deref(),
            Some("sonnet")
        );
        assert_eq!(
            model(&h, &named, RunRole::Worker).as_deref(),
            Some("sonnet")
        );
        // The plan page names it for a task without a model.
        let status = crate::domains::system::status(&h.rt);
        assert_eq!(status.default_model, "gpt-6.2-sol");
        // A list is no model.
        choose(&h, &json!({"worker": ["opus"], "leader": "codex"}));
        assert_eq!(model(&h, &plain, RunRole::Worker), None);
        assert_eq!(model(&h, &plain, RunRole::Leader).as_deref(), Some("codex"));
        choose(&h, &json!({"worker": "claude"}));
        assert_eq!(
            model(&h, &plain, RunRole::Worker),
            Some(h.rt.config.default_model.clone())
        );
        assert_eq!(a_claude("gpt-6.2-sol"), "opus");
        // A Claude has worked on it: it stays one.
        live_run(&h.store, Some(&plain.id), RunRole::Worker);
        choose(&h, &json!({"worker": "codex"}));
        assert_eq!(model(&h, &plain, RunRole::Worker).as_deref(), Some("haiku"));
    }

    /// Captain sizes a small task with haiku: that is a Claude, and the person wants Codex.
    #[tokio::test]
    async fn a_size_an_agent_gave_does_not_bring_claude_back() {
        let h = Harness::new(true).await;
        let captain = h.agent(RunRole::Captain, None);
        let p = json!({"title": "s", "brief": "b", "phase": "approved", "model": "haiku", "effort": "low"});
        let out = h.call_as(&captain, "task.create", p, CallOptions::default());
        let small: Task = serde_json::from_value(out.await.unwrap()["task"].clone()).unwrap();
        let both = |h: &Harness| {
            let (cfg, role) = (&h.rt.config, RunRole::Worker);
            decided(cfg, Programs::default(), &h.store, &small, role).unwrap()
        };
        let low = Some("low".to_owned());
        choose(&h, &json!({"worker": "opus"}));
        assert_eq!(both(&h), (Some("haiku".into()), low.clone()));
        choose(&h, &json!({"worker": "codex"}));
        assert_eq!(both(&h), (Some("codex".into()), low));
        // A plan does not say sonnet for work Codex will do.
        assert_eq!(
            ordinary(Role::Leader, &h.rt.config, Programs::default()),
            None
        );
    }

    /// Luke 12/25: a new computer with Codex alone just works.
    #[tokio::test]
    async fn without_a_choice_the_program_that_is_ready_gets_the_work() {
        let h = Harness::new(true).await;
        let cfg = &h.rt.config;
        let found = |claude, codex| Programs {
            claude,
            codex,
            ..Programs::default()
        };
        let codex_alone = found(Found::SignedOut, Found::SignedIn);
        let worker = |f| chosen(cfg, f, RunRole::Worker);
        assert_eq!(worker(codex_alone).as_deref(), Some("codex"));
        assert_eq!(
            chosen(cfg, codex_alone, RunRole::Leader).as_deref(),
            Some("codex")
        );
        assert_eq!(worker(found(Found::SignedIn, Found::SignedIn)), None);
        assert_eq!(worker(found(Found::Missing, Found::SignedOut)), None);
        choose(&h, &json!({"worker": "opus"}));
        assert_eq!(worker(codex_alone).as_deref(), Some("opus"));
    }
}
