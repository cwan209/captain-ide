//! A question whose asker goes on with the answer it recommends (protocol 1.71). One question with a
//! clear recommendation stood a task still for ten minutes until the person came back (real Claude,
//! 12/24). The card stays when the task is done, and an answer that differs reaches somebody who can
//! still change the work: the asker while it is at it, else the chat agent.

use captain_core::{Ask, AskKind, AskListParams, AskState, Core, TaskIntent, TaskTreeParams};
use captain_protocol::{CaptainError, ErrorCode};

use super::{AnswerParams, Asks};
use crate::domains::runs::service::posts::is_agreed;
use crate::domains::verify::service::answers::ACCEPT;
use crate::run_control::short_id;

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
    // The daemon posts the words itself, whoever is gone by then.
    if ask.goes_on_with.is_none() || as_it_went(ask) || is_agreed(ask) {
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

impl Asks {
    /// [`too_late`] for the answer `p` that is about to be given.
    pub(super) fn too_late(&self, ask: &Ask, p: &AnswerParams) -> Result<bool, CaptainError> {
        let answered = Ask {
            answer: Some(p.text.clone()),
            ..ask.clone()
        };
        self.store.query(|c| too_late(c, &answered))
    }
}

/// An answer of an agent that comes too late. The person's goes to the chat agent; a leader's was
/// recorded and reached nobody: the leader took it for settled, and its tree was finished with the
/// other choice (exploratory TQ101, 12/24).
pub(super) fn nobody_hears(ask: &Ask) -> CaptainError {
    let went = ask.goes_on_with.as_deref().unwrap_or_default();
    CaptainError::new(
        ErrorCode::Conflict,
        format!("too late: the agent that asked went on with \"{went}\" and has stopped, so nobody would act on this answer"),
    )
    .with_hint(format!(
        "if \"{went}\" will do, answer exactly that; else add a task for what has to change, then close the question: capi ask dismiss {}",
        short_id(&ask.id)
    ))
}

/// What an agent that is asked reads below the question: the answers it offers, and which one the
/// asker works with meanwhile.
pub(super) fn offered(ask: &Ask) -> String {
    // To take a failed check as it is, only the person may.
    let theirs = |o: &&String| ask.kind != AskKind::VerifyFail || *o != ACCEPT;
    let own: Vec<&str> = ask.options.iter().filter(theirs).map(|o| &**o).collect();
    let offers = if own.is_empty() {
        String::new()
    } else {
        format!("\nAnswers it offers: {}", own.join(" | "))
    };
    let meanwhile = ask.goes_on_with.as_ref().map_or_else(String::new, |went| {
        format!("\nIt does not wait: it goes on with \"{went}\". If that is wrong, say so soon.")
    });
    offers + &meanwhile
}

/// What the news that a task is finished says of its questions, and of those of its parts, that
/// still wait for the person. "It can be merged" came while a card about that very PR was open
/// (real Claude, 12/24). A question its leader left becomes the person's when that leader ends, a
/// moment after a whole tree is done: it is named too (exploratory round 122, 12/24).
pub(crate) fn still_asked(c: &Core, task_id: &str) -> Result<String, CaptainError> {
    let open = c.ask_all(&AskListParams {
        state: Some(AskState::Open),
        ..AskListParams::default()
    })?;
    if open.iter().all(|a| a.goes_on_with.is_none()) {
        return Ok(String::new());
    }
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(task_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let task = c.task_row(task_id)?;
    let leader_ends = task.parent_id.is_none() && task.intent == TaskIntent::Done;
    let of_it = |a: &Ask| {
        let theirs = a.route_to == "user" || (leader_ends && a.route_to.starts_with("leader:"));
        let mut nodes = tree.nodes.iter();
        theirs && nodes.any(|n| Some(&n.task.id) == a.task_id.as_ref())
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
    use serde_json::{Value, json};

    use super::*;
    use crate::domain::CallOptions;
    use crate::testkit::{Harness, RunCall, settle};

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

    #[tokio::test]
    async fn the_news_of_a_done_tree_names_what_its_leader_left_open() {
        let h = Harness::new(true).await;
        let new = json!({"title": "t", "acceptance": "a"});
        let root = h.ok("task.create", new).await["task"]["id"].clone();
        let part = json!({"title": "p", "acceptance": "a", "parentId": root});
        let part = h.ok("task.create", part).await["task"]["id"].clone();
        let _leader = h.agent(RunRole::Leader, root.as_str());
        let worker = h.agent(RunRole::Worker, part.as_str());
        let p = json!({"body": "One PR?", "options": ["One", "Two"], "goesOnWith": "One"});
        let made = h.call_as(&worker, "ask.create", p, CallOptions::default());
        let to = made.await.unwrap()["ask"]["routeTo"].clone();
        assert!(to.as_str().unwrap().starts_with("leader:"));
        for (id, named) in [(&part, false), (&root, true)] {
            let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
            let done = json!({"id": id, "expectVersion": v, "patch": {"intent": "done"}});
            h.ok("task.update", done).await;
            let said = |id: &Value| h.store.query(|c| still_asked(c, id.as_str().unwrap()));
            assert_eq!(said(id).unwrap().contains("One PR?"), named);
        }
    }

    /// Exploratory TQ101, 12/24: a leader's answer to a part that was done was recorded, and the tree
    /// was finished with the other choice. The person's reached Quoll twice.
    #[tokio::test]
    async fn a_late_answer_is_refused_to_a_leader_and_not_sent_to_the_worker() {
        let h = Harness::new(true).await;
        let root = h
            .ok("task.create", json!({"title": "t", "acceptance": "a"}))
            .await["task"]["id"]
            .clone();
        let part = json!({"title": "p", "acceptance": "a", "parentId": root});
        let part = h.ok("task.create", part).await["task"]["id"].clone();
        let leader = h.agent(RunRole::Leader, root.as_str());
        let worker = h.agent(RunRole::Worker, part.as_str());
        let ask = async || {
            let p = json!({"body": "One PR?", "options": ["One", "Two"], "goesOnWith": "One"});
            let made = h.call_as(&worker, "ask.create", p, CallOptions::default());
            made.await.unwrap()["ask"]["id"].clone()
        };
        let (first, second, third) = (ask().await, ask().await, ask().await);
        settle().await;
        let sent = || {
            let calls = h.runs.calls().into_iter();
            let texts = calls.filter_map(|c| match c {
                RunCall::Send(_, text) => Some(text),
                _ => None,
            });
            texts.collect::<Vec<_>>()
        };
        let asked = sent();
        assert!(asked[0].contains("One | Two") && asked[0].contains("goes on with \"One\""));
        let answer = async |id: &Value, text: &str| {
            let p = json!({"id": id, "text": text});
            h.call_as(&leader, "ask.answer", p, CallOptions::default())
                .await
        };
        answer(&first, "Two").await.unwrap();
        settle().await;
        assert_eq!(sent().len(), asked.len() + 1, "its worker is at it");

        let v = h.ok("task.get", json!({"id": part})).await["task"]["version"].clone();
        let done = json!({"id": part, "expectVersion": v, "patch": {"intent": "done"}});
        h.ok("task.update", done).await;
        settle().await;
        let before = sent().len();
        let refused = answer(&second, "Two").await.unwrap_err();
        assert!(refused.message.starts_with("too late"), "{refused:?}");
        answer(&second, "One").await.unwrap();
        h.ok("ask.answer", json!({"id": third, "text": "Two"}))
            .await;
        settle().await;
        assert_eq!(sent().len(), before, "{:?}", sent());
    }
}
