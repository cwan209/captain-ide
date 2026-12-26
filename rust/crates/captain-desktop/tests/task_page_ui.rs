//! Headless tests of the task page inside the real frame: tabs, terminal column, and the
//! sidebar as its only task tree, on a fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Reshaped, Run};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

fn open_task(cx: &mut TestAppContext, id: &str) -> support::TestApp {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::task(id));
    app
}

#[gpui_kit::test]
fn page_shows_terminal_and_tabs_and_no_second_tree(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    app.window(cx, |w, _| {
        assert!(w.try_find("task-page").is_some());
        // The tree is the sidebar's alone (Luke 12/21).
        assert!(w.try_find("task-t_root").is_some());
        assert!(w.try_find("task-row-t_root").is_none());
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
    // Every tab shows its line's view, and 工作区 comes back with its terminal column. The report
    // and the eval are pages of the result.
    app.window(cx, |w, _| assert!(w.try_find("tab-report").is_none()));
    let tabs = ["tab-code", "tab-result", "tab-report", "tab-trial"];
    for tab in tabs.into_iter().chain(["result-output", "tab-work"]) {
        app.window(cx, |w, cx| w.click(tab, cx));
    }
    app.window(cx, |w, _| assert!(w.try_find("term-empty").is_some()));
}

#[gpui_kit::test]
fn a_task_that_waits_has_its_card_and_buttons_on_its_page(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let ask = data.loose_asks.pop().expect("a permission card");
    let task = ask.task_id.clone().expect("on a task");
    data.loose_asks = vec![ask];
    let app = support::open(cx, data);
    app.go(cx, Route::task(task));
    app.window(cx, |w, _| assert!(w.try_find("task-asks").is_some()));
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, _| assert!(w.try_find("task-asks").is_none()));
    // The parent's page shows it too.
    app.go(cx, Route::task("t_root"));
    app.window(cx, |w, _| assert!(w.try_find("task-asks").is_some()));
    app.window(cx, |w, cx| w.click("ask-a_1-0", cx));
    support::wait(cx, 3100);
    assert_eq!(
        app.calls(cx).last().map(|c| c.params["id"].clone()),
        Some("a_1".into())
    );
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
        // Its status strip lies under the last line, not over it (Mac mini 12/22).
        let (pane, screen) = (w.find("term-pane").bounds(), w.find("term-screen").bounds());
        let strip = w.find("term-status").bounds();
        assert!(screen.bottom() <= strip.top(), "{screen:?} {strip:?}");
        assert_eq!(strip.bottom(), pane.bottom());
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
    app.window(cx, |w, _| {
        let said = w.find("sidebar-notice").label().map(str::to_owned);
        assert!(said.unwrap().contains("已被归档或删除"));
    });
}

/// "Archived or deleted" for work that goes on in another task (exploratory HS189).
#[gpui_kit::test]
fn a_subtask_put_into_another_opens_that_one(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    let mut data = support::sample();
    data.nodes.retain(|n| n.id != "t_b");
    let into = data.nodes.iter_mut().find(|n| n.id == "t_a").unwrap();
    into.reshaped = vec![Reshaped {
        how: "merged".into(),
        task_id: "t_b".into(),
        ..Reshaped::default()
    }];
    let title = into.title.clone();
    app.set_data(cx, data);
    assert_eq!(app.route(cx), Route::task("t_a"));
    app.window(cx, |w, _| {
        let said = w.find("sidebar-notice").label().map(str::to_owned);
        assert!(said.unwrap().contains(&format!("并入了「{title}」")));
    });
}

/// The plan stayed the old tree's, where an edit went wrong, and the page left for home with it.
#[gpui_kit::test]
fn a_subtask_moved_to_another_tree_takes_its_page_along(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.nodes
        .push(support::node("t_other", None, "另一棵树", "running"));
    let app = support::open(cx, data.clone());
    let plan = Route::Task {
        id: "t_b".into(),
        tab: TaskTab::Plan,
    };
    app.go(cx, plan.clone());
    let reads = |app: &support::TestApp, cx: &mut TestAppContext| {
        let calls = app.calls(cx);
        let last = calls.iter().rev().find(|c| c.method == "plan.get");
        last.map(|c| c.params["id"].clone())
    };
    assert_eq!(reads(&app, cx), Some("t_root".into()));

    let moved = data.nodes.iter_mut().find(|n| n.id == "t_b").unwrap();
    moved.parent_id = Some("t_other".into());
    app.set_data(cx, data.clone());
    assert_eq!(reads(&app, cx), Some("t_other".into()));

    // The old tree goes: nothing of the page's is in it.
    data.nodes
        .retain(|n| matches!(n.id.as_str(), "t_other" | "t_b"));
    app.set_data(cx, data);
    assert_eq!(app.route(cx), plan);
}

/// It stayed as an empty page called "task" that said to start it.
#[gpui_kit::test]
fn a_subtask_that_goes_leaves_its_tree(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.nodes
        .push(support::node("t_gone", Some("t_a"), "第三步", "running"));
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_gone"));
    app.set_data(cx, support::sample());
    let tree = Route::Task {
        id: "t_root".into(),
        tab: TaskTab::Plan,
    };
    assert_eq!(app.route(cx), tree);
    app.window(cx, |w, _| {
        let said = w.find("sidebar-notice").label().map(str::to_owned);
        assert!(said.unwrap().contains("第三步"));
    });
}

/// The rest of a sentence for a worker went to Captain as an order.
#[gpui_kit::test]
fn what_is_typed_when_the_task_goes_is_not_for_captain(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_a");
    let mut data = support::sample();
    data.nodes.clear();
    app.set_data(cx, data);
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, cx| w.input("后半句", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let sent = app.calls(cx).iter().any(|c| c.method == "captain.send");
    assert!(!sent);
    // The person goes Home: now it is for Captain.
    app.go(cx, Route::Archive);
    app.go(cx, Route::Home);
    app.window(cx, |w, cx| w.input("你好", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.calls(cx);
    let sent = calls.iter().find(|c| c.method == "captain.send");
    assert_eq!(sent.expect("sent").params["text"], "你好");
}

#[gpui_kit::test]
fn archiving_a_task_left_behind_keeps_the_page_you_are_on(cx: &mut TestAppContext) {
    let both = || {
        let mut data = support::sample();
        data.nodes
            .push(support::node("t_other", None, "另一个任务", "running"));
        data
    };
    let app = support::open(cx, both());
    app.go(cx, Route::task("t_other"));
    app.go(cx, Route::task("t_a"));
    // The page of t_other is still kept by the frame when its task goes.
    app.set_data(cx, support::sample());
    assert_eq!(app.route(cx), Route::task("t_a"));
    app.set_data(cx, support::sample());
    assert_eq!(app.route(cx), Route::task("t_a"));
    // Going back to it still ends at home: there is nothing to show.
    app.go(cx, Route::task("t_other"));
    assert_eq!(app.route(cx), Route::Home);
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
fn a_draft_with_its_plan_written_offers_review_not_another_plan(cx: &mut TestAppContext) {
    let mut data = support::sample();
    for n in &mut data.nodes {
        n.phase = "draft".into();
    }
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_root"));
    // Subtasks exist: the plan is written, so asking for one again would be wrong (Luke 12/21).
    app.window(cx, |w, _| {
        assert!(w.try_find("term-draft").is_some());
        assert!(w.try_find("task-plan-ask").is_none());
        assert!(w.try_find("task-plan-review").is_some());
    });
    app.window(cx, |w, cx| w.click("task-plan-review", cx));
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_root".into(),
            tab: TaskTab::Plan,
        }
    );
}

#[gpui_kit::test]
fn a_written_plan_is_reachable_over_its_leaders_live_terminal(cx: &mut TestAppContext) {
    let mut data = support::sample();
    for n in &mut data.nodes {
        n.phase = "draft".into();
    }
    if let Some(n) = data.nodes.iter_mut().find(|n| n.id == "t_root") {
        n.current_run_id = Some("r_lead".into());
        n.leader_run_id = Some("r_lead".into());
    }
    data.runs.insert(
        "r_lead".into(),
        Run {
            id: "r_lead".into(),
            task_id: Some("t_root".into()),
            state: "running".into(),
            ..Run::default()
        },
    );
    let app = support::open_wide(cx, data, 800.);
    app.go(cx, Route::task("t_root"));
    // The leader idles after submitting and its terminal fills the column (Mac mini 12/21).
    app.window(cx, |w, _| {
        // Its button stays in the column in a narrow window too.
        let (title, button) = (
            w.find("term-title").bounds(),
            w.find("task-plan-review").bounds(),
        );
        assert!(button.right() <= title.right(), "{button:?} in {title:?}");
        assert!(w.try_find("term-pane").is_some());
        assert!(w.try_find("term-draft-bar").is_some());
    });
    app.window(cx, |w, cx| w.click("task-plan-review", cx));
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_root".into(),
            tab: TaskTab::Plan,
        }
    );
}

#[gpui_kit::test]
fn draft_without_a_plan_starts_its_leader_to_write_it(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.nodes.retain(|n| n.parent_id.is_none());
    for n in &mut data.nodes {
        n.phase = "draft".into();
        n.child_count = 0;
    }
    data.deps.clear();
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_root"));
    // A plan-first draft says what comes first, with one primary button instead of "start a run".
    app.window(cx, |w, _| {
        assert!(w.try_find("term-draft").is_some());
        assert!(w.try_find("term-empty").is_none());
        assert!(w.try_find("task-plan-review").is_none());
    });
    app.window(cx, |w, cx| w.click("task-plan-ask", cx));
    let calls = app.calls(cx);
    let start = calls
        .iter()
        .find(|c| c.method == "run.start")
        .expect("started the leader");
    assert_eq!(start.params["taskId"], "t_root");
    assert_eq!(start.params["role"], "leader");
    // Asked once (#638): no dead button, the column says who is writing it since when.
    app.window(cx, |w, _| {
        assert!(w.try_find("task-notice").is_some());
        assert!(w.try_find("task-plan-ask").is_none());
        let line = w.find("term-draft-line");
        let line = line.label().unwrap_or("");
        assert!(line.contains("负责人"), "{line}");
    });
    let asks = app
        .calls(cx)
        .iter()
        .filter(|c| c.method == "run.start")
        .count();
    assert_eq!(asks, 1);
    // The success notice goes by itself (#631).
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(30));
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("task-notice").is_none()));
}

#[gpui_kit::test]
fn a_sidebar_click_shows_that_tasks_terminal(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_root");
    let title = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            w.find("term-title").label().unwrap_or("").to_owned()
        })
    };
    assert!(title(&app, cx).starts_with("重写登录流程"));
    app.window(cx, |w, cx| w.click("task-t_a", cx));
    assert_eq!(app.route(cx), Route::task("t_a"));
    assert!(title(&app, cx).starts_with("加重试"));
    // A tab change keeps the task.
    app.window(cx, |w, cx| w.click("tab-plan", cx));
    app.window(cx, |w, cx| w.click("tab-work", cx));
    assert!(title(&app, cx).starts_with("加重试"));
    // The main task opens on its tree; its own terminal is one tab on.
    app.window(cx, |w, cx| w.click("task-t_root", cx));
    app.window(cx, |w, cx| {
        assert!(w.try_find("node-t_a").is_some());
        w.click("tab-work", cx);
    });
    assert!(title(&app, cx).starts_with("重写登录流程"));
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
fn a_pr_named_only_in_history_is_a_plain_link(cx: &mut TestAppContext) {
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
                         "text": "note: PR attached (opened by Quoll, draft): https://github.com/o/r/pull/7"}
                    ], "nextCursor": null}),
                    _ => serde_json::json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_root"));
    app.window(cx, |w, _| {
        // A PR from before the daemon recorded them: a link, no strip, and no 交付 row beside it.
        assert_eq!(
            w.find("link-noted-pr-0").label(),
            Some("https://github.com/o/r/pull/7")
        );
        assert!(w.try_find("pr-strip").is_none());
        assert!(w.try_find("link-shipped").is_none());
    });
    let calls = app.calls(cx);
    assert!(
        calls.iter().any(|c| c.method == "task.history"),
        "calls: {calls:?}"
    );
}

#[gpui_kit::test]
fn the_detail_title_carries_the_task_menu(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    app.window(cx, |w, cx| w.right_click("detail-title", cx));
    app.window(cx, |w, cx| support::click_label(w, "打开浏览器", cx));
    assert_eq!(app.route(cx), Route::task("t_b"));
    support::assert_browser_opened(&app, "task-notice", "t_b", cx);
}

/// The sample with `t_b` in `intent`, its worker's run `r_1` in `state`.
fn with_worker(intent: &str, state: &str) -> captain_desktop::store::model::Data {
    let mut data = support::sample();
    if let Some(n) = data.nodes.iter_mut().find(|n| n.id == "t_b") {
        n.current_run_id = Some("r_1".into());
        n.intent = intent.into();
        n.phase = "approved".into();
    }
    data.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_b".into()),
            role: "worker".into(),
            state: state.into(),
            ..Run::default()
        },
    );
    data
}

#[gpui_kit::test]
fn a_running_task_has_a_stop_button_that_asks_first(cx: &mut TestAppContext) {
    let app = support::open(cx, with_worker("todo", "working"));
    app.go(
        cx,
        Route::Task {
            id: "t_b".into(),
            tab: TaskTab::Work,
        },
    );
    let stops = |cx: &mut TestAppContext| {
        app.calls(cx)
            .iter()
            .filter(|c| c.method == "run.stop")
            .count()
    };
    app.window(cx, |w, cx| w.click("task-stop", cx));
    assert_eq!(stops(cx), 0, "it asks first");
    app.window(cx, |w, cx| w.press("tab", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    assert_eq!(stops(cx), 1);
    // Nothing runs on this one.
    let app = support::open(cx, with_worker("done", "exited"));
    app.go(
        cx,
        Route::Task {
            id: "t_b".into(),
            tab: TaskTab::Work,
        },
    );
    app.window(cx, |w, _| assert!(w.try_find("task-stop").is_none()));
}

#[gpui_kit::test]
fn a_finished_task_takes_a_question_or_is_reopened_with_one(cx: &mut TestAppContext) {
    let app = support::open(cx, with_worker("done", "exited"));
    app.go(cx, Route::task("t_b"));
    let write = |cx: &mut TestAppContext, text: &str| {
        app.window(cx, |w, cx| {
            w.click("term-input", cx);
            w.input(text, cx);
        });
    };
    app.window(cx, |w, _| {
        let line = w.find("talk-line");
        assert!(line.label().unwrap_or("").contains("提问"));
    });
    // Enter asks: one message, the task is left alone.
    write(cx, "清了多少？");
    app.window(cx, |w, cx| w.press("enter", cx));
    let sent = app.calls(cx);
    let msg = sent.iter().find(|c| c.method == "run.send").expect("sent");
    assert_eq!(
        (msg.params["id"].as_str(), msg.params["text"].as_str()),
        (Some("r_1"), Some("清了多少？"))
    );
    assert!(!sent.iter().any(|c| c.method == "task.update"));

    // Nothing written: nothing is reopened.
    app.window(cx, |w, cx| w.click("talk-reopen", cx));
    assert!(!app.calls(cx).iter().any(|c| c.method == "task.update"));
    write(cx, "也清掉 npm");
    app.window(cx, |w, cx| w.click("talk-reopen", cx));
    let calls = app.calls(cx);
    let at = |m: &str| calls.iter().rposition(|c| c.method == m).expect(m);
    assert!(at("task.update") < at("run.send"), "reopened first");
    assert_eq!(calls[at("run.send")].params["text"], "也清掉 npm");
}

#[gpui_kit::test]
fn a_stopped_worker_can_go_on_and_a_paused_task_has_no_box(cx: &mut TestAppContext) {
    let app = support::open(cx, with_worker("todo", "killed"));
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, _| {
        assert!(w.try_find("term-input").is_some());
        assert!(w.try_find("talk-reopen").is_none());
    });
    let said = |cx: &mut TestAppContext| {
        let sent = app.calls(cx).into_iter().filter(|c| c.method == "run.send");
        sent.map(|c| c.params["text"].as_str().unwrap_or("").to_owned())
            .collect::<Vec<_>>()
    };
    // Without a word, or with one.
    // A double click is one press.
    app.window(cx, |w, cx| w.double_click("talk-go-on", cx));
    assert_eq!(said(cx), ["接着做"]);
    app.window(cx, |w, cx| {
        w.click("term-input", cx);
        w.input("先写测试", cx);
    });
    app.window(cx, |w, cx| w.click("talk-go-on", cx));
    assert_eq!(said(cx), ["接着做", "先写测试"]);
    app.set_data(cx, with_worker("blocked", "killed"));
    app.window(cx, |w, _| assert!(w.try_find("term-input").is_none()));
}

/// With the daemon gone the message was lost: it comes back into its box (12/22).
#[gpui_kit::test]
fn a_message_that_was_not_sent_comes_back_into_the_box(cx: &mut TestAppContext) {
    use captain_protocol::{CaptainError, ErrorCode};
    let app = support::open(cx, with_worker("done", "exited"));
    app.go(cx, Route::task("t_b"));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            let mut tries = 0;
            s.answer_with(move |method, _| {
                if method == "run.send" {
                    tries += 1;
                }
                if method == "run.send" && tries == 1 {
                    return Err(CaptainError::new(ErrorCode::DaemonUnavailable, "gone"));
                }
                Ok(serde_json::json!({}))
            });
        });
    });
    app.window(cx, |w, cx| {
        w.click("term-input", cx);
        w.input("清了多少？", cx);
    });
    app.window(cx, |w, cx| w.press("enter", cx));
    // Typing goes on behind it, and Enter sends the whole.
    app.window(cx, |w, cx| w.input("急", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let sent: Vec<_> = app
        .calls(cx)
        .into_iter()
        .filter(|c| c.method == "run.send")
        .map(|c| c.params["text"].clone())
        .collect();
    assert_eq!(
        sent,
        ["清了多少？", "清了多少？急"],
        "the box is empty after"
    );
}

#[gpui_kit::test]
fn an_unsent_message_survives_the_page_being_built_again(cx: &mut TestAppContext) {
    let app = support::open(cx, with_worker("done", "exited"));
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, cx| {
        w.click("term-input", cx);
        w.input("清了多少？", cx);
    });
    cx.update(|cx| cx.set_global(captain_desktop::ui::language::Switched));
    cx.run_until_parked();
    app.window(cx, |w, cx| w.click("term-input", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let sent = app.calls(cx);
    let msg = sent.iter().find(|c| c.method == "run.send").expect("sent");
    assert_eq!(msg.params["text"], "清了多少？");
}
