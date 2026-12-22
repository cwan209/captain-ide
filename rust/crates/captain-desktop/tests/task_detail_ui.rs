//! Headless tests of the task page's detail panel (Luke 12/21): one summary line, a verdict line
//! that says who judged and lists the verdicts on a click, task names that open their page, and
//! a long brief folded behind 展开.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Dep, Run, Verdict};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::json;

fn data() -> captain_desktop::store::model::Data {
    let mut d = support::sample();
    d.deps.push(Dep {
        blocker_id: "t_a".into(),
        blocked_id: "t_b".into(),
    });
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_b") {
        n.size = Some("S".into());
        n.badges.cost_usd = 3.9;
        n.badges.own_cost_usd = 3.9;
        n.verdict = Some(Verdict {
            stage: "verifier".into(),
            result: "pass".into(),
            passed: Some(6),
            total: Some(6),
        });
        n.brief = "第一行说明\n".repeat(12);
    }
    d.runs.insert(
        "r_v".into(),
        Run {
            id: "r_v".into(),
            task_id: Some("t_b".into()),
            state: "exited".into(),
            role: "verifier".into(),
            model: "opus".into(),
            ended_at: Some("2026-12-21T06:00:00Z".into()),
            ..Run::default()
        },
    );
    d
}

#[gpui_kit::test]
fn pass_and_cost_are_said_once(cx: &mut TestAppContext) {
    let app = support::open(cx, data());
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, _| {
        // Its own scroll area, in a right column the person can drag (220..640 px).
        let side = w.find("task-detail-scroll").bounds().size.width;
        assert!(
            side >= gpui_kit::px(200.) && side <= gpui_kit::px(640.),
            "{side:?}"
        );
        assert_eq!(w.find("detail-meta").label(), Some("大小 S"));
        assert_eq!(
            w.find("detail-evidence").label(),
            Some("PASS 6/6 验收者 opus 判定 ▾")
        );
        // Design A: the cost is a tile, once.
        assert_eq!(w.find("detail-tile-cost").label(), Some("$3.90 花费"));
    });
}

#[gpui_kit::test]
fn the_verdict_line_lists_the_verdicts(cx: &mut TestAppContext) {
    let app = support::open(cx, data());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                if method != "verdict.list" {
                    return Ok(json!({}));
                }
                assert_eq!(params, &json!({"taskId": "t_b"}));
                Ok(json!({"items": [{
                    "id": "v_1", "taskId": "t_b", "runId": null, "verifierRunId": "r_v",
                    "stage": "verifier", "result": "pass", "passed": 6, "total": 6,
                    "summary": "all 6 criteria hold", "createdAt": "2026-12-21T06:00:00Z"
                }]}))
            });
        });
    });
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, _| assert!(w.try_find("detail-verdicts").is_none()));
    app.window(cx, |w, cx| w.click("detail-evidence", cx));
    app.window(cx, |w, _| {
        let row = w.find("detail-verdict-0").label().unwrap_or("").to_owned();
        assert!(row.starts_with("PASS 6/6 · "), "{row}");
        assert!(!row.contains("验收者"), "the badge names the judge: {row}");
        assert!(row.ends_with("all 6 criteria hold"), "{row}");
    });
    // A second click folds it again.
    app.window(cx, |w, cx| w.click("detail-evidence", cx));
    app.window(cx, |w, _| assert!(w.try_find("detail-verdicts").is_none()));
}

#[gpui_kit::test]
fn what_it_was_reopened_for_is_under_done_when(cx: &mut TestAppContext) {
    let app = support::open(cx, data());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                if method != "task.history" || params["id"] != "t_b" {
                    return Ok(json!({}));
                }
                Ok(json!({"items": [
                    {"type": "task.updated", "actor": "user", "text": "intent: done → todo"},
                    {"type": "task.logged", "actor": "user",
                     "text": "note: the person typed in the terminal of worker r_1 (message): 再加 --json"}
                ], "nextCursor": null}))
            });
        });
    });
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, _| {
        assert_eq!(w.find("detail-requests").label(), Some("· 再加 --json"));
    });
}

#[gpui_kit::test]
fn a_task_it_waits_for_opens_on_a_click(cx: &mut TestAppContext) {
    let app = support::open(cx, data());
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, cx| w.click("detail-waits-t_a", cx));
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_a".into(),
            tab: TaskTab::Work,
        }
    );
    // And back: t_a's panel names t_b as waiting on it.
    app.window(cx, |w, cx| w.click("detail-holds-t_b", cx));
    assert_eq!(app.route(cx), Route::task("t_b"));
    // With one task named, a click anywhere on the row opens it (the 在等它 part missed before).
    app.window(cx, |w, cx| w.click("detail-waits", cx));
    assert_eq!(app.route(cx), Route::task("t_a"));
}

#[gpui_kit::test]
fn a_long_brief_folds(cx: &mut TestAppContext) {
    let app = support::open(cx, data());
    app.go(cx, Route::task("t_b"));
    let folded = app.window(cx, |w, _| {
        assert_eq!(w.find("detail-brief-toggle").label(), Some("展开 ▾"));
        w.find("detail-brief").bounds().size.height
    });
    app.window(cx, |w, cx| w.click("detail-brief-toggle", cx));
    let open = app.window(cx, |w, _| {
        assert_eq!(w.find("detail-brief-toggle").label(), Some("收起 ▴"));
        w.find("detail-brief").bounds().size.height
    });
    assert!(open > folded, "{open:?} > {folded:?}");
}
