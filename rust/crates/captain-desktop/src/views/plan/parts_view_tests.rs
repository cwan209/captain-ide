//! A plan in parts on the page, over the demo's plan.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, WindowHandle, base::Root, px, size,
};

use super::page::PlanPage;
use super::page_tests::calls;
use crate::app::nav;
use crate::demo::plan;
use crate::store::Store;

pub(super) fn open_demo(
    width: f32,
    height: f32,
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
    cx.update(gpui_kit::init);
    let shell = cx.update(|cx| nav::install(|_| plan::store(), cx));
    let mut page = None;
    let handle = cx.open_window(
        size(px(width), px(height)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| PlanPage::new(plan::ROOT, window, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    (
        handle,
        page.expect("the window ran its builder"),
        shell.store,
    )
}

#[gpui_kit::test]
fn the_goal_comes_first_and_each_decision_has_its_code(cx: &mut TestAppContext) {
    let (handle, _, _) = open_demo(1200., 2400., cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let top = |id: &'static str| window.find(id).bounds().top();
        let order = [
            "plan-goal",
            "plan-decision-0",
            "plan-decision-1",
            "plan-table",
            "plan-risk-0",
        ];
        assert!(order.windows(2).all(|w| top(w[0]) < top(w[1])), "in order");
        let texts = gpui_kit::base::test_support::texts(window);
        let shows = |t: &str| texts.iter().any(|x| x.text().contains(t));
        assert!(shows("retry(policy_for(method)"), "the code of decision 1");
        assert!(
            !shows("###") && !shows("**") && !shows("Alternative"),
            "{texts:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn picking_the_other_choice_shows_its_code_and_goes_to_the_writer(cx: &mut TestAppContext) {
    let (handle, page, store) = open_demo(1200., 2400., cx);
    let shows = |cx: &mut TestAppContext, words: &str| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            gpui_kit::base::test_support::texts(window)
                .iter()
                .any(|x| x.text().contains(words))
        })
        .unwrap()
    };
    assert!(shows(cx, "SAFE.contains") && !shows(cx, "rsplit"));
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    click(cx, "plan-swap-1");
    assert!(shows(cx, "rsplit") && !shows(cx, "SAFE.contains"));
    // Back and forth sends nothing.
    click(cx, "plan-swap-1");
    assert!(shows(cx, "SAFE.contains"));
    click(cx, "plan-swap-1");
    assert!(calls(cx, &store, "ask.answer").is_empty());
    // ⌘↵ is the main button's key: it must not approve over a pick.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("plan-approve").is_none());
        let focus = page.read(cx).focus_handle();
        window.focus(&focus, cx);
        window.render_frame(cx);
        let mac = cfg!(target_os = "macos");
        window.press(if mac { "cmd-enter" } else { "ctrl-enter" }, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(calls(cx, &store, "plan.approve").is_empty());
    let sent = calls(cx, &store, "ask.answer");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0].params["text"],
        "这几个决定换一下：\n- 把「能重试的调用写成一张表」换成「按名字猜（get、list 开头的都重试）」"
    );
}

/// P18 (12/22): at 700 by 600 the bar with a long note left nothing of the plan on screen.
#[gpui_kit::test]
fn a_small_window_still_shows_the_plan(cx: &mut TestAppContext) {
    let (handle, page, _) = open_demo(700., 600., cx);
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            let note = "请看看这里的拆分。".repeat(60);
            d.reviews[0].body = format!("请审核\nSend it back to Captain\n---\n{note}");
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let bar = window.find("plan-bar").bounds();
        assert!(bar.size.height <= px(242.), "{bar:?}");
        let goal = window.find("plan-goal").bounds();
        assert!(
            goal.top() >= bar.bottom() && goal.bottom() < px(600.),
            "{goal:?}"
        );
        let approve = window.find("plan-approve").bounds();
        assert!(approve.bottom() <= bar.bottom(), "{approve:?}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn comments_sit_under_their_words_with_no_column(cx: &mut TestAppContext) {
    let (handle, _, _) = open_demo(1200., 2400., cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("plan-column").is_none());
        let card = "plan-card-ct_00000000000000000000000000000001";
        let card = window.find(card).bounds();
        let goal = window.find("plan-goal").bounds();
        let next = window.find("plan-decision-0").bounds();
        assert!(card.top() >= goal.bottom() && card.bottom() <= next.top());
        assert!(window.find("plan-strip").bounds().bottom() <= goal.top());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_tasks_done_when_and_code_open_on_a_click(cx: &mut TestAppContext) {
    let (handle, _, _) = open_demo(1200., 2400., cx);
    let shows = |cx: &mut TestAppContext| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let line = "table-line-t_00000000000000000000000000000004-0";
            let texts = gpui_kit::base::test_support::texts(window);
            [
                window.try_find(line).is_some(),
                texts.iter().any(|x| x.text().contains("log.push")),
            ]
        })
        .unwrap()
    };
    assert_eq!(shows(cx), [false, false]);
    cx.update_window(handle.into(), |_, window, cx| {
        window.click("table-fold-t_00000000000000000000000000000004", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(shows(cx), [true, true]);
}
