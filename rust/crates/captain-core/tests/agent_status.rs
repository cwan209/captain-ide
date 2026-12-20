#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! OSC 7501 program status on a run (protocol 1.27): stored, evented, absent until reported.

use captain_core::domains::runs::{CreateRunParams, UpdateRunParams};
use captain_core::domains::tasks::TaskCreateParams;
use captain_core::{AgentStatus, AgentStatusKind, Core, Ctx, RunRole};

fn ctx() -> Ctx {
    Ctx::new("system", "2026-12-20T03:00:00.000Z")
}

fn run(core: &mut Core) -> String {
    let t = TaskCreateParams {
        title: "t".into(),
        ..TaskCreateParams::default()
    };
    let task = core.task_create(&ctx(), &t).unwrap().result.task.id;
    let p = CreateRunParams {
        task_id: Some(task),
        role: RunRole::Worker,
        purpose: None,
        adapter: "claude-code".into(),
        model: "opus".into(),
        effort: None,
        cwd: "/wt".into(),
        session_ref: None,
        resumed_from: None,
        run_token: "0123456789abcdef-agent-status".into(),
        log_path: "/l".into(),
        id: None,
        trial: None,
    };
    core.run_create(&ctx(), &p).unwrap().result.run.run.id
}

fn set(core: &mut Core, id: &str, s: AgentStatus, k: Option<AgentStatusKind>) -> usize {
    let p = UpdateRunParams {
        id: id.into(),
        agent_status: Some((s, k)),
        ..UpdateRunParams::default()
    };
    core.run_update(&ctx(), &p).unwrap().events.len()
}

#[test]
fn status_is_stored_and_each_change_is_one_event() {
    let mut core = Core::open_in_memory().unwrap();
    let id = run(&mut core);
    let wire = serde_json::to_value(core.run_get(&id).unwrap().run).unwrap();
    assert!(wire.get("agentStatus").is_none(), "{wire}");

    let n = set(
        &mut core,
        &id,
        AgentStatus::Blocked,
        Some(AgentStatusKind::Permission),
    );
    assert_eq!(n, 1);
    let r = core.run_get(&id).unwrap().run;
    assert_eq!(r.agent_status, Some(AgentStatus::Blocked));
    assert_eq!(r.agent_status_kind, Some(AgentStatusKind::Permission));
    let wire = serde_json::to_value(&r).unwrap();
    assert_eq!(wire["agentStatus"], "blocked");
    assert_eq!(wire["agentStatusKind"], "permission");

    // The same report again changes nothing, so it writes no event.
    let again = set(
        &mut core,
        &id,
        AgentStatus::Blocked,
        Some(AgentStatusKind::Permission),
    );
    assert_eq!(again, 0);

    assert_eq!(set(&mut core, &id, AgentStatus::Working, None), 1);
    let r = core.run_get(&id).unwrap().run;
    assert_eq!(r.agent_status, Some(AgentStatus::Working));
    assert_eq!(r.agent_status_kind, None);
}
