//! Headless UI test of the 报告 tab: `task.report` read through a fake store and drawn as the
//! ledger (takeaway, task/run table with foldable steps) and lanes.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_desktop::store::{Store, model::Data};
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
      "hints": []})
}

#[gpui_kit::test]
fn draws_a_lane_per_run_with_hoverable_stretches(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = cx.new(|_| {
        let mut s = Store::fake(Data::default());
        s.answer_with(|method, params| {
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
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("lane-0").label(),
            Some("暗色模式 执行 · sonnet 已结束")
        );
        assert_eq!(
            window.find("bar-0-1").label(),
            Some("🔧 脚本·工具 · 1m00s · Bash pnpm test · ✗ 这一步失败了")
        );
    })
    .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        assert_eq!(
            window.find("report-takeaway").label(),
            Some("用了 2m00s，花了 $0.20\n干活的 2m00s 里，50% 是模型在想，50% 是在跑命令。")
        );
        // The root is open, its run is not: no steps yet.
        assert_eq!(
            window.find("row-t:t_a").label(),
            Some("暗色模式 1 个运行 2m00s $0.20 1 失败")
        );
        assert!(window.try_find("steps-r_1").is_none());
        window.click("row-r:r_1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("steps-r_1").is_some());
        window.click("row-t:t_a", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("row-r:r_1").is_none());
    })
    .unwrap();
    cx.update(|cx| assert_eq!(store.read(cx).fake_calls().len(), 1));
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
    let reads = |cx: &mut TestAppContext| cx.update(|cx| store.read(cx).fake_calls().len());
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
