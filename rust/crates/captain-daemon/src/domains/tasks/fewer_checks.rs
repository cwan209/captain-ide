//! `Task.verify` as an agent may set it. The person agreed to a plan with its marks, so an agent at
//! work may have more checked, never less; what holds for the whole tree is the person's switch.

use std::path::Path;

use captain_core::{Core, TaskPhase, TaskVerify};
use captain_protocol::{CaptainError, ErrorCode, Role};

use super::Tasks;
use crate::caller::Caller;
use crate::domains::workspace_config::checks_every_task;

const fn weight(v: Option<TaskVerify>) -> u8 {
    match v {
        None | Some(TaskVerify::Key) => 0,
        Some(TaskVerify::Own) => 1,
        Some(TaskVerify::All) => 2,
    }
}

pub(super) fn refuse(
    c: &Core,
    caller: &Caller,
    id: &str,
    to: Option<TaskVerify>,
) -> Result<(), CaptainError> {
    let Some(to) = to.filter(|_| !matches!(caller.kind, Role::User | Role::Captain)) else {
        return Ok(());
    };
    let task = c.task_get(id)?.task.task;
    let refused =
        |why: &str, hint: &str| Err(CaptainError::new(ErrorCode::Forbidden, why).with_hint(hint));
    // Its own mark says how it is checked, not what else is.
    if task.parent_id.is_none() && (to != TaskVerify::Own || task.verify == Some(TaskVerify::All)) {
        return refused(
            "whether every task is checked is the person's choice",
            "mark the subtasks that matter instead: `capi task set <subtask> --verify own --expect-version <v>`",
        );
    }
    if task.phase == TaskPhase::Approved && weight(Some(to)) < weight(task.verify) {
        return refused(
            "the person approved the plan with this check in it",
            "only the person takes a check away",
        );
    }
    Ok(())
}

impl Tasks {
    /// What a new tree in `repo` starts with, from config.json (`verify.all`): its page shows the
    /// switch as it stands, and the person can turn it for this tree alone.
    pub(super) async fn verify_in(&self, repo: Option<&str>) -> Option<TaskVerify> {
        let dir = self.worktrees.resolve_repo(repo).await.ok()?;
        checks_every_task(&self.rt.config, Path::new(&dir)).then_some(TaskVerify::All)
    }
}

#[cfg(test)]
mod tests {
    use captain_core::RunRole;
    use captain_protocol::ErrorCode;
    use serde_json::json;

    use crate::domain::CallOptions;
    use crate::testkit::Harness;

    #[tokio::test]
    async fn an_agent_may_ask_for_more_checks_and_only_the_person_for_fewer() {
        let h = Harness::new(true).await;
        let new = |p| async { h.ok("task.create", p).await["task"]["id"].clone() };
        let root =
            new(json!({"title": "Shop", "phase": "draft", "brief": "b", "acceptance": "a"})).await;
        let sub =
            new(json!({"title": "Login", "parentId": root, "brief": "b", "acceptance": "a"})).await;
        let leader = h.agent(RunRole::Leader, root.as_str());
        let set = |id, verify: &'static str| {
            let node = h.store.query(|c| c.task_get(id)).unwrap().task;
            json!({"id": id, "expectVersion": node.task.version, "patch": {"verify": verify}})
        };
        let (root, sub) = (root.as_str().unwrap(), sub.as_str().unwrap());
        let ask = |p| h.call_as(&leader, "task.update", p, CallOptions::default());
        // While it plans, the marks are the leader's own.
        ask(set(sub, "own")).await.unwrap();
        ask(set(sub, "key")).await.unwrap();
        ask(set(sub, "own")).await.unwrap();
        let v = h
            .store
            .query(|c| c.task_get(root))
            .unwrap()
            .task
            .task
            .version;
        h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
            .await;
        let no = ask(set(sub, "key")).await.unwrap_err();
        assert_eq!(no.code, ErrorCode::Forbidden);
        ask(set(sub, "all")).await.unwrap();
        // Its last check looks harder; nothing else changes.
        ask(set(root, "own")).await.unwrap();
        for to in ["all", "key"] {
            let no = ask(set(root, to)).await.unwrap_err();
            assert_eq!(no.code, ErrorCode::Forbidden);
            assert_eq!(
                h.ok("task.update", set(root, to)).await["task"]["verify"],
                to
            );
        }
        assert_eq!(
            h.ok("task.update", set(sub, "key")).await["task"]["verify"],
            "key"
        );
    }

    #[tokio::test]
    async fn a_repository_can_have_every_task_checked() {
        let h = Harness::new(true).await;
        let repo = h.domains.worktrees.resolve_repo(None).await.unwrap();
        let verify = async || {
            let new = json!({"title": "Shop", "phase": "draft", "repo": repo});
            h.ok("task.create", new).await["task"]["verify"].clone()
        };
        assert!(verify().await.is_null());
        std::fs::create_dir_all(&h.rt.config.home).unwrap();
        let cfg = json!({"verify": {"all": [repo]}});
        std::fs::write(h.rt.config.home.join("config.json"), cfg.to_string()).unwrap();
        assert_eq!(verify().await, "all");
    }
}
