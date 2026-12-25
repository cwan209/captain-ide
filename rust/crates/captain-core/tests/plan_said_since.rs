#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A changed mind reaches the task that comes from it in the person's own words (real Claude, 12/25).

use captain_core::domains::asks::AnswerParams;
use captain_core::domains::captain::AddMessageParams;
use captain_core::domains::plans::{SetPartsParams, TYPED_MARK};
use captain_core::domains::runs::CreateRunParams;
use captain_core::domains::tasks::{ApproveParams, LogParams, TaskCreateParams};
use captain_core::{Core, Ctx, TaskPhase};
use serde_json::json;

fn at(minute: u32) -> Ctx {
    Ctx::new("captain", format!("2026-12-25T12:{minute:02}:00.000Z"))
}

fn child(core: &mut Core, minute: u32, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(str::to_owned),
        phase: Some(if parent.is_none() {
            TaskPhase::Draft
        } else {
            TaskPhase::Approved
        }),
        ..TaskCreateParams::default()
    };
    core.task_create(&at(minute), &p).unwrap().result.task.id
}

#[test]
fn a_task_made_from_a_message_after_the_approval_quotes_it() {
    let mut core = Core::open_in_memory().unwrap();
    let root = child(&mut core, 0, "Booking", None);
    let run: CreateRunParams = serde_json::from_value(
        json!({"role": "captain", "adapter": "claude-code", "model": "opus",
        "runToken": "k0123456789012345678901234567890123456789", "logPath": "/l", "cwd": "/w"}),
    )
    .unwrap();
    let run = core.run_create(&at(0), &run).unwrap().result.run.run.id;
    let say = |core: &mut Core, minute: u32, kind: &str, body: &str| {
        let p: AddMessageParams = serde_json::from_value(json!({
            "runId": run, "turnId": format!("t_{minute}"), "origin": "user",
            "kind": kind, "body": body,
        }))
        .unwrap();
        core.captain_add_message(&at(minute), &p).unwrap();
    };
    say(&mut core, 1, "user_text", "let people book until 23:00");
    say(&mut core, 1, "event", &format!("task {root} created"));

    let parts: SetPartsParams = serde_json::from_value(json!({
        "id": root, "expectVersion": 0,
        "parts": {"goal": "g", "decisions": [{"choice": "Until 23:00", "why": "w"}]}
    }))
    .unwrap();
    core.plan_set_parts(&at(2), &parts).unwrap();
    let first = child(&mut core, 2, "The list", Some(&root));
    let p = ApproveParams {
        id: root.clone(),
        expect_version: core.task_row(&root).unwrap().version,
        seen: None,
    };
    core.plan_approve(&at(3), &p).unwrap();
    assert!(core.plan_said_since(&first).unwrap().is_empty());
    assert!(
        !core
            .task_brief(&first)
            .unwrap()
            .brief
            .contains("After the approval")
    );

    say(&mut core, 4, "user_text", "how far are you?");
    say(&mut core, 5, "user_text", "until 18:00,\nnot 23:00");
    let newer = child(&mut core, 5, "Close earlier", Some(&root));
    say(&mut core, 5, "event", &format!("task {newer} created"));
    let line = "- “until 18:00, not 23:00” (the task “Close earlier” comes from this)";
    // The check of the whole reads the same plan.
    for id in [&newer, &first, &root] {
        assert_eq!(core.plan_said_since(id).unwrap(), [line]);
        let brief = core.task_brief(id).unwrap().brief;
        let (old, new) = (brief.find("- Until 23:00"), brief.find(line));
        assert!(old.is_some() && old < new, "{brief}");
    }

    // Changed again, in a task that stood already: the newest last.
    say(&mut core, 6, "user_text", "make it 20:00");
    say(&mut core, 6, "event", &format!("task {newer} changed"));
    let last = "- “make it 20:00” (the task “Close earlier” was told of this)";
    assert_eq!(core.plan_said_since(&first).unwrap(), [line, last]);

    // Read together with a question: which of the two the task is for, nobody knows.
    say(&mut core, 7, "user_text", "all or nothing");
    say(&mut core, 7, "event", &format!("task {newer} perhaps"));
    let perhaps = "- “all or nothing” (perhaps for the task “Close earlier”)";
    assert_eq!(core.plan_said_since(&first).unwrap()[2], perhaps);
}

/// Said to the leader or on the plan's page it was held against the approved plan all the same
/// (exploratory HS168, 12/25).
#[test]
fn words_to_a_leader_and_comments_on_the_plan_are_quoted_below() {
    let mut core = Core::open_in_memory().unwrap();
    let root = child(&mut core, 0, "Booking", None);
    let parts: SetPartsParams = serde_json::from_value(json!({
        "id": root, "expectVersion": 0,
        "parts": {"goal": "g", "decisions": [{"choice": "Until 23:00", "why": "w"}]}
    }))
    .unwrap();
    core.plan_set_parts(&at(1), &parts).unwrap();
    let part = child(&mut core, 1, "The list", Some(&root));
    let leaf = child(&mut core, 1, "Its page", Some(&part));
    let person = |minute: u32| Ctx::new("user", at(minute).now);
    let to_leader = |core: &mut Core, minute: u32, task: &str, text: &str| {
        let p = LogParams {
            id: task.into(),
            kind: "note".into(),
            text: format!("{TYPED_MARK} leader r_1 (message): {text}"),
        };
        core.task_log(&person(minute), &p).unwrap();
    };
    let on_plan = |core: &mut Core, minute: u32, text: &str| {
        let p = json!({"taskId": root, "field": "plan_prose", "quote": "Until 23:00",
            "prefix": "", "suffix": "", "body": text});
        let p = serde_json::from_value(p).unwrap();
        core.comment_add(&person(minute), &p).unwrap();
    };
    to_leader(&mut core, 2, &root, "before the approval");
    on_plan(&mut core, 2, "before it too");
    let p = ApproveParams {
        id: root.clone(),
        expect_version: core.task_row(&root).unwrap().version,
        seen: None,
    };
    core.plan_approve(&at(3), &p).unwrap();
    assert!(core.plan_said_since(&leaf).unwrap().is_empty());

    to_leader(&mut core, 4, &root, "until 18:00 (sharp): not 23:00");
    to_leader(&mut core, 5, &root, "go on");
    let ask = json!({"taskId": root, "body": "The leader of \"Booking\" (t_1) is waiting on you:\nSundays\ntoo?", "routeTo": "user"});
    let ask = serde_json::from_value(ask).unwrap();
    let ask = core
        .ask_create(&Ctx::new("run:r_1", at(6).now), &ask)
        .unwrap();
    let id = ask.result.ask.id;
    let text = "no Sundays".into();
    let p = AnswerParams { id, text };
    let answered = core.ask_answer_recording(&person(7), &p).unwrap();
    let page = answered.result.ask.decision_wiki_id.unwrap();
    let page = core.wiki_show(&page).unwrap().page;
    assert_eq!(page.title, "Sundays · no Sundays");
    assert!(!page.body.contains("waiting on you"), "{}", page.body);
    on_plan(&mut core, 8, "make it 20:00");
    to_leader(&mut core, 9, &part, "a table, no cards");

    let sent = "- “until 18:00 (sharp): not 23:00” (said to the agent that leads “Booking”)";
    let answered = "- “no Sundays” (their answer when an agent asked: “Sundays too?”)";
    let comment = "- “make it 20:00” (a comment on “Until 23:00” in the plan)";
    let nearer = "- “a table, no cards” (said to the agent that leads “The list”)";
    assert_eq!(
        core.plan_said_since(&leaf).unwrap(),
        [sent, answered, comment, nearer]
    );
    assert_eq!(
        core.plan_said_since(&part).unwrap(),
        [sent, answered, comment]
    );
    // Its own check reads what its own leader was told.
    assert_eq!(core.plan_said_since(&root).unwrap(), [comment]);
    assert!(core.task_brief(&leaf).unwrap().brief.contains(sent));
}
