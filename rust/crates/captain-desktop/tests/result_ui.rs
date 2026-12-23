//! Headless tests of the task page's 结果 tab.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::Verdict;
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
        assert_eq!(w.find("result-head").label(), Some("做完了，验收通过 2/2"));
        assert!(w.try_find("result-answer").is_some());
        let from = w.find("result-from").label().unwrap().to_owned();
        assert!(from.starts_with("执行者 opus 写的"), "{from}");
        let way = w.find("result-shipped").label().unwrap().to_owned();
        assert!(way.contains("已直接合入 main"), "{way}");
        let check = w.find("result-check-1");
        assert_eq!(check.label(), Some("通过 数字有出处: 查了 3 处"));
    });
    app.window(cx, |w, cx| w.click("result-sub-t_a", cx));
    assert_eq!(app.route(cx), at("t_a"));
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
