//! A question whose asker goes on with the answer it recommends (protocol 1.71). One question with a
//! clear recommendation stood a task still for ten minutes until the person came back (real Claude,
//! 12/24). The card stays when the task is done, and an answer that differs reaches somebody who can
//! still change the work: the asker while it is at it, else the chat agent.

use captain_core::{Ask, AskListParams, AskState, Core, TaskIntent, TaskTreeParams};
use captain_protocol::CaptainError;

/// Whether the answer is what the asker went on with.
pub(crate) fn as_it_went(ask: &Ask) -> bool {
    ask.goes_on_with.is_some()
        && ask.answer.as_deref().map(str::trim) == ask.goes_on_with.as_deref()
}

/// What the asker is reminded of beside an answer that differs.
pub(super) fn note(ask: &Ask) -> String {
    ask.goes_on_with.as_ref().map_or_else(String::new, |went| {
        format!(" (you went on with \"{went}\"; change what this answer changes)")
    })
}

/// An answer that differs, when the asker cannot act on it any more: its run is over, or its task
/// is finished and it could only talk about it.
pub(crate) fn too_late(c: &Core, ask: &Ask) -> Result<bool, CaptainError> {
    if ask.goes_on_with.is_none() || as_it_went(ask) {
        return Ok(false);
    }
    let finished = match ask.task_id.as_deref() {
        Some(t) => matches!(
            c.task_row(t)?.intent,
            TaskIntent::Done | TaskIntent::Cancelled
        ),
        None => false,
    };
    let gone = match ask.run_id.as_deref() {
        Some(r) => c.run_carrying_on(r)?.is_none(),
        None => true,
    };
    Ok(finished || gone)
}

/// What the news that a task is finished says of its questions, and of those of its parts, that
/// still wait for the person. "It can be merged" came while a card about that very PR was open
/// (real Claude, 12/24).
pub(crate) fn still_asked(c: &Core, task_id: &str) -> Result<String, CaptainError> {
    let open = c.ask_all(&AskListParams {
        state: Some(AskState::Open),
        route_to: Some("user".into()),
        ..AskListParams::default()
    })?;
    if open.iter().all(|a| a.goes_on_with.is_none()) {
        return Ok(String::new());
    }
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(task_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let of_it = |a: &Ask| {
        tree.nodes
            .iter()
            .any(|n| Some(&n.task.id) == a.task_id.as_ref())
    };
    let asked: Vec<String> = open
        .iter()
        .filter(|a| of_it(a))
        .filter_map(|a| {
            let went = a.goes_on_with.as_deref()?;
            let question = a.body.lines().next().unwrap_or_default();
            Some(format!("\"{question}\" (made with \"{went}\")"))
        })
        .collect();
    if asked.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(
        "\nStill open in Needs you: {}. Say so beside its PR: another answer changes the work.",
        asked.join("; ")
    ))
}

#[cfg(test)]
mod tests {
    use captain_core::{CreateAskParams, RunRole};
    use serde_json::json;

    use super::*;
    use crate::testkit::Harness;

    #[tokio::test]
    async fn another_answer_is_too_late_once_the_task_is_done() {
        let h = Harness::new(true).await;
        let made = h
            .ok("task.create", json!({"title": "t", "acceptance": "a"}))
            .await;
        let task = made["task"]["id"].as_str().unwrap().to_owned();
        let worker = h.agent(RunRole::Worker, Some(&task));
        let p = CreateAskParams {
            body: "One PR?".into(),
            task_id: Some(task.clone()),
            run_id: worker.run.as_ref().map(|r| r.id.clone()),
            options: vec!["One".into(), "Two".into()],
            goes_on_with: Some("One".into()),
            ..CreateAskParams::default()
        };
        let beside = || h.store.query(|c| still_asked(c, &task)).unwrap();
        assert_eq!(beside(), "");
        let mut ask = h
            .store
            .command_as(&worker.actor, |c, ctx| c.ask_create(ctx, &p))
            .unwrap()
            .ask;
        let late = |a: &Ask| h.store.query(|c| too_late(c, a)).unwrap();
        assert!(beside().contains("\"One PR?\" (made with \"One\")"));
        ask.answer = Some("Two".into());
        assert!(!late(&ask), "its worker is at it");
        assert_eq!(
            note(&ask),
            " (you went on with \"One\"; change what this answer changes)"
        );
        let v = h.ok("task.get", json!({"id": task})).await["task"]["version"].clone();
        let done = json!({"id": task, "expectVersion": v, "patch": {"intent": "done"}});
        h.ok("task.update", done).await;
        assert!(late(&ask));
        ask.answer = Some("One ".into());
        assert!(as_it_went(&ask) && !late(&ask));
        ask.goes_on_with = None;
        ask.answer = Some("Two".into());
        assert!(!late(&ask), "a question it waited for");
    }
}
