//! Headless UI test of the report's 花费明细 (task.report 1.34.0/1.35.0).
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
    let part = |kind: &str, name: &str, used: serde_json::Value| json!({"kind": kind, "name": name, "tokens": 4000, "startUsd": 0.02, "carryUsd": 0.01, "used": used});
    json!({"rootId": "t_a", "generatedAt": "2026-12-19T07:50:00.000Z",
      "tasks": [{"id": "t_a", "depth": 0, "title": "minidb",
                 "subtree": {"wallMs": 60_000, "llmMs": 60_000, "costUsd": 1.0, "runs": 1}}],
      "runs": [{"runId": "r_1", "taskId": "t_a", "role": "worker", "model": "sonnet", "state": "exited",
        "totals": {"llmMs": 60_000, "costUsd": 1.0},
        "createdAt": "2026-12-19T07:40:00.000Z", "endedAt": "2026-12-19T07:41:00.000Z",
        "startup": {"tokens": {"input": 3, "output": 0, "cacheRead": 0, "cacheWrite": 26000}, "costUsd": 0.25, "warm": false},
        "context": {"tokens": 26000, "unusedUsd": 0.06, "skillsListed": ["pdf"], "skillsUsed": [],
          "parts": [part("tool", "NotebookEdit", json!(false)), part("system", "Claude Code system prompt", json!(null)),
                    part("attachment", "skill list", json!(false)),
                    part("tool", "mcp__gmail__search", json!(false)), part("tool", "mcp__gmail__send", json!(false))]},
        "segments": []}],
      "hints": [],
      "byRole": [{"role": "worker", "planCheck": false, "runs": 1, "costUsd": 1.0, "startupUsd": 0.25, "rewarmUsd": 0}]})
}

#[gpui_kit::test]
fn shows_where_the_money_went_and_each_sessions_opening_prompt(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = cx.new(|_| {
        let mut s = Store::fake(Data::default());
        s.answer_with(|_, _| Ok(report()));
        s
    });
    let mut tab = None;
    let st = store.clone();
    let window = cx.open_window(
        size(px(1100.), px(900.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| ReportTab::new(st, cx));
            tab = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let tab = tab.expect("built");
    cx.update(|cx| tab.update(cx, |t, cx| t.open("t_a", cx)));
    cx.run_until_parked();
    // What was loaded for nothing is 6 % of the cost: a hint leads to the detail, which is folded
    // away in the cost view otherwise.
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("report-costs-toggle").is_none());
        window.click("hint-go-0", cx);
    })
    .unwrap();
    // It unfolds, then the page scrolls there by itself.
    for _ in 0..60 {
        cx.executor().advance_clock(Duration::from_millis(17));
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_next_frame(cx)
        })
        .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("report-money-0").label(),
            Some("启动会话 ~$0.25 · 25%")
        );
        // Three parts read 0.01 each again from the cache, split out of the work.
        assert_eq!(
            window.find("report-money-1").label(),
            Some("重读启动内容 ~$0.05 · 5%")
        );
        assert_eq!(
            window.find("report-money-2").label(),
            Some("干活和输出 ~$0.70 · 70%")
        );
        let row = window
            .find("ctx:r_1")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            row.starts_with("▸ 执行 · minidb · 26.0k tokens · 冷启动"),
            "{row}"
        );
        assert!(row.ends_with("没用到 ~$0.06"), "{row}");
        window.click("ctx:r_1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let row = window
            .find("ctx:r_1")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(row.starts_with('▾'), "{row}");
        // Unused MCP tools fold into one row per server.
        let key = "unused:gmail（MCP）";
        let mcp = window.find(key).label().unwrap_or_default().to_owned();
        assert_eq!(mcp, "▸ gmail（MCP） · 2 个工具没调用过");
        window.click(key, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let mcp = window
            .find("unused:gmail（MCP）")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(mcp.starts_with('▾'), "{mcp}");
    })
    .unwrap();
}
