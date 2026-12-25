#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A changed mind reaches the task that comes from it in the person's own words (real Claude, 12/25).

use captain_core::domains::captain::AddMessageParams;
use captain_core::domains::plans::SetPartsParams;
use captain_core::domains::runs::CreateRunParams;
use captain_core::domains::tasks::{ApproveParams, TaskCreateParams};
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
