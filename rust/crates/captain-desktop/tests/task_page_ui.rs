//! Headless tests of the task page inside the real frame: tabs, tree, terminal column and the
//! shared right-click menu, on a fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::Run;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

fn open_task(cx: &mut TestAppContext, id: &str) -> support::TestApp {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::task(id));
    app
}

#[gpui_kit::test]
fn page_shows_tree_terminal_and_tabs(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    app.window(cx, |w, _| {
        assert!(w.try_find("task-page").is_some());
        assert!(w.try_find("task-row-t_root").is_some());
        assert!(w.try_find("task-row-t_a").is_some());
        // No run yet: the terminal column says how to start one.
        assert!(w.try_find("term-empty").is_some());
        assert!(
            w.find("term-title")
                .label()
                .unwrap_or("")
                .contains("写测试")
        );
    });
    app.window(cx, |w, cx| w.click("tab-plan", cx));
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_b".into(),
            tab: TaskTab::Plan,
        }
    );
    // Every tab shows its line's view, and 工作区 comes back with its terminal column.
    for tab in ["tab-code", "tab-report", "tab-trial", "tab-work"] {
        app.window(cx, |w, cx| w.click(tab, cx));
    }
    app.window(cx, |w, _| assert!(w.try_find("term-empty").is_some()));
}

#[gpui_kit::test]
fn right_click_start_calls_run_start(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    let before = app.window(cx, |w, _| w.find("task-row-t_b").bounds());
    app.window(cx, |w, cx| w.right_click("task-row-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "启动运行", cx));
    // The outcome shows in the tab bar; the tree row stays where the pointer was.
    app.window(cx, |w, _| {
        assert!(w.try_find("task-notice").is_some());
        assert_eq!(w.find("task-row-t_b").bounds(), before);
    });
    let calls = app.calls(cx);
    assert!(
        calls.iter().any(|c| c.method == "run.start"),
        "calls: {calls:?}"
    );
}

#[gpui_kit::test]
fn tree_button_opens_the_diagram(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    app.window(cx, |w, cx| w.click("task-tree", cx));
    assert_eq!(app.route(cx), Route::Tree { id: "t_b".into() });
}

#[gpui_kit::test]
fn ended_run_replays_without_an_input_box(cx: &mut TestAppContext) {
    let mut data = support::sample();
    if let Some(n) = data.nodes.iter_mut().find(|n| n.id == "t_b") {
        n.current_run_id = Some("r_1".into());
    }
    data.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_b".into()),
            state: "exited".into(),
            ended_at: Some("2026-12-20T08:00:00Z".into()),
            ..Run::default()
        },
    );
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_b"));
    // The ended run gets a (replay) terminal, not the black block or the "no run yet" hint.
    // Nothing to send to: no input box under the replay.
    app.window(cx, |w, _| {
        assert!(w.try_find("term-pane").is_some());
        assert!(w.try_find("term-empty").is_none());
        assert!(w.try_find("term-input").is_none());
        // No daemon here: the replay says it could not read the run, and that the run ended.
        assert_eq!(w.find("term-status").label(), Some("已结束"));
    });
}

#[gpui_kit::test]
fn tree_leaving_the_store_goes_home(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_a");
    // Archived or deleted elsewhere: `task.tree` no longer has the main task.
    let mut data = support::sample();
    data.nodes.clear();
    app.set_data(cx, data);
    assert_eq!(app.route(cx), Route::Home);
}

#[gpui_kit::test]
fn archiving_the_tree_here_goes_to_the_archive(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_root");
    app.window(cx, |w, cx| w.right_click("task-row-t_root", cx));
    app.window(cx, |w, cx| support::click_label(w, "归档…", cx));
    // It asks first; enter confirms.
    app.window(cx, |w, cx| w.press("enter", cx));
    assert!(app.calls(cx).iter().any(|c| c.method == "task.archive"));
    let mut data = support::sample();
    data.nodes.clear();
    app.set_data(cx, data);
    assert_eq!(app.route(cx), Route::Archive);
}

#[gpui_kit::test]
fn a_queued_run_gets_its_terminal_once_it_has_started(cx: &mut TestAppContext) {
    let with_run = |state: &str| {
        let mut data = support::sample();
        if let Some(n) = data.nodes.iter_mut().find(|n| n.id == "t_b") {
            n.current_run_id = Some("r_q".into());
        }
        data.runs.insert(
            "r_q".into(),
            Run {
                id: "r_q".into(),
                task_id: Some("t_b".into()),
                state: state.into(),
                ..Run::default()
            },
        );
        data
    };
    // Opened right after submitting: the run exists but its process does not yet (#583). An
    // attach now would fail for good, so no pane yet.
    let app = support::open(cx, with_run("queued"));
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, _| {
        assert!(w.try_find("term-queued").is_some());
        assert!(w.try_find("term-pane").is_none());
    });
    app.set_data(cx, with_run("starting"));
    app.window(cx, |w, _| {
        assert!(w.try_find("term-pane").is_some(), "attached once started");
        assert!(w.try_find("term-queued").is_none());
    });
}

#[gpui_kit::test]
fn draft_asks_captain_for_its_plan(cx: &mut TestAppContext) {
    let mut data = support::sample();
    for n in &mut data.nodes {
        n.phase = "draft".into();
    }
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_b"));
    // A plan-first draft says what comes first, with one primary button instead of "start a run".
    app.window(cx, |w, _| {
        assert!(w.try_find("term-draft").is_some());
        assert!(w.try_find("term-empty").is_none());
    });
    app.window(cx, |w, cx| w.click("task-plan-ask", cx));
    let calls = app.calls(cx);
    let ask = calls
        .iter()
        .find(|c| c.method == "captain.send")
        .expect("asked Captain");
    let text = ask.params["text"].as_str().unwrap_or("");
    assert!(
        text.contains("重写登录流程") && text.contains("t_root"),
        "{text}"
    );
    app.window(cx, |w, _| assert!(w.try_find("task-notice").is_some()));
    // Asked once: a second click sends nothing more (#638).
    app.window(cx, |w, cx| w.click("task-plan-ask", cx));
    let asks = app
        .calls(cx)
        .iter()
        .filter(|c| c.method == "captain.send")
        .count();
    assert_eq!(asks, 1);
    // The success notice goes by itself (#631).
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(30));
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("task-notice").is_none()));
}

#[gpui_kit::test]
fn coming_back_shows_the_task_not_the_child_seen_last(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_root");
    app.window(cx, |w, cx| w.click("task-row-t_a", cx));
    let title = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            w.find("term-title").label().unwrap_or("").to_owned()
        })
    };
    assert!(title(&app, cx).starts_with("加重试"));
    // A tab change keeps the child.
    app.window(cx, |w, cx| w.click("tab-plan", cx));
    app.window(cx, |w, cx| w.click("tab-work", cx));
    assert!(title(&app, cx).starts_with("加重试"));
    // Home, then the main task again (the sidebar's click): the main task, not the child.
    app.go(cx, Route::Home);
    app.go(cx, Route::task("t_root"));
    assert!(
        title(&app, cx).starts_with("重写登录流程"),
        "{}",
        title(&app, cx)
    );
}

#[gpui_kit::test]
fn the_plan_tab_takes_focus_so_cmd_enter_works(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let plan = Route::Task {
        id: "t_b".into(),
        tab: TaskTab::Plan,
    };
    app.go(cx, plan.clone());
    let focused = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.window(cx, |w, _| w.find("plan-page").focused())
    };
    assert_eq!(focused(&app, cx), Some(true));
    // Away to 工作区 and back: the tab takes focus again.
    app.window(cx, |w, cx| w.click("tab-work", cx));
    app.window(cx, |w, cx| w.click("tab-plan", cx));
    assert_eq!(focused(&app, cx), Some(true));
}

#[gpui_kit::test]
fn a_pr_named_only_in_history_shows_with_its_buttons(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(match method {
                    "task.history" => serde_json::json!({"items": [
                        {"seq": 1, "ts": "x", "actor": "system", "type": "task.logged",
                         "text": "note: No PR host: merged captain/t_root into main by fast-forward, \
                                  2c51dea → 77f8b9b. Previous main was 2c51dea1; to undo: …"},
                        {"seq": 2, "ts": "x", "actor": "system", "type": "task.logged",
                         "text": "note: PR attached (opened by Captain, draft): https://github.com/o/r/pull/7"}
                    ], "nextCursor": null}),
                    _ => serde_json::json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_root"));
    app.window(cx, |w, _| {
        // A PR from the history: a link with its buttons, and no 交付 row beside it.
        assert_eq!(
            w.find("link-noted-pr-0").label(),
            Some("https://github.com/o/r/pull/7")
        );
        assert!(w.try_find("pr-open-noted-pr-0").is_some());
        assert!(w.try_find("link-shipped").is_none());
    });
    let calls = app.calls(cx);
    assert!(
        calls.iter().any(|c| c.method == "task.history"),
        "calls: {calls:?}"
    );
}
