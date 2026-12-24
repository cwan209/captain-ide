//! A failed check whose worker was told to mend it makes no card (`verify/service/judge.rs`). When
//! that worker stops without handing the task over again, the person hears of the failure after all.

use captain_core::{
    Ask, AskKind, AskListParams, AskState, Core, CreateAskParams, ReadEventsParams, Run, Task,
    Verdict, VerdictResult,
};
use captain_protocol::CaptainError;

use crate::domains::policies::typed_input::TYPED_MARK;
use crate::domains::text::clip;
use crate::domains::verify::service::{answers::ACCEPT, judge::headline};

/// In the card, before the worker's last words: the desktop app reads it (`views/asks/verdict.rs`).
const STOPPED: &str =
    "Its worker was told and stopped without handing it over again. Its last words:";

/// Whether `ask` is the card this module makes.
pub(super) fn is_card(ask: &Ask) -> bool {
    ask.kind == AskKind::VerifyFail && ask.author == "system" && ask.body.contains(STOPPED)
}

/// Whether the task was finished or cancelled after `at`: whoever did that settled the failure, and
/// a task reopened for something else is not about it.
fn settled_since(c: &Core, task_id: &str, at: &str) -> Result<bool, CaptainError> {
    let events = c.read_events(&ReadEventsParams {
        limit: Some(10_000),
        entity: Some("task".into()),
        entity_id: Some(task_id.to_owned()),
        ..ReadEventsParams::default()
    })?;
    Ok(events.iter().any(|e| {
        let to = e.payload.get("after").and_then(|a| a.get("intent"));
        e.ts.as_str() >= at && to.is_some_and(|i| i == "done" || i == "cancelled")
    }))
}

/// The task's last check, when it failed and no card said so.
pub(super) fn untold(c: &Core, task_id: &str) -> Result<Option<Verdict>, CaptainError> {
    // The newest comes first.
    let Some(v) = c.verdict_list(task_id)?.into_iter().next() else {
        return Ok(None);
    };
    if v.result == VerdictResult::Pass {
        return Ok(None);
    }
    let asks = c.ask_all(&AskListParams {
        task_id: Some(task_id.to_owned()),
        ..AskListParams::default()
    })?;
    // Answered or dismissed, the person knows.
    let said = |a: &Ask| a.kind == AskKind::VerifyFail && a.created_at >= v.created_at;
    if asks.iter().any(said) || settled_since(c, task_id, &v.created_at)? {
        return Ok(None);
    }
    Ok(Some(v))
}

/// Whether the person has a card about the failed check and nobody told the worker anything since.
/// It waits for their answer then: reminded to hand over, it did, the same check failed once more,
/// and the card went away under the person (exploratory test 12/24).
pub(super) fn with_person(c: &Core, run: &Run, task_id: &str) -> Result<bool, CaptainError> {
    let open = c.ask_all(&AskListParams {
        task_id: Some(task_id.to_owned()),
        state: Some(AskState::Open),
        route_to: Some("user".into()),
        ..AskListParams::default()
    })?;
    let cards = open.iter().filter(|a| a.kind == AskKind::VerifyFail);
    let Some(card) = cards.max_by(|a, b| a.created_at.cmp(&b.created_at)) else {
        return Ok(false);
    };
    let own = c.run_and_before(&run.id)?;
    let told = |text: &str| {
        let to = |id: &String| text.contains(&format!("{TYPED_MARK} worker {id} "));
        own.iter().any(to)
    };
    let past = c.task_past(task_id)?;
    Ok(!past
        .iter()
        .any(|i| i.ts >= card.created_at && told(&i.text)))
}

/// The card the check would have made, with what the worker said when it stopped.
pub(super) fn card(task: &Task, run: &Run, v: &Verdict, last: &str) -> CreateAskParams {
    let last = clip(last.trim(), 800);
    CreateAskParams {
        body: format!(
            "{}:\n{}\n\n{STOPPED}\n{last}",
            headline(&task.title, v),
            v.summary
        ),
        task_id: Some(task.id.clone()),
        run_id: Some(run.id.clone()),
        kind: Some(AskKind::VerifyFail),
        route_to: Some("user".into()),
        options: vec![ACCEPT.into()],
        ..CreateAskParams::default()
    }
}

#[cfg(test)]
mod tests {
    use captain_core::domains::verdicts::RecordVerdictParams;
    use captain_core::{
        Ask, AskKind, AskListParams, AskState, CreateAskParams, RunRole, VerdictResult,
        VerdictStage,
    };
    use serde_json::json;

    use crate::testkit::Harness;

    async fn task(h: &Harness) -> String {
        let p = json!({"title": "Add a page", "brief": "b", "acceptance": "a"});
        let made = h.ok("task.create", p).await;
        made["task"]["id"].as_str().unwrap().to_owned()
    }

    fn fails(h: &Harness, task: &str, run: &str) {
        let p = RecordVerdictParams {
            run_id: Some(run.to_owned()),
            task_id: task.to_owned(),
            verifier_run_id: None,
            stage: VerdictStage::Verifier,
            result: VerdictResult::Fail,
            passed: Some(0),
            total: Some(1),
            summary: "lint fails".into(),
        };
        h.store
            .command_as("system", |c, ctx| c.verdict_record(ctx, &p))
            .unwrap();
    }

    fn cards(h: &Harness, task: &str) -> Vec<Ask> {
        let p = AskListParams {
            task_id: Some(task.to_owned()),
            state: Some(AskState::Open),
            ..AskListParams::default()
        };
        h.store.query(|c| c.ask_all(&p)).unwrap()
    }

    async fn intent(h: &Harness, id: &str, to: &str) {
        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        let p = json!({"id": id, "expectVersion": v, "patch": {"intent": to}});
        h.ok("task.update", p).await;
    }

    /// Nobody heard it: it had been reported once, and a main task's idle worker is taken for a talk.
    #[tokio::test]
    async fn a_worker_that_stops_again_after_the_answer_is_heard() {
        let h = Harness::new(true).await;
        let t = task(&h).await;
        let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        fails(&h, &t, &w);
        wh.on_turn_ended(&w, "Which linter?").await.unwrap();
        wh.on_turn_ended(&w, "Which linter?").await.unwrap();
        let card = cards(&h, &t).remove(0);
        assert!(card.body.contains("Which linter?"));
        h.ok(
            "ask.answer",
            json!({"id": card.id, "text": "the strict one"}),
        )
        .await;
        wh.on_told(&w).unwrap();
        wh.on_turn_ended(&w, "It is not installed.").await.unwrap();
        let again = cards(&h, &t);
        assert_eq!(again.len(), 1);
        assert!(again[0].body.contains("not installed"));
    }

    /// A talk about the failure in the worker's terminal must not raise it again at every turn.
    #[tokio::test]
    async fn the_card_stays_while_the_person_talks_to_the_worker() {
        let h = Harness::new(true).await;
        let t = task(&h).await;
        let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        fails(&h, &t, &w);
        wh.on_turn_ended(&w, "Which linter?").await.unwrap();
        wh.on_turn_ended(&w, "Which linter?").await.unwrap();
        for _ in 0..2 {
            wh.on_told(&w).unwrap();
            wh.on_turn_ended(&w, "It is not installed.").await.unwrap();
        }
        let open = cards(&h, &t);
        assert_eq!(open.len(), 1);
        assert!(open[0].body.contains("lint fails"));
    }

    #[tokio::test]
    async fn a_worker_that_stops_after_the_answer_to_a_quiet_card_is_heard() {
        let h = Harness::new(true).await;
        let t = task(&h).await;
        let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        wh.on_turn_ended(&w, "Which linter?").await.unwrap();
        wh.on_turn_ended(&w, "Which linter?").await.unwrap();
        let card = cards(&h, &t).remove(0);
        h.ok(
            "ask.answer",
            json!({"id": card.id, "text": "the strict one"}),
        )
        .await;
        wh.on_told(&w).unwrap();
        wh.on_turn_ended(&w, "It is not installed.").await.unwrap();
        assert_eq!(cards(&h, &t).len(), 1);
    }

    #[tokio::test]
    async fn a_failure_the_person_settled_is_not_told_again() {
        let h = Harness::new(true).await;
        let t = task(&h).await;
        let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        fails(&h, &t, &w);
        intent(&h, &t, "done").await;
        intent(&h, &t, "todo").await;
        let next = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        wh.on_turn_ended(&next, "Which colour?").await.unwrap();
        wh.on_turn_ended(&next, "Which colour?").await.unwrap();
        let told = cards(&h, &t);
        assert_eq!(told.len(), 1);
        assert!(!told[0].body.contains("lint fails"), "{}", told[0].body);
    }

    /// Reminded to hand over, it did, and the card was gone before the person could answer it.
    #[tokio::test]
    async fn a_worker_whose_failed_check_is_with_the_person_is_left_alone() {
        let h = Harness::new(true).await;
        let t = task(&h).await;
        let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        fails(&h, &t, &w);
        let p = CreateAskParams {
            body: "lint fails again".into(),
            task_id: Some(t.clone()),
            kind: Some(AskKind::VerifyFail),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        h.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
            .unwrap();
        for _ in 0..3 {
            wh.on_turn_ended(&w, "I can't mend it.").await.unwrap();
        }
        let open = cards(&h, &t);
        assert_eq!(open.len(), 1, "{open:?}");
        assert!(open[0].body.contains("lint fails again"));
    }
}
