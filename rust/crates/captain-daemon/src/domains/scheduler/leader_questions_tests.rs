use serde_json::json;

use super::*;
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};

/// A draft root whose leader writes the plan; returns the leader and the root's id.
async fn planning(h: &Harness) -> (crate::caller::Caller, String) {
    let root = h
        .ok(
            "task.create",
            json!({"title": "Shop", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    (h.agent(RunRole::Leader, Some(&root)), root)
}

fn run_of(c: &crate::caller::Caller) -> String {
    c.run.as_ref().unwrap().id.clone()
}

fn sent(h: &Harness) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Send(_, t) => Some(t),
            _ => None,
        })
        .collect()
}

async fn questions(h: &Harness, root: &str) -> Vec<serde_json::Value> {
    h.ok("ask.list", json!({"taskId": root})).await["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["kind"] == "question")
        .cloned()
        .collect()
}

/// The words Luke photographed (12/22), without the project's names.
const PLAN_AND_QUESTIONS: &str = "I resubmitted the plan.\n\nThe plan is waiting for your approval in Needs you. Your two questions from before are still open:\n- Move PRs: is it fine to keep the four file moves as four small PRs?\n- Opening the PRs: who opens one PR per subtask branch, Quoll or you?";

#[tokio::test]
async fn a_submitted_plan_does_not_hide_the_leaders_questions() {
    let h = Harness::new(true).await;
    let (leader, root) = planning(&h).await;
    h.call_as(
        &leader,
        "plan.submit",
        json!({"id": root}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    let net = &h.domains.leader_questions;
    net.on_turn_ended(&run_of(&leader), PLAN_AND_QUESTIONS)
        .await
        .unwrap();
    // Told first, so the person gets one card per question with answers to click.
    assert!(questions(&h, &root).await.is_empty());
    let told = sent(&h);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("[questions not asked]") && told[0].contains("--options"));
    // A leader that does not is taken at its word, once.
    for _ in 0..2 {
        net.on_turn_ended(&run_of(&leader), "The questions above still stand.")
            .await
            .unwrap();
    }
    let filed = questions(&h, &root).await;
    assert_eq!(filed.len(), 1);
    assert!(
        filed[0]["body"]
            .as_str()
            .unwrap()
            .contains("four small PRs")
    );
    assert_eq!(sent(&h).len(), 1);
}

#[tokio::test]
async fn a_leader_that_asks_on_cards_or_settles_leaves_nothing_to_file() {
    let h = Harness::new(true).await;
    let (leader, root) = planning(&h).await;
    let (net, run) = (&h.domains.leader_questions, run_of(&leader));
    net.on_turn_ended(&run, "Postgres or SQLite?")
        .await
        .unwrap();
    net.on_turn_ended(&run, "Settled.").await.unwrap();
    assert!(questions(&h, &root).await.is_empty());

    net.on_turn_ended(&run, "Postgres or SQLite?")
        .await
        .unwrap();
    h.call_as(
        &leader,
        "ask.create",
        json!({"body": "Which database?", "taskId": root, "routeTo": "user",
               "options": ["Postgres", "SQLite"]}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    // Repeating it while its card is open neither files nor nags.
    for _ in 0..2 {
        net.on_turn_ended(&run, "Postgres or SQLite?")
            .await
            .unwrap();
    }
    assert_eq!(questions(&h, &root).await.len(), 1);
    assert_eq!(sent(&h).len(), 2);
}

/// Exploratory HS163, 12/24: a question it goes on without hid the one it stops for, and closing
/// it told the leader to settle what it had settled.
#[tokio::test]
async fn a_question_the_leader_goes_on_without_is_not_what_it_waits_for() {
    let h = Harness::new(true).await;
    let (leader, root) = planning(&h).await;
    let beside = json!({"body": "One PR?", "taskId": root, "routeTo": "user",
        "options": ["One", "Two"], "goesOnWith": "One"});
    let asked = h.call_as(&leader, "ask.create", beside, CallOptions::default());
    let id = asked.await.unwrap()["ask"]["id"].clone();
    let net = &h.domains.leader_questions;
    net.on_turn_ended(&run_of(&leader), "Postgres or SQLite?")
        .await
        .unwrap();
    assert_eq!(sent(&h).len(), 1);
    h.ok("ask.dismiss", json!({"id": id})).await;
    settle().await;
    assert_eq!(sent(&h).len(), 1);
}

/// The person answered while the leader's turn still ran: the same question came as a second card.
#[tokio::test]
async fn a_question_answered_before_the_turn_ends_is_not_filed_again() {
    let h = Harness::new(true).await;
    let (leader, root) = planning(&h).await;
    let (net, run) = (&h.domains.leader_questions, run_of(&leader));
    net.on_turn_ended(&run, "Postgres or SQLite?")
        .await
        .unwrap();
    let ask = h
        .call_as(
            &leader,
            "ask.create",
            json!({"body": "Which database?", "taskId": root, "routeTo": "user"}),
            CallOptions::default(),
        )
        .await
        .unwrap()["ask"]["id"]
        .clone();
    h.ok("ask.answer", json!({"id": ask, "text": "SQLite"}))
        .await;
    settle().await;
    net.on_turn_ended(&run, "The plan says SQLite now.")
        .await
        .unwrap();
    let open = questions(&h, &root).await;
    let open: Vec<_> = open.iter().filter(|a| a["state"] == "open").collect();
    assert!(open.is_empty(), "{open:?}");
}

/// Its closing report was a red card until the check passed, 20 s later (real Claude, 12/23, twice).
#[tokio::test]
async fn a_leader_at_work_is_asked_whether_it_was_a_question() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "Shop", "brief": "b", "acceptance": "a", "phase": "approved"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = run_of(&h.agent(RunRole::Leader, Some(&root)));
    let net = &h.domains.leader_questions;
    let report = "All three parts are in. Please confirm the look when you have a moment.";
    net.on_turn_ended(&run, report).await.unwrap();
    assert!(questions(&h, &root).await.is_empty());
    let told = sent(&h);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("only a report") && !told[0].contains("plan"));
    net.on_turn_ended(&run, "settled").await.unwrap();
    assert!(questions(&h, &root).await.is_empty());
    // One that says nothing to the point still reaches the person.
    net.on_turn_ended(&run, "Which currency?").await.unwrap();
    net.on_turn_ended(&run, "I am waiting.").await.unwrap();
    let filed = questions(&h, &root).await;
    assert_eq!(filed.len(), 1);
    assert!(
        filed[0]["body"]
            .as_str()
            .unwrap()
            .contains("Which currency?")
    );
}

#[tokio::test]
async fn a_question_closed_unanswered_is_the_leaders_to_settle() {
    let h = Harness::new(true).await;
    let (leader, root) = planning(&h).await;
    let ask = h
        .call_as(
            &leader,
            "ask.create",
            json!({"body": "Which database?", "taskId": root, "routeTo": "user"}),
            CallOptions::default(),
        )
        .await
        .unwrap()["ask"]["id"]
        .clone();
    h.ok("ask.dismiss", json!({"id": ask})).await;
    settle().await;
    let told = sent(&h);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("Which database?") && told[0].contains("do not ask it again"));
}

/// Its worker had asked the person the same five seconds before (real Claude, 12/23).
#[tokio::test]
async fn a_leader_takes_its_own_question_back_and_nobody_elses() {
    let h = Harness::new(true).await;
    let (leader, root) = planning(&h).await;
    let ask = json!({"body": "Which phone number?", "taskId": root, "routeTo": "user"});
    let own = h
        .call_as(&leader, "ask.create", ask.clone(), CallOptions::default())
        .await
        .unwrap()["ask"]["id"]
        .clone();
    let persons = h.ok("ask.create", ask).await["ask"]["id"].clone();
    let dismiss = |id: &serde_json::Value| {
        h.call_as(
            &leader,
            "ask.dismiss",
            json!({"id": id, "reason": "asked twice"}),
            CallOptions::default(),
        )
    };
    assert_eq!(dismiss(&own).await.unwrap()["ask"]["state"], "dismissed");
    assert!(dismiss(&persons).await.is_err());
    settle().await;
    // It took the question back itself: nothing tells it to settle it.
    assert!(sent(&h).is_empty());
}

/// It found the conflict six seconds after it had asked whether to merge (real Claude, 12/25).
#[tokio::test]
async fn quoll_takes_its_own_question_back() {
    let h = Harness::new(true).await;
    let (leader, _) = planning(&h).await;
    let quoll = h.agent(RunRole::Captain, None);
    let ask = json!({"body": "Merge it?", "routeTo": "user"});
    let own = h.call_as(&quoll, "ask.create", ask.clone(), CallOptions::default());
    let own = own.await.unwrap()["ask"]["id"].clone();
    let persons = h.ok("ask.create", ask).await["ask"]["id"].clone();
    // Its next session is the same Quoll.
    for (by, id, may) in [
        (&quoll, &persons, false),
        (&leader, &own, false),
        (&h.agent(RunRole::Captain, None), &own, true),
    ] {
        let p = json!({"id": id});
        let done = h.call_as(by, "ask.dismiss", p, CallOptions::default());
        assert_eq!(done.await.is_ok(), may, "{id}");
    }
}

/// The leader as a daemon restart leaves it: its old run is over and a new one goes on for it.
fn after_restart(h: &Harness, old: &crate::caller::Caller) -> crate::caller::Caller {
    use captain_core::domains::runs::{CreateRunParams, TransitionParams};
    use captain_core::{Confidence, RunState};
    let was = old.run.clone().unwrap();
    let end = TransitionParams {
        id: was.id.clone(),
        to: RunState::Interrupted,
        confidence: Confidence::Certain,
        signal: None,
        exit_code: None,
    };
    let next: CreateRunParams = serde_json::from_value(json!({
        "taskId": was.task_id, "role": "leader", "adapter": "fake", "model": "haiku", "cwd": "/tmp",
        "runToken": format!("tok-{:032}", 7), "logPath": "/tmp/x.log", "resumedFrom": was.id,
    }))
    .unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &end))
        .unwrap();
    let id = h
        .store
        .command_as("system", |c, ctx| c.run_create(ctx, &next))
        .unwrap()
        .run
        .run
        .id;
    crate::caller::Caller {
        actor: format!("run:{id}"),
        run: Some(crate::caller::CallerRun { id, ..was }),
        ..old.clone()
    }
}

/// Its card was still open, and it was told that it had not asked; repeating the question then
/// made a second card.
#[tokio::test]
async fn a_leader_that_goes_on_after_a_restart_still_owns_its_open_question() {
    let h = Harness::new(true).await;
    let (leader, root) = planning(&h).await;
    let ask = json!({"body": "Which database?", "taskId": root, "routeTo": "user"});
    let ask = h
        .call_as(&leader, "ask.create", ask, CallOptions::default())
        .await
        .unwrap()["ask"]["id"]
        .clone();
    let leader = after_restart(&h, &leader);
    let net = &h.domains.leader_questions;
    for _ in 0..2 {
        net.on_turn_ended(
            &run_of(&leader),
            "I still need an answer: Postgres or SQLite?",
        )
        .await
        .unwrap();
    }
    assert!(sent(&h).is_empty(), "{:?}", sent(&h));
    assert_eq!(questions(&h, &root).await.len(), 1);
    // It can take that question back, too.
    let back = json!({"id": ask, "reason": "settled"});
    h.call_as(&leader, "ask.dismiss", back, CallOptions::default())
        .await
        .unwrap();
}

#[test]
fn approving_the_plan_is_not_a_second_question() {
    assert!(asks_beyond_approval(PLAN_AND_QUESTIONS));
    assert!(!asks_beyond_approval(
        "The plan is ready. Do you approve it?"
    ));
    assert!(!asks_beyond_approval("计划已提交，请你批准。"));
    assert!(asks_beyond_approval("计划已提交，请你批准。\n用哪个域名？"));
}

#[test]
fn questions_and_requests_but_not_reports() {
    assert!(asks_the_person("Done with step 1.\n\nShould I merge it?"));
    assert!(asks_the_person("需要你确认一下方案"));
    assert!(asks_the_person("Please approve the two drafts."));
    assert!(!asks_the_person(
        "Which one? I asked earlier.\n\nAll done now."
    ));
    assert!(!asks_the_person("新建并批准了两个子任务"));
    let address = "`GET /bookings?status=cancelled` 会列出已取消的预订。目前没有需要你处理的事。";
    assert!(!asks_the_person(address));
    assert!(!asks_the_person(&address.replace('`', "")));
    assert!(!asks_the_person("It now reads `a ? b : c`."));
    assert!(asks_the_person("Which one, `a` or `b`?"));
    assert!(asks_the_person("登录页先做哪个版本?A 还是 B"));
    assert!(asks_the_person("用 `/list?all=1` 还是 `/all`?"));
    assert!(!asks_the_person("交给你决定的事已经转交"));
    assert!(!asks_the_person("不需要你处理"));
    assert!(!asks_the_person("在需要你决定时转交给你"));
    assert!(asks_the_person("现在需要你决定用哪个库"));
    assert!(!asks_the_person(
        "Nothing needs you; let me know if you want changes."
    ));
    assert!(!asks_the_person(
        "I will ask if you need to decide, let me know"
    ));
}

#[test]
fn a_relayed_status_or_an_offer_to_go_on_asks_nothing() {
    // The lead passing on a worker's progress, ending on an offer (Mac mini 12/19).
    assert!(!asks_the_person(
        "worker 汇报：参数解析写完了，测试在跑。\n\n要我继续盯着吗？"
    ));
    assert!(!asks_the_person(
        "Tests pass on the worker's branch. Shall I continue?"
    ));
    assert!(!asks_the_person("Step 2 is done. Anything else?"));
    // The worker's own question, quoted: the lead answers those itself or routes them.
    assert!(!asks_the_person(
        "worker 说：「用 clap 还是手写解析？」我让它用 clap。"
    ));
    assert!(!asks_the_person(
        "Worker update:\n> Should I add a CHANGELOG?\nTold it yes."
    ));
    // A real question to the person still counts, next to an offer too.
    assert!(asks_the_person(
        "要加一个子任务补 CHANGELOG，还是去掉这条要求？"
    ));
    assert!(asks_the_person(
        "Should I merge it, or wait for review? Shall I continue?"
    ));
    assert!(asks_the_person("参数解析写完了。要不要也支持 --json？"));
    assert!(!asks_the_person(
        "导出页改好了，正在验收。通过后我会发卡片请你在打印预览里看一眼。"
    ));
    assert!(!asks_the_person("改完再请你确认。"));
    assert!(asks_the_person("会议室的容量需要你决定。"));
    assert!(asks_the_person("将配置改成按月结算需要你确认。"));
    assert!(asks_the_person(
        "通过后我会发卡片请你看一眼。现在需要你决定用哪个库。"
    ));
    assert!(asks_the_person("我会接着做导出，请你先定一下文件名。"));
}
