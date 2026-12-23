//! Headless UI tests of the eval page on a fake store that records the calls.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Context, TestAppContext, base::Root, px, size};
use serde_json::json;

use super::model::parse;
use super::page::TrialPage;
use crate::app::nav;
use crate::store::Store;
use crate::store::model::Data;

/// What is wrong with the typed models or budget used to be said above the page. That pushed the
/// form down, and the next click on 估算花费 pressed a preset's 开始: an eval nobody asked for (12/23).
#[gpui_kit::test]
fn a_wrong_budget_does_not_move_the_form(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shell = cx.update(|cx| nav::install(|_| Store::fake(Data::default()), cx));
    let store = shell.store.clone();
    let mut page = None;
    let handle = cx.open_window(
        size(px(1200.), px(800.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| TrialPage::new(store, window, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let page = page.expect("the window ran its builder");
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            p.state.open("t_0001", true);
            p.state.presets = parse(&json!({
                "defaultPreset": "quick",
                "presets": {"quick": {"variants": ["haiku", "sonnet"], "verifier": "opus", "budgetUsd": 1.0}},
                "dailyBudgetUsd": 10.0, "agentMaxBudgetUsd": 3.0, "spentTodayUsd": 0, "remainingUsd": 10.0
            }))
            .ok();
            p.state.shown = parse(&json!({
                "trial": "tr_1", "task": "t_0001", "state": "done", "budgetUsd": 2.0, "spentUsd": 0.2,
                "verifier": "opus", "pickedVariant": null,
                "variants": [{"variant": 1, "model": "opus", "outcome": "finished", "costUsd": 0.2}]
            }))
            .ok();
            p.custom = true;
            cx.notify();
        });
    });
    cx.run_until_parked();
    let mut tops = Vec::new();
    for _ in 0..2 {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let button = window.find("custom-estimate").bounds();
            tops.push(button.top());
            window.click("custom-estimate", cx);
            window.render_frame(cx);
            assert!(window.find("eval-form-error").visible());
            assert_eq!(window.find("custom-estimate").bounds(), button);
        })
        .unwrap();
        cx.run_until_parked();
    }
    assert_eq!(tops[0], tops[1]);
    let sent = cx.update(|cx| shell.store.read(cx).fake_calls());
    assert!(sent.iter().all(|c| c.method != "trial.start"), "{sent:?}");
}
