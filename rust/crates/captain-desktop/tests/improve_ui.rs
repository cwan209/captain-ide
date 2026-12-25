//! Headless UI test of the block under a report: what could go better in the task's repository.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::store::{Store, model::Data};
use captain_desktop::views::improve::block::Improve;
use gpui_kit::{
    AppContext as _, Context, TestAppContext, base::Root, px, size, test::TestWindowExt as _,
};
use serde_json::json;

fn found() -> serde_json::Value {
    json!({"improvements": {"generatedAt": "2026-12-25T07:50:00.000Z", "costUsd": 0.2,
        "tasks": [{"id": "t_a", "title": "月报"}, {"id": "t_b", "title": "菜单"}],
        "calledBack": {"times": 5, "closedByThemselves": 1},
        "points": [{"saves": "attention", "title": "关演示网站不再问你",
            "problem": "四次都来请你批准。", "change": "自己启动的程序可以直接关。",
            "before": ["启动网站", "请你批准", "关闭网站"], "after": ["启动网站", "关闭网站"],
            "now": {"calledBack": 4, "ms": 0, "usd": 0}, "share": 1,
            "evidence": [{"text": "允许运行 kill 4121？", "taskId": "t_a"}]}]}})
}

#[gpui_kit::test]
fn looks_only_when_asked_and_folds_the_evidence(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = cx.new(|_| {
        let mut s = Store::fake(Data::default());
        s.answer_with(|method, params| {
            assert_eq!(method, "task.improve");
            Ok(if params["saved"] == json!(true) {
                json!({"improvements": null})
            } else {
                found()
            })
        });
        s
    });
    let mut block = None;
    let st = store.clone();
    let window = cx.open_window(
        size(px(900.), px(700.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|_| Improve::new(st));
            block = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let block = block.expect("built");
    cx.update(|cx| block.update(cx, |b, cx| b.open("t_a", cx)));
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
    // Opening a report asks only for what was kept, which costs nothing.
    cx.update(|cx| {
        let calls = store.read(cx).fake_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].params, json!({"id": "t_a", "saved": true}));
    });
    step(cx, &mut |window, cx| {
        assert!(label(window, "improve-head").starts_with("下次怎么更省心"));
        assert!(window.try_find("improve-0").is_none());
        window.click("improve-look", cx);
    });
    step(cx, &mut |window, cx| {
        assert_eq!(
            label(window, "improve-head"),
            "批准计划以后，平均每个任务还叫你回来 2.5 次\n看了这个仓库的 2 个任务，共 5 次，其中 1 次没等你处理就自己关了"
        );
        assert_eq!(
            label(window, "improve-0"),
            "关演示网站不再问你 约少叫你 4 次"
        );
        assert!(window.try_find("improve-evidence-0").is_none());
        window.click("improve-why-0", cx);
    });
    step(cx, &mut |window, _| {
        assert_eq!(label(window, "improve-evidence-0"), "四次都来请你批准。");
    });
    cx.update(|cx| assert_eq!(store.read(cx).fake_calls().len(), 2));
}
