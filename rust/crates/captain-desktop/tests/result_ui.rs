//! Headless tests of the task page's 结果 tab.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Node, Verdict};
use captain_desktop::store::picks;
use captain_desktop::views::result::shots_view::Home;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

fn at(id: &str) -> Route {
    Route::Task {
        id: id.into(),
        tab: TaskTab::Result,
    }
}

/// `t_root` done and checked, with `result` as what its agents ended with.
fn open(cx: &mut TestAppContext, result: Value) -> support::TestApp {
    let mut data = support::sample();
    for n in &mut data.nodes {
        n.display_state = "done".into();
        n.acceptance = "1. 有报告\n2. 数字有出处".into();
    }
    data.nodes[0].verdict = Some(Verdict {
        stage: "verifier".into(),
        result: "pass".into(),
        passed: Some(2),
        total: Some(2),
    });
    let app = support::open(cx, data);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "task.result" => result.clone(),
                    "task.history" => json!({"items": [
                        {"type": "task.logged", "actor": "worker", "text": "evidence: 跑过测试"},
                        {"type": "task.logged", "actor": "system", "text": "note: No PR host: merged captain/t_root into main by fast-forward, 1111111 → 2222222. Previous main: x"}]}),
                    "verdict.list" => json!({"items": [{"stage": "verifier", "result": "pass",
                        "passed": 2, "total": 2,
                        "summary": "- [pass] 有报告\n- [pass] 数字有出处: 查了 3 处"}]}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, at("t_root"));
    app
}

fn reply(task: &str, text: &str) -> Value {
    json!({"taskId": task, "runId": "r_1", "role": "worker", "model": "opus", "text": text,
        "at": "2026-12-22T00:00:00Z"})
}

#[gpui_kit::test]
fn it_shows_the_answer_the_checks_and_what_each_subtask_said(cx: &mut TestAppContext) {
    let result = json!({"reply": reply("t_root", "磁盘满是因为**缓存**。"),
        "subtasks": [reply("t_a", "重试加好了")]});
    let app = open(cx, result);
    app.window(cx, |w, _| {
        assert_eq!(w.find("result-head").label(), Some("做完了"));
        assert!(w.try_find("result-answer").is_some());
        assert!(
            w.try_find("result-more").is_none(),
            "nothing left to unfold"
        );
        let from = w.find("result-from").label().unwrap().to_owned();
        assert!(from.starts_with("执行者 opus 写的"), "{from}");
        let way = w.find("result-shipped").label().unwrap().to_owned();
        assert!(way.contains("已直接合入 main"), "{way}");
        let checks = w.find("result-checks").label().unwrap().to_owned();
        assert!(checks.starts_with("Acceptance Criteria ✓ 2/2"), "{checks}");
        assert!(w.try_find("result-check-1").is_none());
    });
    app.window(cx, |w, cx| w.click("result-checks", cx));
    app.window(cx, |w, _| {
        let check = w.find("result-check-1");
        assert_eq!(check.label(), Some("通过 数字有出处: 查了 3 处"));
    });
    app.window(cx, |w, cx| w.click("result-sub-t_a", cx));
    assert_eq!(app.route(cx), at("t_a"));
}

/// The task was done without that work and only the row further down said 已取消.
#[gpui_kit::test]
fn a_subtask_an_agent_dropped_is_named_with_its_reason(cx: &mut TestAppContext) {
    let mut data = support::sample();
    for n in &mut data.nodes {
        n.display_state = if n.id == "t_a" { "cancelled" } else { "done" }.into();
    }
    let done = data.clone();
    data.nodes[0].display_state = "running".into();
    let app = support::open(cx, data);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                Ok(match method {
                    "task.history" if params["id"] == "t_a" => json!({"items": [
                        {"type": "task.logged", "actor": "run:r_1", "text": "note: 做不到 20 毫秒"},
                        {"type": "task.updated", "actor": "run:r_1",
                            "text": "intent: todo → cancelled"}]}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, at("t_root"));
    app.window(cx, |w, _| assert!(w.try_find("result-dropped").is_none()));
    app.set_data(cx, done);
    // The page rests between two reads.
    support::wait(cx, 3_500);
    app.window(cx, |w, _| {
        let line = w.find("result-dropped").label().unwrap().to_owned();
        assert_eq!(line, "agent 取消了子任务：加重试（做不到 20 毫秒）");
    });
}

/// `t_a` with `change` made to it, on its 结果 tab.
fn show(app: &support::TestApp, cx: &mut TestAppContext, change: impl FnOnce(&mut Node)) {
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            let mut data = s.data().clone();
            let verdict = data.nodes[0].verdict.clone();
            let n = data.nodes.iter_mut().find(|n| n.id == "t_a").unwrap();
            n.verdict = verdict;
            change(n);
            s.set_data(data, cx);
        });
    });
    app.go(cx, at("t_a"));
}

#[gpui_kit::test]
fn a_plan_that_waits_has_no_result_yet(cx: &mut TestAppContext) {
    let app = open(
        cx,
        json!({"reply": reply("t_a", "settled"), "subtasks": []}),
    );
    show(&app, cx, |n| n.display_state = "draft".into());
    app.window(cx, |w, _| {
        assert!(w.try_find("result-answer").is_none());
        let none = w.find("result-none").label().unwrap().to_owned();
        assert_eq!(none, "计划还没批准，还没有结果");
    });
}

#[gpui_kit::test]
fn while_it_is_done_again_the_last_verdict_does_not_count(cx: &mut TestAppContext) {
    let app = open(cx, json!({"reply": reply("t_a", "好了"), "subtasks": []}));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(match method {
                    "task.history" => json!({"items": [
                        {"type": "task.verdict_recorded", "actor": "verifier", "text": "pass"},
                        {"type": "task.updated", "actor": "user", "text": "intent: done → todo"}]}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    show(&app, cx, |n| n.display_state = "running".into());
    app.window(cx, |w, _| {
        let head = w.find("result-head").label().unwrap().to_owned();
        assert!(head.starts_with("还没做完"), "{head}");
    });
    // Passed again, before the page has read the history again: the verdict is this round's.
    show(&app, cx, |n| n.display_state = "done".into());
    app.window(cx, |w, _| {
        assert_eq!(w.find("result-head").label(), Some("做完了"));
    });
}

#[gpui_kit::test]
fn without_last_words_the_evidence_stands_in_and_says_so(cx: &mut TestAppContext) {
    let app = open(cx, json!({"reply": null, "subtasks": []}));
    app.window(cx, |w, _| {
        assert!(w.try_find("result-answer").is_some());
        let from = w.find("result-from").label().unwrap().to_owned();
        assert!(from.starts_with("没有找到 agent 最后写的话"), "{from}");
    });
}

#[gpui_kit::test]
fn a_criterion_that_failed_stands_above_the_answer(cx: &mut TestAppContext) {
    let app = open(
        cx,
        json!({"reply": reply("t_root", "都弄好了。"), "subtasks": []}),
    );
    app.window(cx, |w, _| {
        let (check, answer) = (w.find("result-checks"), w.find("result-answer"));
        assert!(answer.bounds().origin.y < check.bounds().origin.y);
    });
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(match method {
                    "task.result" => json!({"reply": reply("t_a", "都弄好了。"), "subtasks": []}),
                    "verdict.list" => json!({"items": [{"stage": "verifier", "result": "fail",
                        "passed": 1, "total": 2,
                        "summary": "- [pass] 有报告\n- [fail] 数字有出处: 少了 2 处"}]}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    show(&app, cx, |n| {
        n.verdict = Some(Verdict {
            stage: "verifier".into(),
            result: "fail".into(),
            passed: Some(1),
            total: Some(2),
        });
    });
    app.window(cx, |w, _| {
        let (check, answer) = (w.find("result-check-1"), w.find("result-answer"));
        assert_eq!(check.label(), Some("没过 数字有出处: 少了 2 处"));
        assert!(check.bounds().origin.y < answer.bounds().origin.y);
        // Only what did not hold.
        assert!(w.try_find("result-check-0").is_none());
    });
}

#[gpui_kit::test]
fn a_long_answer_shows_its_first_paragraph(cx: &mut TestAppContext) {
    let text = format!("6 张表建好了。\n\n{}", "- 备份时要一起复制。\n".repeat(30));
    let app = open(cx, json!({"reply": reply("t_root", &text), "subtasks": []}));
    app.window(cx, |w, _| {
        let more = w.find("result-more").label().unwrap().to_owned();
        assert!(more.contains("执行者 opus 写的"), "{more}");
        assert!(w.try_find("result-rest").is_none());
    });
    app.window(cx, |w, cx| w.click("result-more", cx));
    app.window(cx, |w, _| assert!(w.try_find("result-rest").is_some()));
    app.window(cx, |w, cx| w.click("result-more", cx));
    app.window(cx, |w, _| assert!(w.try_find("result-rest").is_none()));
}

/// Six tables were named once in a paragraph and nowhere shown (Luke 12/25).
#[gpui_kit::test]
fn the_tables_a_task_made_are_drawn_above_its_words(cx: &mut TestAppContext) {
    let app = open(cx, json!({"reply": null, "subtasks": []}));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                Ok(match method {
                    "task.result" => json!({"reply": reply("t_a", "建好了。"), "subtasks": []}),
                    "code.diff" => json!({"files": [
                        {"path": "db/1.sql", "status": "added"}, {"path": "a.ts", "status": "added"}]}),
                    "code.read" if params["path"] == "db/1.sql" => json!({"content":
                        "CREATE TABLE a (id int PRIMARY KEY); CREATE TABLE b (a_id int REFERENCES a(id));"}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    show(&app, cx, |_| {});
    app.window(cx, |w, _| {
        let (tables, answer) = (w.find("result-tables"), w.find("result-answer"));
        assert_eq!(tables.label(), Some("2 张表"));
        assert!(tables.bounds().origin.y < answer.bounds().origin.y);
    });
}

/// "Check: failed" stood there alone; why it failed was on another page.
#[gpui_kit::test]
fn a_failed_command_says_why(cx: &mut TestAppContext) {
    let app = open(cx, json!({"reply": null, "subtasks": []}));
    app.window(cx, |w, _| assert!(w.try_find("result-why").is_none()));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(match method {
                    "verdict.list" => json!({"items": [{"stage": "commands", "result": "fail",
                        "summary": "`make lint` failed:\nbad line 3"}]}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    show(&app, cx, |n| {
        n.verdict = Some(Verdict {
            stage: "commands".into(),
            result: "fail".into(),
            ..Verdict::default()
        });
    });
    app.window(cx, |w, _| {
        let (why, checks) = (w.find("result-why"), w.find("result-checks"));
        assert!(why.bounds().origin.y < checks.bounds().origin.y);
        assert_eq!(checks.label(), Some("Acceptance Criteria 2"));
    });
}

#[gpui_kit::test]
fn versions_to_pick_from_are_one_press_away(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let done = data.nodes.iter_mut().find(|n| n.id == "t_a").unwrap();
    (done.display_state, done.current_run_id) = ("ready".into(), None);
    data.picks = vec![picks::ask(picks::Row {
        id: "tr_1".into(),
        task_id: "t_a".into(),
        state: "done".into(),
        ended_at: None,
    })];
    let app = support::open(cx, data);
    app.go(cx, at("t_a"));
    app.window(cx, |w, cx| w.click("result-pick", cx));
    let (id, tab) = ("t_a".into(), TaskTab::Trial);
    assert_eq!(app.route(cx), Route::Task { id, tab });
}

/// Luke 12/25: what was made first, in place of the words about it.
#[gpui_kit::test]
fn what_it_made_stands_above_its_words(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["REPORT.md", "home.png"] {
        std::fs::write(dir.path().join(name), "x").unwrap();
    }
    // A port nothing listens on.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let words = format!("网站做好了，在 http://localhost:{port} 打开。");
    // Only the subtask that made the page says how to start it.
    let below = format!("页面做好了，运行 `npm start`，在 http://localhost:{port} 打开。");
    let app = open(cx, json!({}));
    let root = dir.path().to_owned();
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "task.result" => json!({"reply": reply("t_a", &words),
                        "subtasks": [reply("t_a1", &below)]}),
                    "code.dir" => json!({"path": root, "kind": "worktree", "taskId": "t_a"}),
                    "code.diff" => json!({"files": [
                        {"path": "REPORT.md", "status": "added"},
                        {"path": "home.png", "status": "added"},
                        {"path": "lib.rs", "status": "added"}]}),
                    "task.prs" => json!({"failed": [], "items": [{"taskId": "t_a",
                        "url": "https://github.com/acme/app/pull/41",
                        "title": "Make the site"}]}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    show(&app, cx, |_| {});
    support::wait(cx, 1_000);
    app.window(cx, |w, _| {
        let made = w.find("result-made").bounds();
        assert!(made.bottom() <= w.find("result-answer").bounds().top());
        let site = w.find("result-site-0").label().unwrap().to_owned();
        assert_eq!(site, format!("localhost:{port} 现在没在运行"));
        assert!(made.contains(&w.find("pr-row-0").bounds().center()));
        assert_eq!(w.find("task-file-0").label(), Some("REPORT.md"));
        assert_eq!(w.find("task-picture-1").label(), Some("home.png"));
    });
    // A dead address is not offered; what brings it back is.
    app.window(cx, |w, cx| {
        assert!(w.try_find("result-site-open-0").is_none());
        w.click("result-start-copy", cx);
    });
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    let there = format!("cd '{}' && npm start", dir.path().display());
    assert_eq!(copied, Some(there));

    let _server = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    support::wait(cx, 6_000);
    app.window(cx, |w, cx| {
        assert!(w.try_find("result-start").is_none());
        w.click("result-site-open-0", cx);
    });
    assert_eq!(cx.opened_url(), Some(format!("http://localhost:{port}")));

    // On every other page the PRs stand across the top.
    app.go(
        cx,
        Route::Task {
            id: "t_a".into(),
            tab: TaskTab::Work,
        },
    );
    app.window(cx, |w, _| {
        assert!(w.try_find("pr-row-0").is_some());
        assert!(w.try_find("result-made").is_none());
    });
}

#[gpui_kit::test]
fn a_task_that_made_nothing_yet_says_what_will_come(cx: &mut TestAppContext) {
    let app = open(cx, json!({}));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|_, _| Ok(json!({"items": []})));
        });
    });
    show(&app, cx, |n| {
        n.display_state = "running".into();
        n.verdict = None;
    });
    app.window(cx, |w, _| {
        assert!(w.try_find("result-made").is_none());
        let none = w.find("result-none").label().unwrap().to_owned();
        assert!(none.starts_with("还没有产出"), "{none}");
    });
}

/// A site was one line with an address that no longer answered (real run, 12/25).
#[gpui_kit::test]
fn the_site_it_built_is_seen_before_anything_is_read(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("artifacts/browser/shots/r_9");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, w, h) in [("t-1280x900-1-a", 1280, 900), ("t-390x844-1-a", 390, 844)] {
        let picture = image::RgbImage::new(w, h);
        picture.save(dir.join(format!("{name}.png"))).unwrap();
    }
    let app = open(cx, json!({}));
    cx.update(|cx| {
        cx.set_global(Home(home.path().to_owned()));
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                Ok(match method {
                    "task.result" => json!({"reply": reply("t_a", "做好了。"), "subtasks": []}),
                    "run.list" if params["taskId"] == "t_a" => json!({"items": [
                        {"id": "r_9", "role": "worker"}]}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    show(&app, cx, |_| {});
    support::wait(cx, 1_000);
    app.window(cx, |w, _| {
        let desktop = w.find("result-shot-desktop").bounds();
        let phone = w.find("result-shot-phone").bounds();
        assert!(desktop.right() < phone.left() && desktop.size.width > phone.size.width);
        assert!(desktop.bottom() <= w.find("result-answer").bounds().top());
    });
}
