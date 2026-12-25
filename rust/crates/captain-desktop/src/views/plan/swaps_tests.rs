#![allow(clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, base::Root};

use super::super::page_tests::calls;
use super::super::parts_view_tests::open_demo;
use super::*;
use crate::demo::plan;
use crate::store::Store;

const OTHER: &str = "按名字猜（get、list 开头的都重试）";
const OWN: &str = "能重试的调用写成一张表";

fn click(h: WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window(h.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// ⌘↵, then the plans approved so far.
fn approved(
    h: WindowHandle<Root>,
    page: &Entity<PlanPage>,
    store: &Entity<Store>,
    cx: &mut TestAppContext,
) -> usize {
    cx.update_window(h.into(), |_, window, cx| {
        window.render_frame(cx);
        let focus = page.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        window.render_frame(cx);
        let mac = cfg!(target_os = "macos");
        window.press(if mac { "cmd-enter" } else { "ctrl-enter" }, cx);
    })
    .unwrap();
    cx.run_until_parked();
    calls(cx, store, "plan.approve").len()
}

fn line(page: &Entity<PlanPage>, cx: &mut TestAppContext) -> Option<String> {
    page.read_with(cx, |p, _| {
        p.pick_line(&p.parts().unwrap().decisions[1].clone())
    })
}

/// The leader answers the last thread; `change` is what it did to the decision.
fn answer(page: &Entity<PlanPage>, change: impl Fn(&mut Decision), cx: &mut TestAppContext) {
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            let t = d.threads.last_mut().unwrap();
            t.comments.push(Comment {
                id: "c_answer".into(),
                author: "captain".into(),
                body: "好".into(),
                created_at: "2999-01-01T00:00:00.000Z".into(),
            });
            let doc = d.doc.as_mut().unwrap().plan.as_mut().unwrap();
            change(&mut doc.parts.as_mut().unwrap().decisions[1]);
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_pick_goes_at_once_and_holds_the_approval_until_the_plan_has_it(cx: &mut TestAppContext) {
    let (h, page, store) = open_demo(1200., 2400., cx);
    click(h, "plan-pick-1-1", cx);
    let sent = calls(cx, &store, "comment.add");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0].params["body"],
        format!("改用「{OTHER}」，不用「{OWN}」")
    );
    assert!(line(&page, cx).unwrap().contains("已经交给负责人"));
    page.read_with(cx, |p, _| assert!(p.picks.is_empty(), "read back"));
    assert_eq!(approved(h, &page, &store, cx), 0);

    // Answered, and the plan as it was: still nothing is approved over it.
    answer(&page, |_| (), cx);
    assert!(line(&page, cx).unwrap().contains("计划写的还是"));
    assert_eq!(approved(h, &page, &store, cx), 0);

    answer(
        &page,
        |d| {
            let own = std::mem::replace(&mut d.choice, OTHER.into());
            d.alternative = d.alternative.take().map(|_| own.clone());
            for a in &mut d.alternatives {
                if a.choice == OTHER {
                    a.choice.clone_from(&own);
                }
            }
        },
        cx,
    );
    assert_eq!(line(&page, cx), None);
    page.read_with(cx, |p, _| {
        let d = p.parts().unwrap().decisions[1].clone();
        assert_eq!((p.picked(&d), p.own_mark(&d)), (0, "你选的"));
        assert!(p.held().is_none());
    });
}

/// Changed minds end in the thread they began in, last word last.
#[gpui_kit::test]
fn picking_the_plans_own_again_lets_it_be_approved(cx: &mut TestAppContext) {
    let (h, page, store) = open_demo(1200., 2400., cx);
    // Nothing to tell.
    click(h, "plan-pick-1-0", cx);
    assert!(calls(cx, &store, "comment.add").is_empty());
    click(h, "plan-pick-1-1", cx);
    answer(&page, |_| (), cx);
    click(h, "plan-pick-1-0", cx);
    assert_eq!(calls(cx, &store, "comment.add").len(), 1);
    let back = calls(cx, &store, "comment.reply");
    assert_eq!(
        back[0].params["body"],
        format!("改用「{OWN}」，不用「{OTHER}」")
    );
    page.read_with(cx, |p, _| assert!(p.held().is_none()));
}

/// HS131 12/24: a language switch builds every page again, and a restart starts empty.
#[gpui_kit::test]
fn a_pick_that_did_not_go_outlives_the_page(cx: &mut TestAppContext) {
    let (h, page, _) = open_demo(1200., 2400., cx);
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let d = p.parts().unwrap().decisions[1].clone();
            p.picks = vec![Pick {
                question: d.question.clone(),
                from: d.choice.clone(),
                to: OTHER.into(),
                going: Going::Failed(u64::MAX),
            }];
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(line(&page, cx).unwrap().contains("还没发出去"));
    page.read_with(cx, |p, _| assert!(p.held().is_some()));

    let again = h
        .update(cx, |_, window, cx| {
            cx.new(|cx| PlanPage::new(plan::ROOT, window, cx))
        })
        .unwrap();
    // Held from the first moment, and sent once the plan was read.
    cx.run_until_parked();
    again.read_with(cx, |p, _| {
        assert!(p.picks.is_empty() && p.held().is_some());
        let last = &p.data.threads.last().unwrap().comments[0];
        assert!(last.body.contains(OTHER));
    });
}

#[test]
fn a_pick_is_for_the_decision_it_was_made_in() {
    let d = |question: &str| Decision {
        question: Some(question.into()),
        choice: "不加".into(),
        alternative: Some("加".into()),
        ..Decision::default()
    };
    let thread = |quote: &str, at: &str, body: String| Thread {
        spot: None,
        id: at.into(),
        task_id: "t".into(),
        field: super::super::data::Field::PlanProse,
        quote: quote.into(),
        anchor: None,
        label: None,
        state: "resolved".into(),
        comments: vec![Comment {
            author: "user".into(),
            body,
            created_at: at.into(),
            ..Comment::default()
        }],
    };
    let cache = "要不要加缓存？";
    // The language was switched in between, and the last one has no words to stand on.
    let all = [
        thread(cache, "1", "改用「加」，不用「不加」".into()),
        thread(cache, "2", "Go with “不加” instead of “加”".into()),
        thread("", "3", format!("{cache}\n改用「加」，不用「不加」")),
        thread(cache, "4", "为什么改用「加」？".into()),
    ];
    let to = |n: usize| said(&d(cache), &all[..n]).map(|(_, to, _)| to);
    assert_eq!(
        [to(0), to(1), to(2), to(4)],
        [None, Some("加"), Some("不加"), Some("加")]
    );
    assert!(said(&d("要不要加重试？"), &all).is_none());
}
