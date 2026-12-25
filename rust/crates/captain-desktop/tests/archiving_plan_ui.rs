//! Headless tests of archiving from the plan page's task table and of taking a restore back.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::live::Reply;
use captain_desktop::store::model::Data;
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};
use support::{TestApp, node};

const ROOT: &str = "t_00000000000000000000000000000001";
const ONE: &str = "t_00000000000000000000000000000002";
const TWO: &str = "t_00000000000000000000000000000003";
/// Under `TWO`, which has nothing else.
const KID: &str = "t_00000000000000000000000000000004";
const THREE: &str = "t_00000000000000000000000000000005";
const TASKS: [(&str, Option<&str>, &str); 5] = [
    (ROOT, None, "根"),
    (ONE, Some(ROOT), "甲"),
    (TWO, Some(ROOT), "乙"),
    (KID, Some(TWO), "乙一"),
    (THREE, Some(ROOT), "丙"),
];
const ROWS: [&str; 4] = [
    "table-row-t_00000000000000000000000000000002",
    "table-row-t_00000000000000000000000000000003",
    "table-row-t_00000000000000000000000000000004",
    "table-row-t_00000000000000000000000000000005",
];

/// `TWO` waits for `ONE`, and `THREE` for `TWO`.
fn tree(phase: &str, without: &[&str]) -> Value {
    let at = "2026-12-22T00:00:00Z";
    let task = |&(id, parent, title): &(&str, Option<&str>, &str)| {
        json!({
            "id": id, "parentId": parent, "ord": 0, "title": title, "brief": "b",
            "acceptance": "- a", "phase": phase, "intent": "todo", "archivedAt": null,
            "model": null, "effort": null, "size": null, "leaderRunId": null, "pickedRunId": null,
            "repo": null, "isOption": false, "noRepo": true, "version": 3, "createdAt": at,
            "updatedAt": at, "displayState": "todo", "ready": false, "wave": null,
            "onCriticalPath": false, "currentRunId": null, "childCount": 0, "verdict": null,
            "badges": {"total": 0, "done": 0, "running": 0, "failed": 0, "asksForUser": 0,
                       "costUsd": 0, "costIsEstimate": false, "ownCostUsd": 0},
        })
    };
    let there = |id: &str| !without.contains(&id);
    let nodes: Vec<Value> = TASKS.iter().filter(|t| there(t.0)).map(task).collect();
    let deps: Vec<Value> = [(ONE, TWO), (TWO, THREE)]
        .iter()
        .filter(|(a, b)| there(a) && there(b))
        .map(|(a, b)| json!({"blockerId": a, "blockedId": b}))
        .collect();
    json!({"nodes": nodes, "deps": deps})
}

fn list(without: &[&str]) -> Data {
    let all = TASKS.iter().filter(|t| !without.contains(&t.0));
    Data {
        nodes: all.map(|t| node(t.0, t.1, t.2, "todo")).collect(),
        connected: true,
        loaded: true,
        ..Data::default()
    }
}

/// The plan page of a tree whose tasks are all in `phase`.
fn plan(cx: &mut TestAppContext, phase: &'static str) -> TestApp {
    let app = support::open(cx, list(&[]));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "task.tree" => tree(phase, &[]),
                    "plan.get" => json!({"plan": null, "markdown": "# 根\n", "sections": []}),
                    _ => json!({}),
                })
            });
        });
    });
    let (id, tab) = (ROOT.into(), TaskTab::Plan);
    app.go(cx, Route::Task { id, tab });
    app
}

fn hold(app: &TestApp, cx: &mut TestAppContext, method: &str) -> async_channel::Sender<Reply> {
    cx.update(|cx| app.store.update(cx, |s, _| s.hold(method)))
}

fn send(cx: &mut TestAppContext, to: &async_channel::Sender<Reply>, reply: Reply) {
    to.try_send(reply).unwrap();
    cx.run_until_parked();
}

fn busy() -> Reply {
    Err(CaptainError::new(ErrorCode::Conflict, "busy"))
}

/// Presses `key` in the menu of `row`, and yes to its question.
fn pick(app: &TestApp, cx: &mut TestAppContext, row: &'static str, key: &str) {
    app.window(cx, |w, cx| w.right_click(row, cx));
    for key in [key, "tab", "enter"] {
        app.window(cx, |w, cx| w.press(key, cx));
    }
}

fn label(app: &TestApp, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
    app.window(cx, |w, _| Some(w.try_find(id)?.label()?.to_owned()))
}

/// What the table says of each task, and where its row is.
fn rows(app: &TestApp, cx: &mut TestAppContext) -> Vec<(String, f32)> {
    app.window(cx, |w, _| {
        let found = ROWS.into_iter().filter_map(|id| w.try_find(id));
        found
            .map(|r| (r.label().unwrap().to_owned(), r.bounds().origin.y.into()))
            .collect()
    })
}

/// The numbers of the rows that say it.
fn archiving(rows: &[(String, f32)]) -> Vec<&str> {
    let said = rows.iter().filter(|r| r.0.ends_with("归档中"));
    said.map(|r| r.0.split(' ').next().unwrap()).collect()
}

fn sent(app: &TestApp, cx: &mut TestAppContext, method: &str) -> usize {
    let calls = app.calls(cx);
    calls.iter().filter(|c| c.method == method).count()
}

#[gpui_kit::test]
fn the_table_shows_it_before_the_first_step(cx: &mut TestAppContext) {
    let app = plan(cx, "approved");
    let before = rows(&app, cx);
    assert_eq!((before.len(), archiving(&before).len()), (4, 0));
    let wait = hold(&app, cx, "task.addDep");
    let answer = hold(&app, cx, "task.archive");
    pick(&app, cx, ROWS[1], "d");
    assert_eq!(sent(&app, cx, "task.addDep"), 1, "丙 waits for 甲 first");
    assert_eq!(sent(&app, cx, "task.archive"), 0);
    let now = rows(&app, cx);
    assert_eq!(archiving(&now), ["2", "2.1"]);
    let places = |rows: &[(String, f32)]| rows.iter().map(|r| r.1).collect::<Vec<_>>();
    assert_eq!(places(&now), places(&before));
    // Not twice: the menu has it greyed.
    app.window(cx, |w, cx| w.right_click(ROWS[1], cx));
    for key in ["d", "escape"] {
        app.window(cx, |w, cx| w.press(key, cx));
    }
    assert_eq!(sent(&app, cx, "task.addDep"), 1);
    send(cx, &wait, Ok(json!({})));
    assert_eq!(sent(&app, cx, "task.archive"), 1);
    assert_eq!(archiving(&rows(&app, cx)), ["2", "2.1"]);
    // The sidebar's list is read before the page's own tree.
    let read = hold(&app, cx, "task.tree");
    send(cx, &answer, Ok(json!({})));
    app.set_data(cx, list(&[TWO, KID]));
    assert_eq!(archiving(&rows(&app, cx)), ["2", "2.1"]);
    send(cx, &read, Ok(tree("approved", &[TWO, KID])));
    let after = rows(&app, cx);
    assert_eq!((after.len(), archiving(&after).len()), (2, 0));
}

#[gpui_kit::test]
fn a_refused_step_puts_the_row_back_and_says_why(cx: &mut TestAppContext) {
    let app = plan(cx, "approved");
    let before = rows(&app, cx);
    // The archive stays held after its turn; the wait, which goes first, stops before it.
    for refused in ["task.archive", "task.addDep"] {
        let answer = hold(&app, cx, refused);
        pick(&app, cx, ROWS[1], "d");
        assert_eq!(archiving(&rows(&app, cx)), ["2", "2.1"], "{refused}");
        assert_eq!(label(&app, cx, "plan-notice"), None, "the last failure");
        send(cx, &answer, busy());
        assert_eq!(rows(&app, cx), before, "{refused}");
        let why = label(&app, cx, "plan-notice").unwrap();
        assert!(why.contains("busy"), "{why}");
    }
}

#[gpui_kit::test]
fn a_merge_shows_it_before_it_reads_the_tree(cx: &mut TestAppContext) {
    let app = plan(cx, "approved");
    let before = rows(&app, cx);
    for refused in ["task.tree", "task.update"] {
        let read = hold(&app, cx, "task.tree");
        let step = hold(&app, cx, "task.update");
        let updates = sent(&app, cx, "task.update");
        pick(&app, cx, ROWS[0], "m");
        // What is under it moves to the other task.
        assert_eq!(archiving(&rows(&app, cx)), ["2"], "{refused}");
        assert_eq!(sent(&app, cx, "task.update"), updates, "it still reads");
        if refused == "task.tree" {
            send(cx, &read, busy());
        } else {
            send(cx, &read, Ok(tree("approved", &[])));
            assert_eq!(archiving(&rows(&app, cx)), ["2"]);
            send(cx, &step, busy());
        }
        send(cx, &read, Ok(tree("approved", &[])));
        assert_eq!(rows(&app, cx), before, "{refused}");
        let why = label(&app, cx, "plan-notice").unwrap();
        assert!(why.contains("busy"), "{why}");
    }
}

#[gpui_kit::test]
fn a_draft_is_deleted_or_merged_without_it(cx: &mut TestAppContext) {
    for (row, key, first) in [
        (ROWS[1], "d", "task.addDep"),
        (ROWS[0], "m", "task.update"),
        (ROWS[3], "d", "task.delete"),
    ] {
        let app = plan(cx, "draft");
        let _answer = hold(&app, cx, first);
        pick(&app, cx, row, key);
        assert_eq!(sent(&app, cx, first), 1);
        let now = rows(&app, cx);
        assert_eq!((now.len(), archiving(&now).len()), (4, 0), "{first}");
    }
}

/// `t_old` in the archive, restored; the list has it already or not yet.
fn restored(cx: &mut TestAppContext, listed: bool) -> (TestApp, async_channel::Sender<Reply>) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(match method {
                    "task.tree" => json!({"nodes": [{"id": "t_old", "title": "旧任务",
                        "displayState": "done", "archivedAt": "2026-12-19T00:00:00Z"}]}),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::Archive);
    app.window(cx, |w, cx| w.click("restore-t_old", cx));
    if listed {
        app.set_data(cx, back());
    }
    let answer = hold(&app, cx, "task.archive");
    app.window(cx, |w, cx| w.click("strip-undo", cx));
    if !listed {
        app.set_data(cx, back());
    }
    (app, answer)
}

fn back() -> Data {
    let mut d = support::sample();
    d.nodes.push(node("t_old", None, "旧任务", "done"));
    d.restored.insert("t_old".into(), 1);
    d
}

#[gpui_kit::test]
fn taking_a_restore_back_shows_it_in_the_sidebar(cx: &mut TestAppContext) {
    for listed in [true, false] {
        let (app, answer) = restored(cx, listed);
        assert_eq!(sent(&app, cx, "task.archive"), 1);
        let says = label(&app, cx, "task-t_old").unwrap();
        assert!(says.ends_with("归档中"), "{listed}: {says}");
        send(cx, &answer, busy());
        let says = label(&app, cx, "task-t_old").unwrap();
        assert!(!says.contains("归档中"), "{says}");
        let why = label(&app, cx, "strip-words").unwrap();
        assert!(why.contains("归档") && why.contains("busy"), "{why}");
    }
}

#[gpui_kit::test]
fn a_restore_taken_back_before_the_list_had_it_leaves_no_mark(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.archiving("t_old", cx);
            s.archived("t_old", cx);
        });
    });
    // Restored once more, later.
    app.set_data(cx, back());
    let says = label(&app, cx, "task-t_old").unwrap();
    assert!(!says.contains("归档中"), "{says}");
}
