//! A plan rewritten while the person reads it says what changed, and a click on its way approves
//! nothing.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{App, AppContext as _, Entity, TestAppContext, Window, WindowHandle, base::Root};

use super::answers::Answers;
use super::answers_tests::answered;
use super::page::PlanPage;
use super::page_tests::{calls, open, plan};
use super::parts_view_tests::open_demo;
use super::read_plans::ReadPlans;
use crate::ui::draft;

fn draw(h: WindowHandle<Root>, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) {
    cx.update_window(h.into(), |_, window, cx| {
        window.render_frame(cx);
        f(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn rewrite(page: &Entity<PlanPage>, text: &str, cx: &mut TestAppContext) {
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let plan = p.data.doc.as_mut().unwrap().plan.as_mut().unwrap();
            plan.prose = text.into();
            plan.version += 1;
            p.landed(cx);
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_rewritten_plan_is_shown_before_it_can_be_approved(cx: &mut TestAppContext) {
    let (handle, page, store) = open(cx);
    draw(handle, cx, |w, _| {
        assert!(w.try_find("plan-bar-brief").is_none());
    });
    rewrite(&page, "把数据库删掉\n先做后端，重试三次再报错", cx);
    draw(handle, cx, |w, cx| {
        let said = w.find("plan-bar-brief").label().unwrap().to_owned();
        assert_eq!(said, "只改了计划正文的文字，任务没变");
        // The click that was meant for the plan before that.
        w.click("plan-approve", cx);
    });
    let key = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    draw(handle, cx, |w, cx| {
        let focus = page.read(cx).focus_handle(cx);
        w.focus(&focus, cx);
        w.press(key, cx);
    });
    draw(handle, cx, |w, _| {
        assert!(w.try_find("plan-bar-brief").is_some());
        assert!(w.find("plan-notice").label().unwrap().contains("没有批准"));
    });
    assert!(calls(cx, &store, "plan.approve").is_empty());

    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    draw(handle, cx, |w, cx| w.click("plan-approve", cx));
    let sent = calls(cx, &store, "plan.approve");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].params["seen"]["planVersion"], 2);
}

/// The page is made anew each time the person comes back to it.
#[gpui_kit::test]
fn what_changed_while_the_person_was_away_is_news_too(cx: &mut TestAppContext) {
    let (_, _, _) = open(cx);
    let handle = cx.open_window(
        gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)),
        |window, cx: &mut gpui_kit::Context<Root>| {
            let view = cx.new(|cx| {
                let mut p = PlanPage::new("t_0001", window, cx);
                p.data = plan();
                p.data.nodes[1].brief = "把数据库删掉".into();
                p.landed(cx);
                p
            });
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    draw(handle, cx, |w, _| {
        let said = w.find("plan-bar-brief").label().unwrap().to_owned();
        assert_eq!(said, "任务：改了 1 个");
    });
}

/// The person comments, the leader rewrites a decision, and the app is started again before they
/// looked: it said "did not change", without a mark (a try with a real leader, 12/24).
#[gpui_kit::test]
fn a_restart_forgets_no_change(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let (_, page, _) = open(cx);
    let restart = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            if cx.has_global::<ReadPlans>() {
                cx.remove_global::<ReadPlans>();
            }
            draft::install(home.path(), cx);
        });
    };
    restart(cx);
    cx.update(|cx| page.update(cx, PlanPage::looked));
    rewrite(&page, "把数据库删掉\n先做后端，重试三次再报错", cx);
    let news = |p: &PlanPage| (p.news_brief(), p.news_head(), p.marks.spots().to_vec());
    let before = page.read_with(cx, |p, _| news(p));
    assert!(before.0.is_some());

    restart(cx);
    let now = page.read_with(cx, |p, _| p.data.clone());
    let again = cx.open_window(
        gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)),
        |window, cx: &mut gpui_kit::Context<PlanPage>| {
            let mut p = PlanPage::new("t_0001", window, cx);
            p.data = now;
            p.landed(cx);
            p
        },
    );
    cx.run_until_parked();
    let after = again.read_with(cx, |p, _| news(p)).unwrap();
    assert_eq!(after, before);
}

/// Nothing earlier is known of a plan the person never answered: "did not change" would be a guess.
#[gpui_kit::test]
fn not_changed_is_said_only_when_it_is_known(cx: &mut TestAppContext) {
    let (_, page, _) = open_demo(1200., 2400., cx);
    cx.update(|cx| cx.set_global(Answers::default()));
    answered(&page, "2026-12-24T04:00:00.000Z", cx);
    let head = |cx: &mut TestAppContext| page.read_with(cx, |p, _| p.news_head()).unwrap();
    assert_eq!(head(cx), "你的评论有了回答，等你批准");
    cx.update(|cx| page.update(cx, PlanPage::looked));
    assert_eq!(head(cx), "你的评论有了回答，计划这次没有改，等你批准");
}
