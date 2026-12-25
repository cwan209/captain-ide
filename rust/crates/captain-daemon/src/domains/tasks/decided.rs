//! What someone else decided about a task holds against the agent that was at work on it. A worker
//! gets a few seconds before it is stopped; handing over in that time turned "cancelled" back into
//! "verify", and the work was checked and merged (exploratory V1, 12/22).

use std::collections::HashSet;

use captain_core::domains::tasks::TaskTreeParams;
use captain_core::{
    AskKind, AskListParams, AskState, Core, Event, ReadEventsParams, TaskIntent, TaskPhase,
};
use captain_protocol::{CaptainError, ErrorCode, Role};

use crate::caller::Caller;
use crate::domains::policies::typed_input::TYPED_MARK;
use crate::domains::scheduler::go_on::says_go_on;
use crate::runtime::Runtime;

/// Refuses a change of status by a run that was told to stop. It has a few seconds to exit, and
/// work it finishes in them stays on the task's branch.
pub(super) fn refuse_while_stopping(rt: &Runtime, caller: &Caller) -> Result<(), CaptainError> {
    match &caller.run {
        Some(run) if rt.run_control().is_stopping(&run.id) => Err(CaptainError::new(
            ErrorCode::Conflict,
            "this run is being stopped: it changes no task's status any more",
        )
        .with_hint("end your turn; what you committed stays on the task's branch")),
        _ => Ok(()),
    }
}

pub(super) fn events(
    c: &Core,
    entity: &str,
    id: &str,
    limit: i64,
) -> Result<Vec<Event>, CaptainError> {
    c.read_events(&ReadEventsParams {
        limit: Some(limit),
        entity: Some(entity.into()),
        entity_id: Some(id.into()),
        ..ReadEventsParams::default()
    })
}

/// The event that gave the task the status it has now.
fn last_set(c: &Core, task_id: &str) -> Result<Option<Event>, CaptainError> {
    let intent = |e: &Event, side: &str| {
        let v = e.payload.get(side)?.get("intent")?;
        v.as_str().map(str::to_owned)
    };
    Ok(events(c, "task", task_id, 10_000)?
        .into_iter()
        .rev()
        .find(|e| {
            e.kind == "task.updated"
                && intent(e, "after").is_some()
                && intent(e, "before") != intent(e, "after")
        }))
}

/// The daemon blocks a task for one reason: somebody closed its PR without merging it
/// (`subscriptions/pr_links.rs`). That is a decision made on GitHub, not bookkeeping: the agent
/// mending the PR handed over all the same, and Captain opened another PR (exploratory LD49, 12/23).
fn closed_pr(e: &Event) -> bool {
    e.actor == "system" && e.payload["after"]["intent"] == TaskIntent::Blocked.as_str()
}

/// Whether the person (or Captain for them) gave the task the status it has, not a check or an agent.
pub(crate) fn by_person(c: &Core, task_id: &str) -> Result<bool, CaptainError> {
    Ok(last_decision(c, task_id)?.is_some_and(|(_, person)| person))
}

/// When the task got the status it has, and whether it was [`by_person`].
pub(crate) fn last_decision(
    c: &Core,
    task_id: &str,
) -> Result<Option<(String, bool)>, CaptainError> {
    Ok(last_set(c, task_id)?.map(|e| {
        let person = closed_pr(&e) || (e.actor != "system" && !e.actor.starts_with("run:"));
        (e.ts, person)
    }))
}

/// Whether a run started at `since` was to stop: after that the person paused its task or one above
/// it or said that one above it is done, or someone cancelled one (`scheduler/finished.rs`). A daemon that died before it stopped the
/// tree's agents had them all carried on by the next (exploratory C18, 12/23).
pub(crate) fn halted_after(c: &Core, task_id: &str, since: &str) -> Result<bool, CaptainError> {
    let halts = [TaskIntent::Cancelled, TaskIntent::Blocked];
    set_after(c, task_id, since, &halts)
}

/// Whether the task or one above it was cancelled at `since` or later.
pub(crate) fn cancelled_after(c: &Core, task_id: &str, since: &str) -> Result<bool, CaptainError> {
    set_after(c, task_id, since, &[TaskIntent::Cancelled])
}

fn set_after(
    c: &Core,
    task_id: &str,
    since: &str,
    halts: &[TaskIntent],
) -> Result<bool, CaptainError> {
    let mut seen = HashSet::new();
    let mut at = Some(task_id.to_owned());
    while let Some(id) = at.filter(|id| seen.insert(id.clone())) {
        let task = c.task_row(&id)?;
        // Done holds for what is below: a finished task's own work goes on to be merged.
        let ended = halts.contains(&TaskIntent::Blocked)
            && task.intent == TaskIntent::Done
            && id != task_id;
        if (ended || halts.contains(&task.intent))
            && let Some((when, person)) = last_decision(c, &id)?
            && (person || task.intent == TaskIntent::Cancelled)
            && when.as_str() >= since
        {
            return Ok(true);
        }
        at = task.parent_id;
    }
    Ok(false)
}

/// Refuses an agent's change of status away from one that is not its to undo. Called in the same
/// step as the change, so a decision made just before it counts.
pub(super) fn refuse_undoing(
    c: &Core,
    caller: &Caller,
    task_ref: &str,
    to: Option<TaskIntent>,
) -> Result<(), CaptainError> {
    let Some(run) = caller
        .run
        .as_ref()
        .filter(|_| matches!(caller.kind, Role::Worker | Role::Leader))
    else {
        return Ok(());
    };
    let task = c.task_get(task_ref)?.task.task;
    if to.is_none_or(|to| to == task.intent) {
        return Ok(());
    }
    let own = run.task_id.as_deref() == Some(task.id.as_str());
    let settled = match task.intent {
        TaskIntent::Cancelled | TaskIntent::Blocked => true,
        // A leader reopens a finished subtask to have a conflict or a gap dealt with.
        TaskIntent::Done => own,
        TaskIntent::Todo | TaskIntent::Verify => false,
    };
    let Some(set) = settled
        .then(|| last_set(c, &task.id))
        .transpose()?
        .flatten()
    else {
        return Ok(());
    };
    let by_pr = closed_pr(&set);
    // The daemon's other moves are bookkeeping, not decisions.
    if set.actor == "system" && !by_pr {
        return Ok(());
    }
    let by_agent = set.actor.starts_with("run:");
    let holds = if own {
        // A run started after the decision was started to go on in spite of it.
        let since = events(c, "run", &run.id, 1)?.first().map(|e| e.seq);
        set.actor != caller.actor && since.is_none_or(|s| s < set.seq)
    } else {
        !by_agent
    };
    if !holds {
        return Ok(());
    }
    let state = task.intent.as_str();
    let why = if by_pr {
        format!("its PR was closed without merging, which set this task to {state}")
    } else {
        let who = if by_agent { "its leader" } else { "the person" };
        format!("{who} set this task to {state}")
    };
    Err(CaptainError::new(
        ErrorCode::Conflict,
        format!("{why}, and that holds"),
    )
    .with_hint(
        "leave the status as it is and end your turn; what you committed stays on the task's branch",
    ))
}

/// An agent finishes no task over the head of its open subtasks: they would never start again, and
/// what waits for them neither, with nobody told (exploratory test 12/25). The person may end a tree
/// early.
pub(super) fn refuse_leaving_open(
    c: &Core,
    caller: &Caller,
    task_ref: &str,
    to: Option<TaskIntent>,
) -> Result<(), CaptainError> {
    let agent = matches!(caller.kind, Role::Worker | Role::Leader);
    if !agent || to != Some(TaskIntent::Done) {
        return Ok(());
    }
    let id = c.task_get(task_ref)?.task.task.id;
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(id.clone()),
        ..TaskTreeParams::default()
    })?;
    let open: Vec<String> = tree
        .nodes
        .into_iter()
        .map(|n| n.task)
        .filter(|t| {
            t.parent_id.as_ref() == Some(&id)
                && t.phase == TaskPhase::Approved
                && !t.is_option
                && !matches!(t.intent, TaskIntent::Done | TaskIntent::Cancelled)
        })
        .map(|t| format!("\"{}\"", t.title))
        .collect();
    if open.is_empty() {
        return Ok(());
    }
    Err(CaptainError::new(
        ErrorCode::Conflict,
        format!("subtasks are not finished: {}", open.join(", ")),
    )
    .with_hint(
        "leave the status: Quoll checks this task once they are finished. Cancel a subtask that is no longer needed",
    ))
}

/// A worker drops its own task only on someone's word: an answer to a question of its, or what the
/// person told it. Dropping work is not its decision, and nobody would look for what is missing.
pub(super) fn refuse_dropping(
    c: &Core,
    caller: &Caller,
    task_ref: &str,
    to: Option<TaskIntent>,
) -> Result<(), CaptainError> {
    let Some(run) = caller.run.as_ref().filter(|r| r.role == Role::Worker) else {
        return Ok(());
    };
    if to != Some(TaskIntent::Cancelled) {
        return Ok(());
    }
    let task = c.task_get(task_ref)?.task.task.id;
    let own = c.run_and_before(&run.id)?;
    let answered = c
        .ask_all(&AskListParams {
            task_id: Some(task.clone()),
            state: Some(AskState::Answered),
            ..AskListParams::default()
        })?
        .iter()
        .any(|a| {
            a.kind != AskKind::Permission
                && !says_go_on(a)
                && a.run_id.as_ref().is_some_and(|id| own.contains(id))
        });
    let told = || -> Result<bool, CaptainError> {
        Ok(c.task_past(&task)?.iter().any(|i| {
            i.kind == "task.logged"
                && own
                    .iter()
                    .any(|id| i.text.contains(&format!("{TYPED_MARK} worker {id} ")))
        }))
    };
    if answered || told()? {
        return Ok(());
    }
    Err(CaptainError::new(
        ErrorCode::Conflict,
        "nobody said that this task is not to be done",
    )
    .with_hint(format!(
        "ask first, with your reason: capi ask create \"<question>\" --task-id {task}"
    )))
}

#[cfg(test)]
mod tests {
    use captain_core::{AskKind, CreateAskParams, RunRole};
    use captain_protocol::{AskReason, ErrorBody, ErrorCode};
    use serde_json::{Value, json};

    use super::halted_after;
    use crate::caller::Caller;
    use crate::domain::CallOptions;
    use crate::testkit::Harness;

    async fn task(h: &Harness, title: &str, parent: Option<&str>) -> String {
        let mut p = json!({"title": title, "brief": "b", "acceptance": "a"});
        if let Some(parent) = parent {
            p["parentId"] = json!(parent);
        }
        let t = h.ok("task.create", p).await;
        t["task"]["id"].as_str().unwrap().to_owned()
    }

    async fn set(h: &Harness, by: &Caller, id: &str, to: &str) -> Result<Value, ErrorBody> {
        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        let p = json!({"id": id, "expectVersion": v, "patch": {"intent": to}});
        h.call_as(by, "task.update", p, CallOptions::default())
            .await
    }

    #[tokio::test]
    async fn a_worker_at_work_cannot_undo_what_the_person_decided() {
        let h = Harness::new(true).await;
        for state in ["cancelled", "blocked", "done"] {
            let t = task(&h, state, None).await;
            let w = h.agent(RunRole::Worker, Some(&t));
            set(&h, &Caller::user(), &t, state).await.unwrap();
            let e = set(&h, &w, &t, "verify").await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Conflict);
            assert!(
                e.message
                    .contains(&format!("the person set this task to {state}"))
            );
            // Once the person takes it back, the worker may hand over.
            set(&h, &Caller::user(), &t, "todo").await.unwrap();
            set(&h, &w, &t, "verify").await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_run_is_halted_by_a_later_stop_of_its_task_or_one_above() {
        let h = Harness::new(true).await;
        let root = task(&h, "root", None).await;
        let kid = task(&h, "kid", Some(&root)).await;
        let halted = |since: &str| h.store.query(|c| halted_after(c, &kid, since)).unwrap();
        let (early, late) = ("2000-01-01T00:00:00.000Z", "2999-01-01T00:00:00.000Z");
        assert!(!halted(early));
        for id in [&root, &kid] {
            for state in ["blocked", "cancelled"] {
                set(&h, &Caller::user(), id, state).await.unwrap();
                assert!(halted(early), "{state}");
                // Started in spite of it.
                assert!(!halted(late), "{state}");
                set(&h, &Caller::user(), id, "todo").await.unwrap();
            }
        }
        set(&h, &Caller::user(), &root, "done").await.unwrap();
        assert!(halted(early) && !halted(late));
        set(&h, &Caller::user(), &root, "todo").await.unwrap();
        set(&h, &Caller::user(), &kid, "done").await.unwrap();
        assert!(!halted(early), "its own work is still merged");
        set(&h, &Caller::user(), &kid, "todo").await.unwrap();
        // A worker that waits for something says so itself, and is no pause.
        let w = h.agent(RunRole::Worker, Some(&kid));
        set(&h, &w, &kid, "blocked").await.unwrap();
        assert!(!halted(early));
    }

    #[tokio::test]
    async fn a_pr_somebody_closed_holds_against_the_worker_mending_it() {
        let h = Harness::new(true).await;
        let t = task(&h, "its PR is closed", None).await;
        let w = h.agent(RunRole::Worker, Some(&t));
        let version = h.ok("task.get", json!({"id": t})).await["task"]["version"].as_i64();
        let blocked = serde_json::from_value(json!({
            "id": t, "expectVersion": version, "patch": {"intent": "blocked"}
        }));
        h.store
            .command_as("system", |c, ctx| c.task_update(ctx, &blocked.unwrap()))
            .unwrap();
        let refused = set(&h, &w, &t, "verify").await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert!(
            refused
                .message
                .contains("its PR was closed without merging")
        );
        set(&h, &Caller::user(), &t, "todo").await.unwrap();
        set(&h, &w, &t, "verify").await.unwrap();
    }

    #[tokio::test]
    async fn a_worker_started_after_the_decision_hands_over() {
        let h = Harness::new(true).await;
        let t = task(&h, "paused, then started by hand", None).await;
        set(&h, &Caller::user(), &t, "blocked").await.unwrap();
        let w = h.agent(RunRole::Worker, Some(&t));
        set(&h, &w, &t, "verify").await.unwrap();
    }

    #[tokio::test]
    async fn a_worker_takes_back_its_own_blocked_but_not_its_leaders_cancel() {
        let h = Harness::new(true).await;
        let root = task(&h, "root", None).await;
        let kid = task(&h, "kid", Some(&root)).await;
        let lead = h.agent(RunRole::Leader, Some(&root));
        let w = h.agent(RunRole::Worker, Some(&kid));
        set(&h, &w, &kid, "blocked").await.unwrap();
        set(&h, &w, &kid, "todo").await.unwrap();
        set(&h, &lead, &kid, "cancelled").await.unwrap();
        let e = set(&h, &w, &kid, "verify").await.unwrap_err();
        assert!(e.message.contains("its leader set this task to cancelled"));
    }

    #[tokio::test]
    async fn a_leader_does_not_finish_a_part_over_its_open_subtasks() {
        let h = Harness::new(true).await;
        let approved = |parent: Option<&str>| {
            let mut p = json!({"title": "t", "brief": "b", "acceptance": "a", "phase": "approved"});
            if let Some(parent) = parent {
                p["parentId"] = json!(parent);
            }
            p
        };
        let new = async |p| {
            let t = h.ok("task.create", p).await;
            t["task"]["id"].as_str().unwrap().to_owned()
        };
        let root = new(approved(None)).await;
        let part = new(approved(Some(&root))).await;
        let kid = new(approved(Some(&part))).await;
        let lead = h.agent(RunRole::Leader, Some(&root));
        for t in [&root, &part] {
            let e = set(&h, &lead, t, "done").await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Conflict);
            assert_eq!(e.message, "subtasks are not finished: \"t\"");
        }
        set(&h, &lead, &kid, "cancelled").await.unwrap();
        set(&h, &lead, &part, "done").await.unwrap();
        // The person may.
        new(approved(Some(&root))).await;
        set(&h, &Caller::user(), &root, "done").await.unwrap();
    }

    #[tokio::test]
    async fn a_worker_drops_its_task_only_on_an_answer() {
        let h = Harness::new(true).await;
        let slow = task(&h, "too slow to be worth it", None).await;
        let w = h.agent(RunRole::Worker, Some(&slow));
        let refused = set(&h, &w, &slow, "cancelled").await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        let p = json!({"body": "20 ms cannot be done. Go on?", "taskId": slow, "routeTo": "user"});
        let ask = h
            .call_as(&w, "ask.create", p, CallOptions::default())
            .await
            .unwrap();
        assert!(set(&h, &w, &slow, "cancelled").await.is_err(), "still open");
        h.ok(
            "ask.answer",
            json!({"id": ask["ask"]["id"], "text": "Drop it"}),
        )
        .await;
        set(&h, &w, &slow, "cancelled").await.unwrap();
    }

    /// "Go on" on Captain's card about a worker that stopped is the opposite of dropping the task.
    #[tokio::test]
    async fn go_on_is_no_word_to_drop_the_task() {
        let h = Harness::new(true).await;
        for (answer, may) in [("Go on", false), ("Leave it, it is not needed", true)] {
            let id = task(&h, "a page", None).await;
            let w = h.agent(RunRole::Worker, Some(&id));
            let card = CreateAskParams {
                body: "Nothing is moving \"a page\": its agent ended.".into(),
                task_id: Some(id.clone()),
                run_id: w.run.as_ref().map(|r| r.id.clone()),
                kind: Some(AskKind::Stuck),
                reason: Some(AskReason::Stalled),
                route_to: Some("user".into()),
                ..CreateAskParams::default()
            };
            let card = h
                .store
                .command_as("system", |c, ctx| c.ask_create(ctx, &card))
                .unwrap();
            h.ok("ask.answer", json!({"id": card.ask.id, "text": answer}))
                .await;
            assert_eq!(set(&h, &w, &id, "cancelled").await.is_ok(), may, "{answer}");
        }
    }

    #[tokio::test]
    async fn a_leader_reopens_a_finished_subtask_but_not_a_cancelled_one() {
        let h = Harness::new(true).await;
        let root = task(&h, "root", None).await;
        let kid = task(&h, "kid", Some(&root)).await;
        let lead = h.agent(RunRole::Leader, Some(&root));
        set(&h, &Caller::user(), &kid, "done").await.unwrap();
        set(&h, &lead, &kid, "todo").await.unwrap();
        // Its own call to cancel it is its own to take back.
        set(&h, &lead, &kid, "cancelled").await.unwrap();
        set(&h, &lead, &kid, "todo").await.unwrap();
        for state in ["cancelled", "blocked"] {
            set(&h, &Caller::user(), &kid, state).await.unwrap();
            assert!(set(&h, &lead, &kid, "todo").await.is_err());
        }
    }
}
