//! Headless UI test of the 报告 tab: `task.report` read through a fake store and drawn as
//! one list: a row per run with foldable steps, seen as a timeline, by length or by cost.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::{Store, model::Data};
use captain_desktop::views::report::list::{Mode, View};
use captain_desktop::views::report::page::ReportTab;
use gpui_kit::{
    AppContext as _, Context, TestAppContext, base::Root, px, size, test::TestWindowExt as _,
};
use serde_json::json;
use std::time::Duration;

fn report() -> serde_json::Value {
    json!({"rootId": "t_a", "generatedAt": "2026-12-19T07:50:00.000Z",
      "tasks": [{"id": "t_a", "depth": 0, "title": "暗色模式",
                 "subtree": {"wallMs": 120_000, "llmMs": 60_000, "toolMs": 60_000, "costUsd": 0.2, "runs": 1}}],
      "runs": [{"runId": "r_1", "taskId": "t_a", "role": "worker", "model": "sonnet",
        "state": "exited", "totals": {"llmMs": 60_000, "toolMs": 60_000, "costUsd": 0.2},
        "createdAt": "2026-12-19T07:40:00.000Z", "endedAt": "2026-12-19T07:42:00.000Z",
        "segments": [
          {"kind": "llm", "start": "2026-12-19T07:40:00.000Z", "end": "2026-12-19T07:41:00.000Z", "ms": 60_000, "label": "→ Read"},
          {"kind": "tool", "start": "2026-12-19T07:41:00.000Z", "end": "2026-12-19T07:42:00.000Z", "ms": 60_000, "label": "pnpm test", "tool": "Bash", "ok": false}]}],
      "hints": [{"rule": "repeated_command", "severity": "warn", "message": "pnpm test 跑了 6 次",
                 "taskId": "t_a", "savingMs": 60_000}]})
}

/// How often the report itself was read.
fn reports(store: &Store) -> usize {
    let calls = store.fake_calls();
    calls.iter().filter(|c| c.method == "task.report").count()
}

#[gpui_kit::test]
fn draws_a_row_per_run_in_three_views(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = cx.new(|_| {
        let mut s = Store::fake(Data::default());
        s.answer_with(|method, params| {
            if method == "task.improve" {
                return Ok(json!({"improvements": null}));
            }
            assert_eq!((method, params), ("task.report", &json!({"id": "t_a"})));
            Ok(report())
        });
        s
    });
    let mut tab = None;
    let st = store.clone();
    let window = cx.open_window(
        size(px(1100.), px(600.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| ReportTab::new(st, cx));
            tab = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let tab = tab.expect("built");
    cx.update(|cx| tab.update(cx, |t, cx| t.open("t_a", cx)));
    cx.run_until_parked();
    let step = |cx: &mut TestAppContext,
                f: &mut dyn FnMut(&mut gpui_kit::Window, &mut gpui_kit::App)| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            f(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let label = |window: &gpui_kit::Window, id: &'static str| {
        window.find(id).label().unwrap_or_default().to_owned()
    };
    step(cx, &mut |window, cx| {
        assert_eq!(
            label(window, "report-takeaway"),
            "用了 2m00s，花了 $0.20\n干活的 2m00s 里，50% 是模型在想，50% 是在跑命令。"
        );
        assert_eq!(label(window, "row-r_1"), "暗色模式 执行 2m00s");
        assert_eq!(
            label(window, "report-total"),
            "模型在想 1m00s · 50%，在跑命令 1m00s · 50%"
        );
        assert!(label(window, "report-tip").ends_with("指着一段看它在干什么"));
        assert!(window.try_find("steps-r_1").is_none());
        // Pointing at the bars names the stretch there: the middle is where the test run begins.
        window.hover("bars-0", cx);
    });
    step(cx, &mut |window, cx| {
        let tip = label(window, "report-tip");
        assert!(
            tip.contains("在跑命令 1m00s，失败了：Bash pnpm test"),
            "{tip}"
        );
        window.click("row-r_1", cx);
    });
    step(cx, &mut |window, cx| {
        assert!(window.try_find("steps-r_1").is_some());
        window.click("row-r_1", cx);
    });
    // The hint's button opens the run it is about.
    step(cx, &mut |window, cx| window.click("hint-go-0", cx));
    step(cx, &mut |window, cx| {
        assert!(window.try_find("steps-r_1").is_some());
        // The same row in money, once the third view is picked.
        cx.update_entity(&tab, |t, cx| {
            t.show(
                Mode {
                    view: View::Cost,
                    idle: false,
                },
                cx,
            );
        });
    });
    step(cx, &mut |window, _| {
        assert_eq!(label(window, "row-r_1"), "暗色模式 执行 $0.20");
    });
    cx.update(|cx| assert_eq!(reports(store.read(cx)), 1));
}

/// A wait for the person is no event, so nothing moved on the page for as long as it took (P44).
#[gpui_kit::test]
fn a_working_agents_report_is_read_again_while_on_screen(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = cx.new(|_| {
        let mut s = Store::fake(Data::default());
        s.answer_with(|_, _| {
            let mut r = report();
            r["runs"][0]["endedAt"] = json!(null);
            Ok(r)
        });
        s
    });
    let mut tab = None;
    let st = store.clone();
    let window = cx.open_window(
        size(px(900.), px(600.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| ReportTab::new(st, cx));
            tab = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let tab = tab.expect("built");
    cx.update(|cx| tab.update(cx, |t, cx| t.open("t_a", cx)));
    cx.run_until_parked();
    let reads = |cx: &mut TestAppContext| cx.update(|cx| reports(store.read(cx)));
    let draw = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    draw(cx);
    assert_eq!(reads(cx), 1);
    cx.executor().advance_clock(Duration::from_secs(11));
    cx.run_until_parked();
    // The real clock stood still, so the shortest time between two reads is waited for as well.
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.run_until_parked();
    assert_eq!(reads(cx), 2);
}

/// A report left open behind other pages read the agents' logs again at every change (12/23).
#[gpui_kit::test]
fn a_report_left_behind_reads_nothing_until_it_is_back(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(if method == "task.report" {
                    report()
                } else {
                    json!({"items": []})
                })
            });
        });
    });
    let tab = |tab| Route::Task {
        id: "t_a".into(),
        tab,
    };
    let mut news = 0;
    let mut reads = |cx: &mut TestAppContext| {
        news += 1;
        let mut data = app.store.read_with(cx, |s, _| s.data().clone());
        data.bumps.insert("task".into(), news);
        app.set_data(cx, data);
        // Twice: a read at the end of the wait is a draw later.
        support::wait(cx, 6000);
        support::wait(cx, 6000);
        let calls = app.calls(cx);
        calls.iter().filter(|c| c.method == "task.report").count()
    };
    app.go(cx, tab(TaskTab::Report));
    let first = reads(cx);
    let there = reads(cx);
    assert!(there > first);
    for away in [Route::Settings, tab(TaskTab::Work)] {
        app.go(cx, away);
        let left = reads(cx);
        assert_eq!(reads(cx), left);
        app.go(cx, tab(TaskTab::Report));
        support::wait(cx, 6000);
        support::wait(cx, 6000);
        let calls = app.calls(cx);
        let back = calls.iter().filter(|c| c.method == "task.report").count();
        assert_eq!(back, left + 1);
    }
}
