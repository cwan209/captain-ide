#![allow(clippy::many_single_char_names)]
//! Luke 12/21: a draft tree's plan is written by its leader, not Captain. The leader started on
//! the draft (its brief: `scheduler/leader_guide.rs`) submits like Captain, hears the send-back and the person's
//! comments, cannot approve anything before the person does, and leads the tree after.

use captain_core::RunRole;
use captain_core::domains::tasks::SetLeaderParams;
use captain_protocol::ErrorCode;
use serde_json::{Value, json};

use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};

fn sent_to(h: &Harness, run: &str) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Send(to, t) if to == run => Some(t),
            _ => None,
        })
        .collect()
}

fn to_captain(h: &Harness) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Relay(t) | RunCall::Notify(t) => Some(t),
            _ => None,
        })
        .collect()
}

async fn as_leader(h: &Harness, l: &crate::caller::Caller, method: &str, params: Value) -> Value {
    h.call_as(l, method, params, CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{method}: {e:?}"))
}

#[tokio::test]
async fn the_draft_trees_leader_writes_and_submits_its_plan() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "KV cache", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // `run.start --role leader` on the draft (the runs domain is not in this harness): a live
    // leader run on the tree, recorded as its leader.
    let l = h.agent(RunRole::Leader, Some(&root));
    let run = l.run.as_ref().unwrap().id.clone();
    let p = SetLeaderParams {
        id: root.clone(),
        run_id: run.clone(),
    };
    h.store
        .command_as("system", |c, ctx| c.task_set_leader(ctx, &p))
        .unwrap();

    let child = as_leader(
        &h,
        &l,
        "task.create",
        json!({"title": "engine", "brief": "b", "acceptance": "a", "parentId": root, "phase": "draft"}),
    )
    .await["task"]
        .clone();
    draft(&h, Some(&l), "bench", &json!(root)).await;
    // Nothing is approved before the person approves the whole plan.
    let e = h
        .call_as(
            &l,
            "plan.approve",
            json!({"id": child["id"], "expectVersion": child["version"]}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Forbidden);
    // Like Captain, it cannot submit subtasks without prose.
    let e = h
        .call_as(
            &l,
            "plan.submit",
            json!({"id": root}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
    as_leader(
        &h,
        &l,
        "plan.setProse",
        json!({"id": root, "prose": "### Goal\nship it", "expectVersion": 0}),
    )
    .await;
    let review = as_leader(&h, &l, "plan.submit", json!({"id": root})).await["ask"].clone();
    assert_eq!(review["kind"], "plan_review");

    // The person's comment and send-back go to the leader, not Captain.
    h.ok(
        "comment.add",
        json!({"taskId": child["id"], "field": "brief", "quote": "b", "body": "which b?"}),
    )
    .await;
    h.domains.comments.flush().await;
    settle().await;
    h.ok(
        "ask.answer",
        json!({"id": review["id"], "text": "too coarse"}),
    )
    .await;
    settle().await;
    let heard = sent_to(&h, &run).join("\n");
    assert!(heard.contains("which b?"), "{heard}");
    assert!(heard.contains("too coarse"), "{heard}");
    assert!(
        !to_captain(&h)
            .iter()
            .any(|t| t.contains("which b?") || t.contains("too coarse")),
        "Quoll heard it too"
    );

    // Approved: the same leader leads it, no second one.
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    settle().await;
    let task = h.ok("task.get", json!({"id": root})).await;
    assert_eq!(task["task"]["leaderRunId"], json!(run));
}

#[tokio::test]
async fn a_plan_its_leader_kept_whole_is_sent_back_to_it() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "Typo", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let l = h.agent(RunRole::Leader, Some(&root));
    let run = l.run.as_ref().unwrap().id.clone();
    let p = SetLeaderParams {
        id: root.clone(),
        run_id: run.clone(),
    };
    h.store
        .command_as("system", |c, ctx| c.task_set_leader(ctx, &p))
        .unwrap();
    // No subtasks: the only draft is the root the person created.
    let review = as_leader(&h, &l, "plan.submit", json!({"id": root})).await["ask"].clone();
    h.ok(
        "ask.answer",
        json!({"id": review["id"], "text": "say which file"}),
    )
    .await;
    settle().await;
    let heard = sent_to(&h, &run).join("\n");
    assert!(heard.contains("say which file"), "{heard}");
}

/// Exploratory test 12/23: with the leader gone, the root the person created was the only draft, so
/// the plan passed for the person's own and their note went to nobody. Sent to Captain it was no
/// better: Captain did nothing with it (12/24). The leader is resumed.
#[tokio::test]
async fn a_note_on_a_plan_whose_leader_is_gone_wakes_it() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "Typo", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let l = h.agent(RunRole::Leader, Some(&root));
    let run = l.run.as_ref().unwrap().id.clone();
    let review = as_leader(&h, &l, "plan.submit", json!({"id": root})).await["ask"].clone();
    let end = serde_json::from_value(json!({"id": run, "to": "exited", "confidence": "certain"}))
        .unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &end))
        .unwrap();
    h.ok(
        "ask.answer",
        json!({"id": review["id"], "text": "say which file"}),
    )
    .await;
    settle().await;
    let heard = sent_to(&h, &run).join("\n");
    assert!(heard.contains("say which file"), "{heard}");
}

/// The send-back lists the open comments, so one still waiting to go out is not sent again.
#[tokio::test]
async fn a_comment_written_just_before_a_send_back_reaches_the_leader_once() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "Typo", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let l = h.agent(RunRole::Leader, Some(&root));
    let run = l.run.as_ref().unwrap().id.clone();
    let review = as_leader(&h, &l, "plan.submit", json!({"id": root})).await["ask"].clone();
    h.ok(
        "comment.add",
        json!({"taskId": root, "field": "node", "body": "make it smaller"}),
    )
    .await;
    settle().await;
    h.ok("ask.answer", json!({"id": review["id"], "text": "revise"}))
        .await;
    settle().await;
    h.domains.comments.flush().await;
    settle().await;
    let heard = sent_to(&h, &run).join("\n");
    assert_eq!(heard.matches("make it smaller").count(), 1, "{heard}");
}

async fn draft(
    h: &Harness,
    l: Option<&crate::caller::Caller>,
    title: &str,
    under: &Value,
) -> Value {
    let mut p = json!({"title": title, "brief": "b", "acceptance": "a", "phase": "draft"});
    if !under.is_null() {
        p["parentId"] = under.clone();
    }
    match l {
        Some(l) => as_leader(h, l, "task.create", p).await["task"]["id"].clone(),
        None => h.ok("task.create", p).await["task"]["id"].clone(),
    }
}

/// A plan's parts with nothing missing.
fn fast_reads() -> Value {
    json!({"goal": "Fast reads", "opening": {
        "problem": "Slow.",
        "today": {"text": "Each read asks the disk."},
        "after": {"text": "Most ask the memory.", "drawing": "flowchart LR\n  a --> b"},
        "approach": "The engine first.",
    }})
}

async fn submit(
    h: &Harness,
    l: &crate::caller::Caller,
    root: &Value,
) -> Result<Value, captain_protocol::ErrorBody> {
    h.call_as(
        l,
        "plan.submit",
        json!({"id": root}),
        CallOptions::default(),
    )
    .await
}

/// Luke 12/24: the page went from the goal straight to the tasks.
#[tokio::test]
async fn a_leaders_plan_with_several_subtasks_needs_an_opening() {
    let h = Harness::new(true).await;
    let root = draft(&h, None, "KV cache", &Value::Null).await;
    let l = h.agent(RunRole::Leader, root.as_str());
    let write =
        |parts: Value, version: u32| json!({"id": root, "parts": parts, "expectVersion": version});
    draft(&h, Some(&l), "engine", &root).await;
    draft(&h, Some(&l), "eviction", &root).await;
    let bare = write(json!({"goal": "Fast reads"}), 0);
    as_leader(&h, &l, "plan.setParts", bare).await;
    submit(&h, &l, &root).await.unwrap();

    draft(&h, Some(&l), "bench", &root).await;
    let e = submit(&h, &l, &root).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
    assert!(e.message.contains("`opening` is missing"), "{}", e.message);
    let full = json!({"goal": "Fast reads", "opening": {
        "problem": "A read takes 80 ms.",
        "today": {"text": "Each read asks the disk."},
        "after": {"text": "Most ask the memory.", "drawing": "flowchart LR\n  read --> cache --> disk"},
        "approach": "The engine first.",
    }});
    as_leader(&h, &l, "plan.setParts", write(full, 1)).await;
    submit(&h, &l, &root).await.unwrap();
}

/// Luke 12/25: a website's plan shows how it will look. A leader that forgets hears it; one word
/// on why there is none is enough.
#[tokio::test]
async fn a_plan_with_pages_needs_a_mockup_or_a_reason() {
    let h = Harness::new(true).await;
    let root = draft(&h, None, "Pottery website", &Value::Null).await;
    let l = h.agent(RunRole::Leader, root.as_str());
    draft(&h, Some(&l), "Public pages", &root).await;
    let bare = json!({"id": root, "parts": {"goal": "A site"}, "expectVersion": 0});
    as_leader(&h, &l, "plan.setParts", bare).await;
    // One subtask is worth a second look, but its page may be the whole work.
    let e = submit(&h, &l, &root).await.unwrap_err();
    assert!(!e.message.contains("draw a mockup"), "{}", e.message);
    h.rt.clock.advance(60_000);

    draft(&h, Some(&l), "Bookings", &root).await;
    let e = submit(&h, &l, &root).await.unwrap_err();
    assert!(e.message.contains("draw a mockup"), "{}", e.message);
    let why = json!({"id": root, "without": "Only its server changes.", "expectVersion": 1});
    as_leader(&h, &l, "plan.setMockup", why).await;
    submit(&h, &l, &root).await.unwrap();
}

/// A website passed every criterion and was plain: none was about its look (Luke 12/25).
#[tokio::test]
async fn a_mockup_needs_a_criterion_that_holds_the_pages_to_it() {
    let h = Harness::new(true).await;
    let root = draft(&h, None, "Pottery website", &Value::Null).await;
    let l = h.agent(RunRole::Leader, root.as_str());
    draft(&h, Some(&l), "Public pages", &root).await;
    let last = draft(&h, Some(&l), "Bookings", &root).await;
    let bare = json!({"id": root, "parts": {"goal": "A site"}, "expectVersion": 0});
    as_leader(&h, &l, "plan.setParts", bare).await;
    let mockup = json!({"id": root, "html": "<html>home", "expectVersion": 1,
        "pages": [{"title": "Home", "at": "#home"}]});
    as_leader(&h, &l, "plan.setMockup", mockup).await;
    let e = submit(&h, &l, &root).await.unwrap_err();
    assert!(e.message.contains("hold"), "{}", e.message);
    let look = "- At 1280 the photo has the full width, as page `#home`";
    let better = json!({"id": last, "patch": {"acceptance": look}, "expectVersion": 0});
    as_leader(&h, &l, "task.update", better).await;
    h.rt.clock.advance(60_000);
    submit(&h, &l, &root).await.unwrap();
}

#[tokio::test]
async fn a_plan_with_gaps_is_refused_twice_at_most() {
    let h = Harness::new(true).await;
    let root = draft(&h, None, "KV cache", &Value::Null).await;
    let l = h.agent(RunRole::Leader, root.as_str());
    for title in ["engine", "eviction", "bench"] {
        draft(&h, Some(&l), title, &root).await;
    }
    let prose = json!({"id": root, "prose": "ship it", "expectVersion": 0});
    as_leader(&h, &l, "plan.setProse", prose).await;
    assert!(submit(&h, &l, &root).await.is_err());
    // Twice in one command: nobody read the refusal, so it does not count.
    assert!(submit(&h, &l, &root).await.is_err());
    h.rt.clock.advance(60_000);
    assert!(submit(&h, &l, &root).await.is_err());
    h.rt.clock.advance(60_000);
    let review = submit(&h, &l, &root).await.unwrap()["ask"].clone();
    assert!(
        review["body"].as_str().unwrap().contains("not complete"),
        "{review}"
    );

    // Sent back, the plan is held to the rules again.
    h.ok("ask.answer", json!({"id": review["id"], "text": "redo it"}))
        .await;
    settle().await;
    assert!(submit(&h, &l, &root).await.is_err());
}

/// Luke 12/24: seven tasks in one row, planned twice.
#[tokio::test]
async fn a_plan_with_seven_side_by_side_or_a_long_row_goes_back_to_its_leader() {
    let h = Harness::new(true).await;
    let root = draft(&h, None, "KV cache", &Value::Null).await;
    let l = h.agent(RunRole::Leader, root.as_str());
    let mut tasks = Vec::new();
    for title in ["one", "two", "three", "four", "five", "six", "seven"] {
        tasks.push(draft(&h, Some(&l), title, &root).await);
    }
    for w in tasks.windows(2) {
        let p = json!({"blockerId": w[0], "blockedId": w[1]});
        as_leader(&h, &l, "task.addDep", p).await;
    }
    let p = json!({"id": root, "parts": fast_reads(), "expectVersion": 0});
    as_leader(&h, &l, "plan.setParts", p).await;
    let e = submit(&h, &l, &root).await.unwrap_err();
    assert!(
        e.message
            .contains("1. \"KV cache\" has 7 subtasks side by side"),
        "{}",
        e.message
    );
    assert!(
        e.message
            .contains("2. Under \"KV cache\" nothing runs side by side: its 7"),
        "{}",
        e.message
    );

    h.rt.clock.advance(60_000);
    let part = draft(&h, Some(&l), "Reads are fast", &root).await;
    for t in &tasks[1..] {
        let v = h.ok("task.get", json!({"id": t})).await["task"]["version"].clone();
        let p = json!({"id": t, "newParentId": part, "expectVersion": v});
        as_leader(&h, &l, "task.move", p).await;
    }
    // Four of them still wait one for the other, which was said once and may be right.
    let review = submit(&h, &l, &root).await.unwrap()["ask"].clone();
    assert!(
        !review["body"].as_str().unwrap().contains("side by side"),
        "{review}"
    );
}

#[tokio::test]
async fn a_leader_that_does_not_group_gets_through_and_the_card_says_so() {
    let h = Harness::new(true).await;
    let root = draft(&h, None, "KV cache", &Value::Null).await;
    let l = h.agent(RunRole::Leader, root.as_str());
    for title in ["one", "two", "three", "four", "five", "six", "seven"] {
        draft(&h, Some(&l), title, &root).await;
    }
    let p = json!({"id": root, "parts": fast_reads(), "expectVersion": 0});
    as_leader(&h, &l, "plan.setParts", p).await;
    let e = submit(&h, &l, &root).await.unwrap_err();
    assert!(e.message.contains("side by side"), "{}", e.message);
    assert!(e.message.contains("that goes through"), "{}", e.message);
    // A reason given at once is an answer; the same words again are not.
    assert!(submit(&h, &l, &root).await.is_err());
    let why = json!({"id": root, "note": "Seven pages with nothing in common."});
    let review = as_leader(&h, &l, "plan.submit", why).await["ask"].clone();
    let body = review["body"].as_str().unwrap();
    assert!(body.contains("nothing in common"), "{body}");
    assert!(!body.contains("side by side"), "{body}");
    h.ok(
        "ask.answer",
        json!({"id": review["id"], "text": "one more look"}),
    )
    .await;
    settle().await;
    assert!(submit(&h, &l, &root).await.is_err());
    h.rt.clock.advance(60_000);
    let review = submit(&h, &l, &root).await.unwrap()["ask"].clone();
    let body = review["body"].as_str().unwrap();
    assert!(body.contains("more than four tasks side by side"), "{body}");

    // The person may have asked for a flat plan: refused once, and told that the next one passes.
    h.ok(
        "ask.answer",
        json!({"id": review["id"], "text": "no groups"}),
    )
    .await;
    settle().await;
    h.rt.clock.advance(60_000);
    let e = submit(&h, &l, &root).await.unwrap_err();
    assert!(e.message.contains("that goes through"), "{}", e.message);
    h.rt.clock.advance(60_000);
    submit(&h, &l, &root).await.unwrap();
    h.ok("plan.check", json!({"id": root})).await;

    // Its checker knows what they asked for, and does not report it.
    let briefs: Vec<String> = h
        .runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Start(r) if r.role == RunRole::Verifier => Some(r.brief),
            _ => None,
        })
        .collect();
    let brief = briefs.last().expect("a plan check");
    assert!(brief.contains("## What the person asked for"), "{brief}");
    assert!(brief.ends_with("- no groups"), "{brief}");
}

/// Luke 12/25: the page showed him a data model in code and a paragraph of library names.
#[tokio::test]
async fn a_brief_the_person_cannot_read_goes_back_to_its_leader() {
    let h = Harness::new(true).await;
    let root = draft(&h, None, "KV cache", &Value::Null).await;
    let l = h.agent(RunRole::Leader, root.as_str());
    let task = draft(&h, Some(&l), "engine", &root).await;
    draft(&h, Some(&l), "bench", &root).await;
    let prose = json!({"id": root, "prose": "ship it", "expectVersion": 0});
    as_leader(&h, &l, "plan.setProse", prose).await;
    let brief = async |text: &str| {
        let now = h.ok("task.get", json!({"id": task})).await["task"]["version"].clone();
        let p = json!({"id": task, "patch": {"brief": text}, "expectVersion": now});
        as_leader(&h, &l, "task.update", p).await;
    };
    brief("Reads are fast.\n\n```rust\nfn get() {}\n```").await;
    let e = submit(&h, &l, &root).await.unwrap_err();
    assert!(
        e.message.contains("the brief of \"engine\""),
        "{}",
        e.message
    );
    assert!(e.message.contains("## For the agent"), "{}", e.message);
    brief("Reads are fast.\n\n## For the agent\n\n```rust\nfn get() {}\n```").await;
    submit(&h, &l, &root).await.unwrap();
}
